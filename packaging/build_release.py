"""Package an already built, trusted Windows x64 executable. Does not publish."""
import argparse
import hashlib
from pathlib import Path
import shutil
import stat
import subprocess as sp
import tempfile
import tomllib
import zipfile

import yaml
import sign_release
from check_windows_compat import check_binary

ROOT = Path(__file__).resolve().parents[1]
VERSION = tomllib.loads((ROOT / 'Cargo.toml').read_text('utf8'))['workspace']['package']['version']
TAG = 'v' + VERSION
NAME = f'AgentMochi-{TAG}-windows-x64'
PORTABLE = NAME + '.zip'
SETUP = NAME + '-setup.exe'
WINGET = f'AgentMochi-{TAG}-winget.zip'
REPO = 'https://github.com/chukui2005/AgentMochi'
RELEASE = f'{REPO}/releases/tag/{TAG}'
STABLE = 'stable' in sign_release.channels(VERSION)
ID = 'chukui2005.AgentMochi' if STABLE else 'chukui2005.AgentMochi.Preview'
SCHEMA = '1.10.0'


def run(*cmd):
    return sp.run(cmd, check=True, stdout=sp.PIPE, creationflags=sp.CREATE_NO_WINDOW).stdout


def checksum(path):
    with path.open('rb') as file:
        return hashlib.file_digest(file, 'sha256').hexdigest()


def write_checksums(destination, files):
    destination.write_text(''.join(f'{checksum(p)}  {p.name}\n' for p in files),
                           encoding='ascii', newline='\n')


def entry_bytes(name, path):
    data = path.read_bytes()
    # Older Windows worktrees can predate .gitattributes. Keep the portable
    # text byte-identical to a fresh LF checkout, never transform binaries.
    if name in ('LICENSE', 'README.md'):
        return data.replace(b'\r\n', b'\n')
    return data


def archive(path, contents):
    with zipfile.ZipFile(path, 'w') as z:
        for name, file in contents:
            info = zipfile.ZipInfo(name, date_time=(2026, 1, 1, 0, 0, 0))
            z.writestr(info, entry_bytes(name, file), compress_type=zipfile.ZIP_DEFLATED, compresslevel=9)
    with zipfile.ZipFile(path) as z:
        if z.testzip() is not None or z.namelist() != [name for name, _ in contents]:
            raise ValueError('Invalid release archive')
        for name, file in contents:
            if z.read(name) != entry_bytes(name, file):
                raise ValueError('Archive content mismatch')


def compile_installer(compiler, icon, binary, output, version, fault=False, *,
                      script=ROOT / 'packaging' / 'AgentMochi.nsi'):
    flags = ['/DTEST_AFTER_SWAP'] if fault else []
    run(compiler, '/WX', '/V2', '/INPUTCHARSET', 'UTF8', f'/DVERSION={version}',
        f'/DICON_PATH={icon}', f'/DOUTPUT={output}', f'/DBINARY={binary}',
        *flags, script)


def manifest(directory, installer, *, native=True):
    directory.mkdir()
    identity = dict(PackageIdentifier=ID, PackageVersion=VERSION)
    digest = checksum(installer).upper()
    url = f'{REPO}/releases/download/{TAG}/{installer.name}'

    def write(suffix, kind, **fields):
        obj = {**identity, **fields, 'ManifestType': kind, 'ManifestVersion': SCHEMA}
        schema = f'https://aka.ms/winget-manifest.{kind}.{SCHEMA}.schema.json'
        text = f'# yaml-language-server: $schema={schema}\n\n' + yaml.safe_dump(
            obj, allow_unicode=True, sort_keys=False)
        if yaml.safe_load(text) != obj:
            raise ValueError('WinGet serialization error')
        (directory / f'{ID}{suffix}.yaml').write_text(text, encoding='utf8', newline='\n')

    write('', 'version', DefaultLocale='en-US')
    write('.installer', 'installer', InstallerType='nullsoft', Scope='user',
          InstallModes=['interactive', 'silent'],
          InstallerSwitches=dict(Silent='/S', SilentWithProgress='/S',
                                 InstallLocation='/D=<INSTALLPATH>'),
          UpgradeBehavior='install',
          AppsAndFeaturesEntries=[dict(DisplayName='AgentMochi', Publisher='chukui2005',
                                       ProductCode='AgentMochi')],
          Installers=[dict(Architecture='x64', InstallerUrl=url, InstallerSha256=digest)])
    for locale, kind, summary in [
        ('en-US', 'defaultLocale', 'Windows taskbar monitor for AI usage, balances and reset times.'),
        ('zh-CN', 'locale', '在 Windows 任务栏查看 AI 用量、余额和重置时间。'),
    ]:
        write('.locale.' + locale, kind, PackageLocale=locale, Publisher='chukui2005',
              PublisherUrl='https://github.com/chukui2005', PackageName='AgentMochi',
              PackageUrl=REPO, License='Apache-2.0', LicenseUrl=f'{REPO}/blob/{TAG}/LICENSE',
              ShortDescription=summary, ReleaseNotesUrl=RELEASE)
    # Validation only. Never install, update local settings or submit a manifest.
    if native:
        run('winget', 'validate', '--manifest', directory, '--disable-interactivity')
        print('Validated WinGet manifests', ID, VERSION)


SPRITES = ('claude_code', 'codex', 'deepseek', 'kimi', 'grok', 'gemini', 'doubao', 'qwen')


