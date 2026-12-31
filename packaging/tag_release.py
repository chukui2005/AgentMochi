"""Approve a tested main build locally, then verify or publish its annotated tag in Actions."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import zipfile

import beta
from beta import REPOSITORY, ROOT, TAG, VERSION, require
from build_release import write_checksums
from check_artifacts import check_clients
import sign_release


def check_target(commit):
    beta.check_checkout(commit)
    # Latest can be manually assigned to an older release.
    records = beta.releases()
    versions = [tuple(map(int, r['tag_name'][1:].split('.'))) for r in records
                if not r['draft'] and not r['prerelease'] and re.fullmatch(r'v\d+\.\d+\.\d+', r['tag_name'])]
    require(beta.STABLE and versions and tuple(map(int, VERSION.split('.'))) > max(versions),
            'expected a new stable version')
    main = beta.api('git/ref/heads/main')['object']
    require(main['type'] == 'commit' and main['sha'] == commit, 'expected current main')
    return records


def candidate(run_id, commit):
    require(type(run_id) is int and run_id > 0, 'invalid run ID')
    path = f'actions/runs/{run_id}'
    run = beta.api(path)
    attempt = run['run_attempt']
    require(run['id'] == run_id and run['path'] == '.github/workflows/windows.yml'
            and run['event'] in ('push', 'workflow_dispatch') and run['head_branch'] == 'main'
            and run['head_repository']['full_name'] == run['repository']['full_name'] == REPOSITORY
            and run['head_sha'] == commit and run['conclusion'] == 'success',
            'expected a successful Windows run on main')
    jobs = beta.api(f'{path}/attempts/{attempt}/jobs')['jobs']
    require(sorted(j['name'] for j in jobs) == ['check', 'package']
            and all(j['run_attempt'] == attempt and j['head_sha'] == commit
                    and j['conclusion'] == 'success' for j in jobs), 'rerun both Windows jobs')
    name = f'windows-candidate-{commit}-{attempt}'
    data = beta.api(path + '/artifacts?per_page=100')
    matches = [a for a in data['artifacts'] if a['name'] == name]
    require(len(matches) == 1 and data['total_count'] == len(data['artifacts']), 'expected one candidate')
    item = matches[0]
    require(not item['expired'] and item['workflow_run']['id'] == run_id
            and 0 < item['size_in_bytes'] <= 131_000_000, 'invalid or expired candidate')
    return dict(repo=REPOSITORY, tag=TAG, commit=commit, run=run_id, attempt=attempt,
                artifact=item['id'], digest=item['digest'])


def download(source, folder, *, native=False):
    with tempfile.TemporaryFile() as archive:
        beta.api(f"actions/artifacts/{source['artifact']}/zip", output=archive)
        archive.seek(0)
        digest = hashlib.file_digest(archive, 'sha256').hexdigest()
        require('sha256:' + digest == source['digest'], 'artifact digest mismatch')
        names = beta.expected(True)
        with zipfile.ZipFile(archive) as z:
            require(sorted(z.namelist()) == sorted(names), 'unexpected candidate entries')
            for name in names:
                require(0 < z.getinfo(name).file_size <= beta.file_limit(name), 'invalid entry size')
                with z.open(name) as src, (folder / name).open('xb') as out:
                    shutil.copyfileobj(src, out)
    beta.check_files(folder, True)
    beta.check_portable(folder)
    beta.check_winget(folder, native=native)


def finalize(folder):
    write_checksums(folder / beta.SUMS, [folder / name for name in beta.payloads(False)])
    return beta.check_files(folder, False)


def prepare(commit, run_id, trusted, folder):
    check_target(commit)
    source = candidate(run_id, commit)
    download(source, folder, native=True)
    seal = sign_release.sign(folder, VERSION, source=source)
    finalize(folder)
    check_clients(folder, trusted)
    proof = dict(source=source, seal=seal.hex(),
                 signatures={stem: (folder / f'{stem}.sig').read_bytes().hex()
                             for stem in sign_release.channels(VERSION)})
    subprocess.run(['git', 'tag', '-a', '--no-sign', TAG, commit, '-F', '-'],
                   cwd=ROOT, input=sign_release.json_bytes(proof), check=True)
    print('Created local annotated tag', TAG, 'only. No push or release.')


def tag_object():
    obj = beta.api('git/ref/tags/' + TAG)['object']
    require(obj['type'] == 'tag' and re.fullmatch('[0-9a-f]{40}', obj['sha']), 'expected annotated tag')
    return obj['sha']


def verify_tag(folder, expected_oid=None):
    event = json.loads(Path(os.environ['GITHUB_EVENT_PATH']).read_bytes())
    require(os.environ['GITHUB_EVENT_NAME'] == 'push' and os.environ['GITHUB_REPOSITORY'] == REPOSITORY
            and event['ref'] == 'refs/tags/' + TAG and event['created'] is True
            and not event['forced'] and not event['deleted'], 'expected a new version tag push')
    oid = tag_object()
    require(expected_oid is None or oid == expected_oid, 'tag changed after verification')
    tag = beta.api('git/tags/' + oid)
    commit = tag['object']['sha']
    require(tag['tag'] == TAG and tag['object']['type'] == 'commit'
            and event['after'] in (oid, commit) and os.environ['GITHUB_SHA'] in (oid, commit),
            'tag or push target mismatch')
    check_target(commit)
    proof = json.loads(tag['message'])
    source = proof['source']
    sign_release.public_key().verify(bytes.fromhex(proof['seal']), sign_release.approval(source))
    require(source == candidate(source['run'], commit), 'signed source changed')
    download(source, folder)
    sign_release.write_manifests(folder, VERSION, lambda stem, _: bytes.fromhex(proof['signatures'][stem]))
    return oid, commit, finalize(folder)


def deliver(folder, expected_oid):
    oid, commit, assets = verify_tag(folder, expected_oid)
    if expected_oid is None:
        with Path(os.environ['GITHUB_OUTPUT']).open('a', encoding='ascii') as output:
            output.write(f'object={oid}\n')
        print('Verified', TAG, commit, len(assets), 'files. Read only.')
        return
    draft = beta.create_draft(folder, assets)

    def confirm():
        beta.checked_draft(check_target(commit), assets, draft)
        require(tag_object() == oid, 'tag moved before publication')

    beta.publish_draft(draft, assets, before_publish=confirm)


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    commands = parser.add_subparsers(dest='operation', required=True)
    local = commands.add_parser('prepare')
    local.add_argument('--commit', required=True)
    local.add_argument('--run', type=int, required=True)
    local.add_argument('--trusted', type=Path, required=True, help='Trusted installed client for update verify')
    commands.add_parser('verify')
    commands.add_parser('publish').add_argument('--verified-object', required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        if args.operation == 'prepare':
            prepare(args.commit, args.run, args.trusted.resolve(strict=True), Path(tmp))
        else:
            deliver(Path(tmp), getattr(args, 'verified_object', None))


if __name__ == '__main__':
    main()
