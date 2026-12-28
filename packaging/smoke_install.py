"""Exercise ONLY locally built AgentMochi installers with /LOCAL and a fresh target.

No windows, sign-in, HKCU registration or shortcuts. Use a disposable VM to test
the normal mode separately. Requires Windows and executable paths you trust.
"""
import argparse
import ctypes as ct
from ctypes import wintypes as win
import hashlib
import os
from pathlib import Path
import subprocess as sp
import tempfile
import threading
import time
import winreg


def digest(path: Path) -> str:
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def invoke(binary, arguments, env, expect=0):
    startup = sp.STARTUPINFO()
    startup.dwFlags |= sp.STARTF_USESHOWWINDOW
    startup.wShowWindow = 0
    # /D= and _?= are last, absolute and unquoted per NSIS command-line grammar.
    result = sp.run(f'"{binary}" {arguments}', shell=False,
                    creationflags=sp.CREATE_NO_WINDOW, startupinfo=startup,
                    cwd=env['TEMP'], env=env, capture_output=True, timeout=45)
    if result.returncode != expect:
        raise RuntimeError(f'{binary.name} returned {result.returncode}, expected {expect}')
    return result.stdout.decode('utf8', errors='strict').strip()


def registration():
    base = r'Software\Microsoft\Windows\CurrentVersion'
    found = []
    for key, name in [(base + r'\Uninstall\AgentMochi', 'InstallLocation'),
                      (base + r'\Uninstall\AgentMochi', 'DisplayVersion'),
                      (base + r'\Run', 'AgentMochi')]:
        try:
            with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key, 0,
                                winreg.KEY_READ | winreg.KEY_WOW64_64KEY) as handle:
                found.append(winreg.QueryValueEx(handle, name))
        except FileNotFoundError:
            found.append(None)
    return tuple(found)


def require(test, detail):
    if not test:
        raise RuntimeError(detail)


