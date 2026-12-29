"""Run the user-mode setup logic with redirected HKCU test keys and shortcuts.

Only run with trusted local binaries. No access to the real uninstall, Run or
Start menu destinations from the generated installer. Test setup files stay in
a private temporary directory and must never be distributed.
"""
import argparse
from contextlib import contextmanager
from pathlib import Path
import os
import tempfile
import uuid
import winreg

from build_release import ROOT, VERSION, run
from smoke_install import invoke, registration, require

VIEW = winreg.KEY_WOW64_64KEY


def redirect_script(base, temp):
    source = (ROOT / 'packaging' / 'AgentMochi.nsi').read_text('utf8')
    original = r'Software\Microsoft\Windows\CurrentVersion'
    script = source.replace(original + r'\Uninstall\AgentMochi', base + r'\ARP')
    script = script.replace(original + r'\Run', base + r'\Startup')
    script = script.replace('$SMPROGRAMS', r'$TEMP\Start')
    script = script.replace(r'$LOCALAPPDATA\Programs\AgentMochi', r'$TEMP\AgentMochiTest')
    require(all(word not in script for word in [
        original, 'HKLM', '$LOCALAPPDATA', '$SMPROGRAMS', '$DESKTOP', '$STARTMENU'
    ]), 'test script still has a real destination')
    require(script.count(base) == 2, 'sandbox registry redirection failed')
    for line in script.splitlines():
        if 'HKCU' in line:
            require('HKCU "${RUN}"' in line or 'HKCU "${ARP}"' in line, 'unmapped registry call')
    file = temp / 'sandbox.nsi'
    file.write_text(script, encoding='utf8')
    return file


def read(key, value):
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key, 0, winreg.KEY_READ | VIEW) as k:
            return winreg.QueryValueEx(k, value)[0]
    except FileNotFoundError:
        return None


@contextmanager
def temporary_registration():
    base = 'Software\\AgentMochi-QA-' + uuid.uuid4().hex
    try:
        yield base
    finally:
        for key in (base + r'\ARP', base + r'\Startup', base):
            try:
                winreg.DeleteKeyEx(winreg.HKEY_CURRENT_USER, key, VIEW, 0)
            except FileNotFoundError:
                pass


def run_test(temp, args, base):
    before = registration()
    arp, startup = base + r'\ARP', base + r'\Startup'
    script = redirect_script(base, temp)
    env = dict(os.environ, TEMP=str(temp), TMP=str(temp), APPDATA=str(temp), LOCALAPPDATA=str(temp))
    target = temp / 'Installed 账号'
    menu = temp / 'Start' / 'AgentMochi'
    exe, un = target / 'agentmochi.exe', target / 'AgentMochi-uninstall.exe'
    version = run(args.baseline, '--version').decode('ascii').strip().split()[-1]
    first, second = temp / 'first.exe', temp / 'second.exe'
    for v, binary, output in [(version, args.baseline, first), (VERSION, args.binary, second)]:
        run(args.makensis, '/WX', '/V2', '/INPUTCHARSET', 'UTF8', f'/DVERSION={v}',
            f'/DICON_PATH={args.icon}', f'/DOUTPUT={output}', f'/DBINARY={binary}', script)

    def install(setup, ver, restore=False):
        invoke(setup, f'/S /D={target}', env)
        require(read(arp, 'InstallLocation') == str(target), 'install location')
        require(read(arp, 'DisplayVersion') == ver, 'display version')
        require(read(arp, 'QuietUninstallString') == f'"{un}" /S', 'uninstall command')
        require((menu / 'AgentMochi.lnk').is_file(), 'Start shortcut')
        require(len(list(menu.glob('*.lnk'))) == 1 + int(restore), 'rollback shortcut')
        require(registration() == before, 'real registry changed')

    def set_arp(field, value):
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, arp, 0, winreg.KEY_SET_VALUE | VIEW) as k:
            winreg.SetValueEx(k, field, 0, winreg.REG_SZ, value)

    def set_startup(command):
        with winreg.CreateKeyEx(winreg.HKEY_CURRENT_USER, startup, 0, winreg.KEY_WRITE | VIEW) as k:
            winreg.SetValueEx(k, 'AgentMochi', 0, winreg.REG_SZ, command)

    def remove():
        # Synchronous _?= leaves the running uninstaller itself for the harness.
        invoke(un, f'/S _?={target}', env)
        require(not exe.exists() and not menu.exists(), 'program/shortcuts not removed')
        require(read(arp, 'DisplayName') is None, 'uninstall entry not removed')
        un.unlink()

    try:
        install(first, version)
        require(read(startup, 'AgentMochi') is None, 'setup enabled auto-start')
        set_startup('foreign-command')
        install(second, VERSION, restore=True)
        set_arp('Publisher', 'other-publisher')
        for app, command in [(second, f'/S /D={target}'), (un, f'/S /ROLLBACK _?={target}'),
                             (un, f'/S _?={target}')]:
            invoke(app, command, env, 31)
            require(read(arp, 'Publisher') == 'other-publisher', 'took over foreign registration')
            require(exe.is_file() and read(arp, 'DisplayVersion') == VERSION, 'changed installation')
        set_arp('Publisher', 'chukui2005')
        set_arp('Unrelated', 'keep')
        invoke(un, f'/S /ROLLBACK _?={target}', env)
        require(read(arp, 'DisplayVersion') == version, 'rollback registration')
        require(len(list(menu.glob('*.lnk'))) == 1, 'rollback shortcut retained')
        remove()
        require(read(startup, 'AgentMochi') == 'foreign-command', 'foreign value removed')
        require(read(arp, 'Unrelated') == 'keep', 'unrelated uninstall property removed')
        install(second, VERSION)
        set_startup(f'"{exe}" tray')
        remove()
        require(read(startup, 'AgentMochi') is None, 'owned startup orphaned')
        print('PASS redirected HKCU, menu, upgrade, restore, uninstall and startup ownership')
    finally:
        require(registration() == before, 'real registration changed')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ['binary', 'baseline', 'makensis', 'icon', 'work']:
        parser.add_argument('--' + arg, type=Path, required=True)
    opts = parser.parse_args()
    for key, value in vars(opts).items():
        setattr(opts, key, value.resolve(strict=True))
    with tempfile.TemporaryDirectory(dir=opts.work, prefix='profile-qa-') as tmp:
        with temporary_registration() as key:
            run_test(Path(tmp), opts, key)
