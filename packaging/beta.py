"""Validate Windows candidates offline. Only explicit draft/release commands call GitHub."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import zipfile

from sign_release import metadata
from build_release import (
    STABLE,
    NAME, ROOT, TAG, VERSION, checksum, check_binary, entry_bytes, manifest, run, verify_provider_icons,
)
from check_artifacts import check as check_signed, require

REPOSITORY = 'chukui2005/AgentMochi'
NOTES = ROOT / 'docs' / 'releases' / (TAG + '.md')
TITLE = 'AgentMochi ' + TAG + ('' if STABLE else ' Beta')
PORTABLE = NAME + '.zip'
SETUP = NAME + '-setup.exe'
WINGET = 'AgentMochi-' + TAG + '-winget.zip'
SUMS = 'SHA256SUMS'


def expected(candidate):
    return [PORTABLE, SETUP, *([] if candidate else metadata(VERSION)), WINGET, SUMS]


def check_zip(path, contents):
    with zipfile.ZipFile(path) as z:
        require(sorted(z.namelist()) == sorted(contents), 'unexpected ZIP contents')
        for info in z.infolist():
            original = entry_bytes(info.filename, contents[info.filename])
            require(info.file_size == len(original) and z.read(info) == original,
                    'ZIP mismatch: ' + info.filename)


def verify(folder, trusted, candidate=False):
    """Return the exact filenames and digests approved for this run."""
    require(not folder.is_symlink() and not getattr(folder, 'is_junction', lambda: False)(), 'invalid package directory')
    names = expected(candidate)
    require(sorted(x.name for x in folder.iterdir()) == sorted(names), 'unexpected release files')
    assets = {}
    for name in names:
        file = folder / name
        require(file.is_file() and not file.is_symlink(), 'invalid release file')
        size = file.stat().st_size
        limit = 64_000_000 if name in (SETUP, PORTABLE) else 1_000_000
        require(0 < size <= limit, 'invalid size: ' + name)
        assets[name] = (size, 'sha256:' + checksum(file))
    lines = ''.join(f'{assets[n][1][7:]}  {n}\n' for n in names[:-1])
    require((folder / SUMS).read_bytes() == lines.encode('ascii'), 'checksum mismatch')
    require(assets[SETUP][0] >= 100_000 and assets[PORTABLE][0] >= 100_000, 'empty client')
    with (folder / SETUP).open('rb') as f:
        require(f.read(2) == b'MZ', 'invalid installer')
    check_binary(trusted)
    verify_provider_icons(trusted)
    require(run(trusted, '--version').strip() == f'AgentMochi {VERSION}'.encode(),
            'unexpected application version')
    require(NOTES.read_text('utf8').strip(), 'empty version notes')
    check_zip(folder / PORTABLE, {
        'LICENSE': ROOT / 'LICENSE', 'README.md': NOTES, 'agentmochi.exe': trusted,
    })
    # Compare all four manifests to independently generated expected files before
    # handing them to native WinGet in the signed path. Do not extract the ZIP.
    with tempfile.TemporaryDirectory() as tmp:
        out = Path(tmp) / 'manifests'
        manifest(out, folder / SETUP, native=False)
        check_zip(folder / WINGET, {p.name: p for p in out.iterdir()})
    if not candidate:
        check_signed(folder, trusted, [])
    return assets


def gh(*args, body=None):
    env = dict(os.environ, GH_HOST='github.com', GH_PROMPT_DISABLED='1')
    p = subprocess.run(['gh', *args], input=json.dumps(body).encode() if body else None,
                       env=env, capture_output=True, timeout=240, check=True)
    return p.stdout


def api(path, *, pages=False, body=None):
    flags = ['--paginate', '--slurp'] if pages else []
    if body:
        flags.extend(['--method', 'PATCH', '--input', '-'])
    return json.loads(gh('api', '--hostname', 'github.com', *flags,
                         f'repos/{REPOSITORY}/{path}', body=body))


def check_tag(commit):
    require(re.fullmatch('[0-9a-f]{40}', commit or ''), 'expected a full commit SHA')
    head = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()
    require(commit == head, 'checkout differs from the approved commit')
    require(not subprocess.check_output(['git', 'status', '--porcelain'], cwd=ROOT),
            'run release commands in a clean checkout of the approved commit')
    obj = api('git/ref/tags/' + TAG)['object']
    if obj['type'] == 'tag':
        obj = api("git/tags/" + obj['sha'])['object']
    require(obj['type'] == 'commit' and obj['sha'] == commit, 'tag target mismatch')


def check_remote(record, assets, draft_id, *, draft):
    require(record['id'] == draft_id and record['tag_name'] == TAG and
            record['name'] == TITLE and record['draft'] is draft and
            record['prerelease'] is (not STABLE), 'unexpected release or state')
    require(record['body'].replace('\r\n', '\n').strip() == NOTES.read_text('utf8').strip(),
            'release notes mismatch')
    files = record['assets']
    require(sorted(f['name'] for f in files) == sorted(assets), 'unexpected remote files')
    for f in files:
        require(f['state'] == 'uploaded' and (f['size'], f.get('digest')) == assets[f['name']],
                'remote asset incomplete or changed')


def deliver(folder, trusted, *, candidate=False, create=False, publish=None, commit=None, stable=False):
    remote = create or publish is not None
    require(not (create and publish is not None) and not (candidate and remote),
            'candidate, create and publish are mutually exclusive')
    require(remote == bool(commit), 'only remote operations require --commit')
    require(publish is None or publish > 0, 'expected a positive draft ID')
    require(stable == (remote and STABLE), 'stable delivery requires explicit --stable and a stable version')
    assets = verify(folder, trusted, candidate)
    if not remote:
        print('PASS', TAG, 'unsigned candidate' if candidate else 'signed release',
              len(assets), 'files, offline only')
        return
    check_tag(commit)
    if create:
        pages = api('releases?per_page=100', pages=True)
        require(not any(r['tag_name'] == TAG for page in pages for r in page),
                'release or draft already exists')
        gh('release', 'create', TAG, '--repo', REPOSITORY, '--draft', *([] if STABLE else ['--prerelease']),
           '--latest=false', '--verify-tag', '--title', TITLE, '--notes-file', str(NOTES),
           *(str(folder / n) for n in assets))
        pages = api('releases?per_page=100', pages=True)
        records = [r for page in pages for r in page if r['tag_name'] == TAG]
        require(len(records) == 1, 'inspect draft manually, do not retry automatically')
        record = records[0]
        check_remote(record, assets, record['id'], draft=True)
        print('Verified unpublished draft', record['id'])
        return
    path = 'releases/' + str(publish)
    check_remote(api(path), assets, publish, draft=True)
    result = api(path, body={'draft': False, 'prerelease': not STABLE, 'make_latest': 'true' if STABLE else 'false'})
    check_remote(result, assets, publish, draft=False)
    if STABLE:
        check_remote(api('releases/latest'), assets, publish, draft=False)
    print('Verified published release', TAG)


if __name__ == '__main__':
    p = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    p.add_argument('--folder', type=Path, required=True)
    p.add_argument('--trusted', type=Path, required=True, help='Known-good local release build')
    action = p.add_mutually_exclusive_group()
    action.add_argument('--candidate', action='store_true', help='Only verify four unsigned files')
    action.add_argument('--create-draft', action='store_true', help='Create a private draft')
    action.add_argument('--publish-draft', type=int, metavar='ID', help='Publish this exact draft')
    p.add_argument('--commit', help='Approved full commit SHA for a remote operation')
    p.add_argument('--stable', action='store_true', help='Explicitly target the stable channel and Latest')
    a = p.parse_args()
    deliver(a.folder.absolute(), a.trusted.resolve(strict=True), candidate=a.candidate,
            create=a.create_draft, publish=a.publish_draft, commit=a.commit, stable=a.stable)