def exercise(root, args):
    profile = root / 'config'
    profile.mkdir()
    config = profile / 'account.keep'
    config.write_bytes(b'isolated example')
    env = dict(os.environ, TEMP=str(root), TMP=str(root), APPDATA=str(profile),
               LOCALAPPDATA=str(profile))
    target = root / 'test 安装目录'
    target.mkdir()
    exe = target / 'agentmochi.exe'
    old = target / 'agentmochi.previous.exe'
    un = target / 'AgentMochi-uninstall.exe'
    state = target / 'AgentMochi-install.ini'
    own = target / 'other.keep'
    own.write_bytes(b'outside the installer')
    before = registration()

    def install(setup, status=0):
        invoke(setup, f'/S /LOCAL /D={target}', env, status)
        require(not list(target.glob('.mochi-*')), 'staging files were left behind')
        require(registration() == before, 'local mode must never change registration')
        require(own.read_bytes() == b'outside the installer', 'unrelated file changed')
        require(config.read_bytes() == b'isolated example', 'config changed')

    def check(expected):
        require(invoke(exe, '--version', env) == 'AgentMochi ' + expected, 'wrong version')
        require(un.is_file() and state.is_file(), 'installation is incomplete')

    exe.write_bytes(b'foreign file')
    install(args.setup, 31)
    require(exe.read_bytes() == b'foreign file', 'overwrote a foreign executable')
    exe.unlink()
    install(args.fault, 32)
    require(set(target.iterdir()) == {own}, 'failed fresh install changed the target')
    install(args.baseline)
    check(args.old_version)
    original = {p: digest(p) for p in (exe, un, state)}
    print('PASS foreign files, failed first install and clean local baseline', flush=True)

    kernel = ct.WinDLL('kernel32', use_last_error=True)
    create = kernel.CreateFileW
    create.argtypes = [win.LPCWSTR, win.DWORD, win.DWORD, win.LPVOID, win.DWORD,
                       win.DWORD, win.HANDLE]
    create.restype = win.HANDLE
    kernel.CloseHandle.argtypes = [win.HANDLE]
    handle = create(str(exe), 0x80000000, 0, None, 3, 128, None)
    if handle == win.HANDLE(-1).value:
        raise ct.WinError(ct.get_last_error())
    try:
        install(args.setup, 31)
    finally:
        kernel.CloseHandle(handle)
    if args.wrong_binary:
        # A brief exclusive reader must not turn a version mismatch (32)
        # into a permanent 'app in use' error (31). A persistent one above
        # must still fail before any replacement.
        handle = create(str(exe), 0x80000000, 0, None, 3, 128, None)
        if handle == win.HANDLE(-1).value:
            raise ct.WinError(ct.get_last_error())
        release = threading.Timer(0.5, kernel.CloseHandle, args=(handle,))
        release.start()
        try:
            install(args.wrong_binary, 32)
        finally:
            release.join()
        print('PASS brief file lock released before version validation', flush=True)
    install(args.fault, 32)
    require(all(digest(p) == h for p, h in original.items()) and not old.exists(),
            'failed upgrade did not restore previous files exactly')
    print('PASS locked target and failed swap, byte-for-byte recovery', flush=True)

    install(args.setup)
    check(args.version)
    require(digest(exe) == digest(args.binary), 'installed binary differs from release')
    require(digest(old) == original[exe], 'lost the baseline')
    install(args.baseline, 31)
    install(args.setup)
    check(args.version)
    require(digest(old) == original[exe], 'repair discarded rollback')
    installed = {p: digest(p) for p in (exe, old, state, un)}
    for path in (old, state):
        held = create(str(path), 0x80000000, 0, None, 3, 128, None)
        if held == win.HANDLE(-1).value:
            raise ct.WinError(ct.get_last_error())
        try:
            invoke(un, f'/S /ROLLBACK _?={target}', env, 31)
            invoke(un, f'/S _?={target}', env, 31)
        finally:
            kernel.CloseHandle(held)
        require(all(digest(p) == h for p, h in installed.items()), 'lock altered installation')

    for path in (old, exe):
        saved = path.with_suffix('.owned')
        path.rename(saved)
        try:
            if path == old:
                invoke(un, f'/S /ROLLBACK _?={target}', env, 31)
            path.write_bytes(b'unrelated binary')
            install(args.setup, 31)
            invoke(un, f'/S /ROLLBACK _?={target}', env, 31)
            if path == exe:
                invoke(un, f'/S _?={target}', env, 31)
            require(path.read_bytes() == b'unrelated binary', 'replaced foreign contents')
        finally:
            saved.replace(path)
        require(all(digest(p) == h for p, h in installed.items()), 'conflict changed installation')
    print('PASS protected locked files, foreign executables and missing backups', flush=True)
    invoke(un, f'/S /ROLLBACK _?={target}', env)
    check(args.old_version)
    require(not old.exists() and digest(exe) == original[exe], 'rollback failed')
    invoke(un, f'/S /ROLLBACK _?={target}', env, 31)
    print('PASS upgrade, downgrade protection, repair and rollback', flush=True)

    install(args.setup)
    check(args.version)
    invoke(un, '/S', env)
    timeout = time.monotonic() + 15
    while time.monotonic() < timeout and any(p.exists() for p in (exe, old, un, state)):
        time.sleep(0.1)
    # In normal mode NSIS completes the removal from a temporary copy.
    # Wait for its executable mapping to be released before disposing the QA root.
    while True:
        busy = False
        for tmp in root.glob('~nsu*.tmp/Un.exe'):
            if tmp.is_symlink() or tmp.parent.is_symlink() or not tmp.resolve().is_relative_to(root):
                raise RuntimeError('unexpected uninstaller path')
            try:
                tmp.unlink(missing_ok=True)
            except PermissionError:
                busy = True
        if not busy:
            break
        require(time.monotonic() < timeout, 'temporary uninstaller still active')
        time.sleep(0.1)
    require(own.is_file() and own.read_bytes() == b'outside the installer',
            'uninstall removed or changed the unrelated file')
    remaining = [p.name for p in (exe, old, un, state) if p.exists()]
    require(not remaining, f'uninstall left application files: {remaining}')
    require(set(target.iterdir()) == {own}, 'unexpected staging files after uninstall')
    require(config.read_bytes() == b'isolated example', 'profile changed')
    require(registration() == before, 'registration changed')
    print('PASS uninstall, retained user files, no change to HKCU registration', flush=True)

    install(args.baseline)
    install(args.setup)
    old.write_bytes(b'foreign backup')
    invoke(un, f'/S _?={target}', env)
    require(set(target.iterdir()) == {own, un, old}, 'uninstall changed unrelated backup')
    require(old.read_bytes() == b'foreign backup' and own.read_bytes() == b'outside the installer',
            'uninstall modified unrelated content')
    require(config.read_bytes() == b'isolated example' and registration() == before,
            'uninstall changed profile or registration')
    print('PASS in-place uninstall leaves foreign backup untouched', flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for param in ['setup', 'baseline', 'binary', 'fault', 'work']:
        parser.add_argument('--' + param, type=Path, required=True)
    parser.add_argument('--version', required=True)
    parser.add_argument('--old-version', required=True)
    parser.add_argument('--wrong-binary', type=Path)
    args = parser.parse_args()
    for param in ['setup', 'baseline', 'binary', 'fault', 'wrong_binary']:
        path = getattr(args, param)
        if path:
            setattr(args, param, path.resolve(strict=True))
    with tempfile.TemporaryDirectory(dir=args.work.resolve(strict=True), prefix='setup-qa-') as tmp:
        exercise(Path(tmp), args)
