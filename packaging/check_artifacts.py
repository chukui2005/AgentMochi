"""Verify packages offline using a known-good app, never the downloaded installer."""
import argparse
import hashlib
import json
import os
import shutil
from pathlib import Path
import subprocess as sp
import tempfile
import zipfile

import yaml
from build_release import PORTABLE, REPO, SETUP, TAG, VERSION, WINGET, checksum, run, sprite_files, verify_provider_icons
import sign_release


def require(condition, reason):
    if not condition:
        raise RuntimeError(reason)


def check(folder, trusted, previous):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        files = [PORTABLE, SETUP, *sign_release.metadata(VERSION), WINGET]
        if TAG == 'v0.0.21' or any(folder.glob('*.pack')):
            packs = sprite_files(folder)
            require(set(folder.glob('*.pack')) == set(packs), 'unexpected sprite pack')
            files.extend(p.name for p in packs)
        require((folder / 'SHA256SUMS').read_text('ascii') == ''.join(
            f'{checksum(folder / name)}  {name}\n' for name in files), 'checksum list')
        verify_provider_icons(trusted)
        sign_release.verify(folder, VERSION)
        with zipfile.ZipFile(folder / PORTABLE) as z:
            require(sorted(z.namelist()) == ['LICENSE', 'README.md', 'agentmochi.exe'], 'ZIP contents')
            require(hashlib.sha256(z.read('agentmochi.exe')).hexdigest() == checksum(trusted),
                    'ZIP binary differs from the release')
        with zipfile.ZipFile(folder / WINGET) as z:
            out = root / 'winget'
            out.mkdir()
            require(len(z.infolist()) == 4, 'expected four WinGet manifests')
            for info in z.infolist():
                require(info.filename == Path(info.filename).name and ':' not in info.filename
                        and info.filename.endswith('.yaml') and info.file_size <= 32768, 'filename')
                (out / info.filename).write_bytes(z.read(info))
            run('winget', 'validate', '--manifest', out, '--disable-interactivity')
            item = yaml.safe_load(next(out.glob('*.installer.yaml')).read_text('utf8'))['Installers'][0]
            require(item['InstallerSha256'].lower() == checksum(folder / SETUP), 'WinGet hash')
            require(item['InstallerUrl'] == f'{REPO}/releases/download/{TAG}/{SETUP}', 'WinGet URL')
        print('PASS checksum set, Python verification, portable and WinGet contents')
    check_clients(folder, trusted, previous)


def check_clients(folder, trusted, previous=()):
    """Exercise only explicitly trusted clients against isolated copies of the signed files."""
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        env = dict(os.environ, APPDATA=tmp, LOCALAPPDATA=tmp, TEMP=tmp, TMP=tmp)

        def execute(binary, *argv, ok=True):
            p = sp.run([binary, *argv], cwd=tmp, env=env, timeout=30, capture_output=True,
                       creationflags=sp.CREATE_NO_WINDOW)
            require((p.returncode == 0) == ok, 'unexpected CLI result ' + argv[0])
            return p.stdout

        execute(trusted, 'update', 'verify', folder)

        changed = root / 'copies'
        changed.mkdir()
        stem = 'stable' if 'stable' in sign_release.channels(VERSION) else 'update'
        signed = [PORTABLE, SETUP, stem + '.json', stem + '.sig']
        for name in signed:
            shutil.copyfile(folder / name, changed / name)
        for name in signed:
            copy = changed / name
            offset = copy.stat().st_size // 2
            with copy.open('r+b') as file:
                file.seek(offset)
                original = file.read(1)
                file.seek(offset)
                file.write(bytes([original[0] ^ 1]))
            execute(trusted, 'update', 'verify', changed, ok=False)
            with copy.open('r+b') as file:
                file.seek(offset)
                file.write(original)
        execute(trusted, 'update', 'verify', changed)
        execute(trusted, 'update', 'download', VERSION, 'portable', ok=False)
        print('PASS one-bit changes in each signed artifact rejected, no unverified download')

        for old in previous:
            execute(old, 'update', 'verify', folder)
            with tempfile.TemporaryDirectory(dir=tmp) as account_root:
                env.update(APPDATA=account_root, LOCALAPPDATA=account_root)
                execute(old, 'config', 'init')
                execute(old, 'config', 'interval', '73')
                execute(old, 'account', 'add', 'deepseek', 'OfflineTest')
                execute(old, 'account', 'add', 'codex', 'OfflineCodex')
                before = json.loads(execute(old, 'status', '--json'))
                config = Path(account_root) / 'AgentMochi' / 'config.json'
                previous_hash = checksum(config)
                execute(trusted, 'config', 'check')
                after = json.loads(execute(trusted, 'status', '--json'))
                require(checksum(config) == previous_hash, 'read-only upgrade rewrote the config')
                require(before.keys() == after.keys(), 'status schema changed')
                require(b'OfflineTest' in execute(trusted, 'account', 'list'), 'missing account')
                execute(trusted, 'config', 'interval', '90')
                execute(old, 'config', 'check')
                require(b'OfflineCodex' in execute(old, 'account', 'list'), 'missing after rollback')
                print('PASS local config and status round trip', execute(old, '--version').decode().strip())


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--folder', type=Path, required=True)
    parser.add_argument('--trusted', type=Path, required=True)
    parser.add_argument('--previous', type=Path, action='append', default=[])
    args = parser.parse_args()
    check(args.folder.resolve(strict=True), args.trusted.resolve(strict=True),
          [p.resolve(strict=True) for p in args.previous])