def sprite_files(source):
    """Only trusted local release tooling and the client's own fixed catalog."""
    if source.lstat().st_file_attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT:
        raise ValueError('No redirected input directory')
    paths = [source / f'{name}.pack' for name in SPRITES]
    for path in paths:
        if (path.lstat().st_file_attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT
                or not path.is_file() or not 0 < path.stat().st_size <= 32 * 1024 * 1024):
            raise ValueError('Invalid sprite asset')
    cmd = ['cargo', 'run', '--offline', '--locked', '--quiet', '-p', 'agentmochi-cli',
           '--example', 'sprite-catalog',
           '--', source.resolve(strict=True)]
    rows = sp.run(cmd, cwd=ROOT, check=True, stdout=sp.PIPE,
                  creationflags=sp.CREATE_NO_WINDOW).stdout.decode('ascii').splitlines()
    expected = [f'{p.name} {p.stat().st_size} {checksum(p)} 180' for p in paths]
    if rows != expected:
        raise ValueError('Pack list or digest differs from client catalog')
    print('Verified eight AMHD v3 packs, 24 clips and 1,440 frames')
    return paths


def verify_provider_icons(binary):
    """Reject an initials-only or incomplete client before signing a public build."""
    directory = ROOT / 'crates/agentmochi-windows/src/marks'
    image = binary.read_bytes()
    masks = {file.read_bytes() for file in directory.glob('*.alpha')}
    if len(masks) != 9 or any(len(mask) != 96 * 96 or mask not in image for mask in masks):
        raise ValueError('Expected nine embedded provider icons. Rebuild without text-marks.')
    license_text = (directory / 'LICENSE').read_text('utf8')
    if run(binary, '--icon-license').decode('utf8').replace('\r\n', '\n') != license_text:
        raise ValueError('Missing Lobe Icons license')


def build(args):
    if args.ci_candidate and (args.sign or args.sprite_packs or args.qa):
        raise ValueError('CI candidates cannot sign, add skin packs or run installer QA')
    folder = args.folder.resolve()
    if args.ci_candidate and folder.exists() and any(folder.iterdir()):
        raise ValueError('Use an empty CI output folder')
    folder.mkdir(parents=True, exist_ok=True)
    compiler = args.makensis.resolve(strict=True)
    icon = args.icon.resolve(strict=True)
    binary = (args.binary or folder / 'agentmochi.exe').resolve(strict=True)
    check_binary(binary)
    if run(binary, '--version').strip() != f'AgentMochi {VERSION}'.encode():
        raise ValueError('Executable version does not match the workspace')
    verify_provider_icons(binary)
    notes = ROOT / 'docs' / 'releases' / (TAG + '.md')
    with tempfile.TemporaryDirectory(dir=folder, prefix='package-') as tmp:
        tmp = Path(tmp)
        installer = tmp / SETUP
        portable = tmp / PORTABLE
        winget = tmp / WINGET
        compile_installer(compiler, icon, binary, installer, VERSION)
        archive(portable, [('agentmochi.exe', binary), ('LICENSE', ROOT / 'LICENSE'),
                           ('README.md', notes)])
        manifests = tmp / 'winget'
        manifest(manifests, installer, native=not args.ci_candidate)
        archive(winget, [(p.name, p) for p in sorted(manifests.glob('*.yaml'))])
        files = [portable, installer]
        if args.sign:
            sign_release.sign(tmp, VERSION)
            run(binary, 'update', 'verify', tmp)
            files.extend(tmp / name for name in sign_release.metadata(VERSION))
        files.append(winget)
        if args.sprite_packs:
            # Copy by allowlist only. Full packs never enter the installer,
            # portable archive, WinGet zip or two-artifact update manifest.
            for pack in sprite_files(args.sprite_packs):
                candidate = tmp / pack.name
                shutil.copyfile(pack, candidate)
                if checksum(candidate) != checksum(pack):
                    raise ValueError('Pack changed during staging')
                files.append(candidate)
        checks = tmp / 'SHA256SUMS'
        write_checksums(checks, files)
        for file in [*files, checks]:
            file.replace(folder / file.name)
        if args.qa and args.baseline:
            from smoke_install import exercise
            baseline = args.baseline.resolve(strict=True)
            version = run(baseline, '--version').decode('ascii').strip().split()[-1]
            previous, fault, mismatch = (tmp / f'{key}.exe' for key in ('previous', 'fault', 'bad'))
            compile_installer(compiler, icon, baseline, previous, version)
            compile_installer(compiler, icon, binary, fault, VERSION, fault=True)
            compile_installer(compiler, icon, baseline, mismatch, VERSION)
            with tempfile.TemporaryDirectory(dir=tmp) as test:
                exercise(Path(test), argparse.Namespace(
                    setup=folder / installer.name, binary=binary, version=VERSION,
                    baseline=previous, old_version=version, fault=fault, wrong_binary=mismatch))
    print((folder / 'SHA256SUMS').read_text('ascii'), end='')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--folder', type=Path, default=ROOT / 'target' / 'releases' / TAG)
    parser.add_argument('--binary', type=Path)
    parser.add_argument('--icon', type=Path, required=True)
    parser.add_argument('--makensis', type=Path, required=True)
    parser.add_argument('--sprite-packs', type=Path, help='Approved standalone AMHD release inputs')
    parser.add_argument('--ci-candidate', action='store_true',
                        help='Unsigned CI build only. Native WinGet validation is required locally before signing.')
    parser.add_argument('--sign', action='store_true', help='Requires the local DPAPI key')
    parser.add_argument('--qa', action='store_true', help='Exercise upgrade and rollback in /LOCAL mode')
    parser.add_argument('--baseline', type=Path, help='Trusted previous version of agentmochi.exe')
    options = parser.parse_args()
    if options.qa and not options.baseline:
        parser.error('--qa requires --baseline')
    build(options)
