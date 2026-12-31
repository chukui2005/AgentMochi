"""Create the project key once, sign a specific release, or verify its assets.

The raw signing seed never leaves this process. The DPAPI blob stays outside
the checkout. Regenerating the key would break trust for existing users.
"""
import argparse
import ctypes as ct
from ctypes import wintypes as win
import hashlib
import json
import os
from pathlib import Path
import re
import sys
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey, Ed25519PublicKey

ROOT = Path(__file__).resolve().parents[1]
PIN = ROOT / 'packaging' / 'update-key.pub'


class Blob(ct.Structure):
    _fields_ = [('length', win.DWORD), ('bytes', ct.POINTER(ct.c_ubyte))]


def dpapi(value: bytes, seal: bool) -> bytes:
    crypt = ct.WinDLL('crypt32', use_last_error=True)
    free = ct.WinDLL('kernel32', use_last_error=True).LocalFree
    free.argtypes, free.restype = [ct.c_void_p], ct.c_void_p
    data = (ct.c_ubyte * len(value)).from_buffer_copy(value)
    source = Blob(len(data), data)
    output = Blob()
    fn = crypt.CryptProtectData if seal else crypt.CryptUnprotectData
    fn.argtypes = [ct.POINTER(Blob), ct.c_void_p, ct.c_void_p, ct.c_void_p,
                   ct.c_void_p, win.DWORD, ct.POINTER(Blob)]
    fn.restype = win.BOOL
    try:
        # CRYPTPROTECT_UI_FORBIDDEN, current user, no machine-wide key.
        if not fn(ct.byref(source), None, None, None, None, 1, ct.byref(output)):
            raise OSError("DPAPI operation failed")
        return ct.string_at(output.bytes, output.length)
    finally:
        ct.memset(data, 0, len(data))
        if output.bytes:
            ct.memset(output.bytes, 0, output.length)
            free(output.bytes)


def local_key() -> Path:
    directory = (Path(os.environ['LOCALAPPDATA']) / 'AgentMochiRelease').resolve()
    if directory.is_relative_to(ROOT) or not directory.is_absolute():
        raise ValueError('Signing key must be outside the checkout')
    return directory / 'ed25519-user.dpapi'


def init_key() -> None:
    key_file = local_key()
    if PIN.exists() or key_file.exists():
        raise ValueError('Existing signing key or pin. Refusing to replace either.')
    key = Ed25519PrivateKey.generate()
    sealed = dpapi(key.private_bytes_raw(), True)
    if Ed25519PrivateKey.from_private_bytes(dpapi(sealed, False)).public_key() != key.public_key():
        raise ValueError('DPAPI round trip failed')
    key_file.parent.mkdir(parents=True, exist_ok=True)
    with key_file.open('xb') as f:
        f.write(sealed)
    with PIN.open('x', encoding='ascii', newline='\n') as f:
        f.write(key.public_key().public_bytes_raw().hex() + '\n')
    print('Pinned public key in packaging/update-key.pub. Keep the DPAPI file private.')


def channels(version: str) -> dict[str, str]:
    # Beta clients hard-code update.json and the development channel. Never
    # weaken their checks or publish a different binary under that filename.
    names = {'update': 'development'}
    if not version.startswith('0.0.'):
        names['stable'] = 'stable'
    return names


def metadata(version: str) -> list[str]:
    return [stem + suffix for stem in channels(version) for suffix in ('.json', '.sig')]


def json_bytes(value: dict) -> bytes:
    return json.dumps(value, separators=(',', ':'), sort_keys=True).encode('ascii')


def approval(source: dict) -> bytes:
    # Bind the complete CI archive and commit without changing client manifests.
    return b'AgentMochi release v1\n' + json_bytes(source)


def release_manifests(folder: Path, version: str) -> dict[str, bytes]:
    if not re.fullmatch(r'(0|[1-9][0-9]{0,5})(\.(0|[1-9][0-9]{0,5})){2}', version):
        raise ValueError('Invalid version')
    payload = dict(schema=1, version=version, platform='windows-x64')
    for field, suffix in [('portable', '.zip'), ('installer', '-setup.exe')]:
        path = folder / f'AgentMochi-v{version}-windows-x64{suffix}'
        if path.is_symlink() or not path.is_file() or not 100000 <= path.stat().st_size <= 64000000:
            raise ValueError('Invalid package: ' + path.name)
        with path.open('rb') as file:
            digest = hashlib.file_digest(file, 'sha256').hexdigest()
        payload[field] = dict(size=path.stat().st_size, sha256=digest)
    return {stem: json_bytes(dict(payload, channel=channel)) + b'\n'
            for stem, channel in channels(version).items()}


def public_key() -> Ed25519PublicKey:
    return Ed25519PublicKey.from_public_bytes(bytes.fromhex(PIN.read_text('ascii').strip()))


def verify(folder: Path, version: str) -> None:
    pin = public_key()
    for stem, expected in release_manifests(folder, version).items():
        raw = (folder / f'{stem}.json').read_bytes()
        pin.verify((folder / f'{stem}.sig').read_bytes(), raw)
        if raw != expected:
            raise ValueError('Artifacts, channel or version changed since signing')
    print('Verified Ed25519 manifest and both Windows packages for', version)


def signing_key() -> Ed25519PrivateKey:
    key = Ed25519PrivateKey.from_private_bytes(dpapi(local_key().read_bytes(), False))
    if key.public_key() != public_key():
        raise ValueError('Key mismatch')
    return key


def write_manifests(folder: Path, version: str, signature_for) -> None:
    pin = public_key()
    for stem, raw in release_manifests(folder, version).items():
        signed = signature_for(stem, raw)
        pin.verify(signed, raw)
        (folder / f'{stem}.json').write_bytes(raw)
        (folder / f'{stem}.sig').write_bytes(signed)
    verify(folder, version)


def sign(folder: Path, version: str, *, source: dict | None = None) -> bytes | None:
    import tomllib
    manifest = tomllib.loads((ROOT / 'Cargo.toml').read_text('utf8'))
    if manifest['workspace']['package']['version'] != version:
        raise ValueError('Release does not match the source version')
    key = signing_key()
    write_manifests(folder, version, lambda _, raw: key.sign(raw))
    if source is not None:
        return key.sign(approval(source))


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('operation', choices=['init-key', 'sign', 'verify'])
    parser.add_argument('--version')
    parser.add_argument('--folder', type=Path)
    args = parser.parse_args()
    if args.operation == 'init-key':
        init_key()
    elif not args.folder or not args.version:
        parser.error('Pass --version and --folder')
    elif args.operation == 'sign':
        sign(args.folder.resolve(), args.version)
    else:
        verify(args.folder.resolve(), args.version)
