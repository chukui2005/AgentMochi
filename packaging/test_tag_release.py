"""Local GitHub fixture. Never create a real tag, use a production key or call the network."""
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import unittest
from unittest.mock import patch
import zipfile

from cryptography.exceptions import InvalidSignature
import yaml

import beta
import build_release
import check_artifacts
import sign_release
import tag_release as release
from test_beta import BetaFixture


class PublicationTests(BetaFixture):
    oid = 'b' * 40

    def setUp(self):
        super().setUp()
        self.signer = self.enterContext(patch.object(sign_release, 'signing_key', return_value=self.fixture_key()))
        self.command = self.enterContext(patch.object(subprocess, 'run'))
        self.clients = self.enterContext(patch.object(release, 'check_clients'))
        self.winget = self.enterContext(patch.object(build_release, 'run'))
        self.event = self.root / 'event.json'
        self.output = self.root / 'output'
        self.enterContext(patch.dict(os.environ, GITHUB_REPOSITORY=beta.REPOSITORY,
                          GITHUB_SHA=self.commit, GITHUB_EVENT_NAME='push',
                          GITHUB_EVENT_PATH=str(self.event), GITHUB_OUTPUT=str(self.output)))
        self.push()
        self.main = dict(type='commit', sha=self.commit)
        self.ref = dict(type='tag', sha=self.oid)
        self.tag = dict(tag=beta.TAG, object=self.main.copy())
        repo = dict(full_name=beta.REPOSITORY)
        self.run_info = dict(id=23, path='.github/workflows/windows.yml', event='push',
                             head_branch='main', head_repository=repo, repository=repo,
                             head_sha=self.commit, run_attempt=2, conclusion='success')
        jobs = [dict(name=n, head_sha=self.commit, run_attempt=2, conclusion='success')
                for n in ('check', 'package')]
        self.item = dict(id=919, expired=False, workflow_run=dict(id=23),
                         name=f'windows-candidate-{self.commit}-2')
        self.bundle()
        self.records = {
            'git/ref/heads/main': dict(object=self.main),
            'git/ref/tags/' + beta.TAG: dict(object=self.ref),
            'git/tags/' + self.oid: self.tag,
            'actions/runs/23': self.run_info,
            'actions/runs/23/attempts/2/jobs': dict(jobs=jobs),
            'actions/runs/23/artifacts?per_page=100': dict(total_count=1, artifacts=[self.item]),
            'releases/latest': dict(tag_name='v0.0.24'),
        }
        self.drafts = []
        self.public = [dict(tag_name='v0.1.0', draft=False, prerelease=False)]
        self.writes = []
        self.gh_api.side_effect = self.api
        self.shell.side_effect = self.gh

    def bundle(self, extra=False):
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, 'w') as z:
            for name in beta.expected(True):
                z.write(self.folder / name, name)
            if extra:
                z.writestr('../outside', 'unexpected')
        self.archive = buf.getvalue()
        self.item.update(size_in_bytes=len(self.archive), digest='sha256:' + hashlib.sha256(self.archive).hexdigest())

    def push(self, **changes):
        event = dict(ref='refs/tags/' + beta.TAG, created=True, forced=False, deleted=False, after=self.oid)
        self.event.write_text(json.dumps(dict(event, **changes)), encoding='utf8')

    def api(self, path, *, pages=False, body=None, output=None):
        if output is not None:
            self.assertEqual(path, 'actions/artifacts/919/zip')
            output.write(self.archive)
            return
        if path == 'releases?per_page=100':
            self.assertTrue(pages)
            return [self.public, self.drafts]
        if path == 'releases/42':
            if body:
                self.writes.append('publish')
                self.assertEqual(body, dict(draft=False, prerelease=False, make_latest='true'))
                self.drafts[0]['draft'] = False
                self.records['releases/latest'] = self.drafts[0]
            return self.drafts[0]
        self.assertIsNone(body)
        return self.records[path]

    def gh(self, *args):
        self.assertEqual(args[:3], ('release', 'create', beta.TAG))
        self.assertIn('--draft', args)
        self.writes.append('draft')
        files = [Path(n) for n in args[-8:]]
        self.assertEqual([p.name for p in files], beta.expected(False))
        self.assertEqual({p.name: p.read_bytes() for p in files}, self.signed_files)
        assets = [dict(name=p.name, digest='sha256:' + build_release.checksum(p),
                       size=p.stat().st_size, state='uploaded') for p in files]
        self.drafts.append(dict(id=42, tag_name=beta.TAG, body='Beta notes', assets=assets,
                                draft=True, prerelease=False, name=beta.TITLE))

    def approve(self):
        folder = self.root / 'signed'
        folder.mkdir()
        release.prepare(self.commit, 23, self.trusted, folder)
        self.signed_files = {p.name: p.read_bytes() for p in folder.iterdir()}
        self.command.assert_called_once()
        self.signer.assert_called_once()
        self.assertEqual(self.command.call_args.args[0][:3], ['git', 'tag', '-a'])
        self.tag['message'] = self.command.call_args.kwargs['input'].decode('ascii') + '\n'
        self.signer.side_effect = AssertionError('CI must never sign')
        self.assertFalse(self.writes)

    def cli(self, *args):
        with patch.object(sys, 'argv', ['tag_release.py', *args]):
            release.main()

    def prepare_cli(self):
        self.cli('prepare', '--run', '23', '--commit', self.commit, '--trusted', str(self.trusted))

    def publish_cli(self):
        self.cli('publish', '--verified-object', self.oid)

    def test_prepare_verify_then_publish_exact_same_bytes(self):
        self.approve()
        self.winget.assert_called_once()
        self.clients.assert_called_once_with(self.root / 'signed', self.trusted)
        self.cli('verify')
        self.assertEqual(self.output.read_text('ascii'), f'object={self.oid}\n')
        self.assertFalse(self.writes)
        self.publish_cli()
        self.assertEqual(self.writes, ['draft', 'publish'])
        with self.assertRaisesRegex(RuntimeError, 'new stable'):
            self.publish_cli()
        self.assertEqual(self.writes, ['draft', 'publish'])
        self.command.assert_called_once()
        self.clients.assert_called_once()

    def test_client_rejection_checks_gate_local_tag(self):
        self.clients.side_effect = check_artifacts.check_clients
        passed = subprocess.CompletedProcess('client', 0, stdout=b'OK')
        for code, error in [(101, b'crash'), (1, b'storage error'), (0, b'')]:
            with self.subTest(code=code):
                self.command.reset_mock()
                self.command.side_effect = [passed, subprocess.CompletedProcess('client', code, stderr=error)]
                with self.assertRaisesRegex(RuntimeError, 'specific client rejection'):
                    self.prepare_cli()
                self.assertEqual(self.command.call_count, 2)
                for call in self.command.call_args_list:
                    self.assertTrue(self.trusted.samefile(call.args[0][0]))
        self.assertFalse(self.writes)

    def test_old_latest_cannot_hide_a_higher_stable_version(self):
        self.public.append(dict(tag_name='v9.9.9', draft=False, prerelease=False))
        with self.assertRaisesRegex(RuntimeError, 'new stable'):
            self.prepare_cli()
        self.signer.assert_not_called()
        self.command.assert_not_called()

    def test_reject_untrusted_runs_and_partial_reruns_before_signing(self):
        jobs = self.records['actions/runs/23/attempts/2/jobs']['jobs']
        for record, changes in [
            (self.main, dict(sha=self.oid)), (self.run_info, dict(event='pull_request')),
            (self.run_info, dict(head_branch='dev')), (self.run_info, dict(head_sha=self.oid)),
            (self.run_info, dict(head_repository=dict(full_name='other/fork'))),
            (self.run_info, dict(path='unreviewed.yml')), (self.run_info, dict(conclusion='failure')),
            (jobs[1], dict(run_attempt=1)), (jobs[1], dict(conclusion='skipped')),
            (self.item, dict(expired=True)), (self.item, dict(name='another-build')),
            (self.item, dict(digest='sha256:bad')), (self.item, dict(workflow_run=dict(id=4))),
        ]:
            with self.subTest(changes=changes), patch.dict(record, changes), self.assertRaises(RuntimeError):
                self.prepare_cli()
        self.signer.assert_not_called()
        self.command.assert_not_called()

    def test_reject_extra_files_and_invalid_checksum_inside_valid_archive(self):
        out = self.root / 'download'
        out.mkdir()
        source = dict(artifact=919)
        self.bundle(extra=True)
        with self.assertRaisesRegex(RuntimeError, 'entries'):
            release.download(self.item | source, out)
        self.assertFalse((self.root / 'outside').exists())
        (self.folder / beta.SUMS).write_bytes(b'bad')
        self.bundle()
        with self.assertRaisesRegex(RuntimeError, 'checksum'):
            release.download(self.item | source, out)

    def test_reject_extra_portable_files_even_with_matching_outer_digest(self):
        with zipfile.ZipFile(self.folder / beta.PORTABLE, 'a') as z:
            z.writestr('extra.txt', b'unexpected')
        self.sums(True)
        self.bundle()
        with self.assertRaisesRegex(RuntimeError, 'ZIP contents'):
            self.prepare_cli()
        self.signer.assert_not_called()

    def test_reject_moved_lightweight_or_unrelated_tag(self):
        self.approve()
        for change in [dict(created=False), dict(forced=True), dict(deleted=True),
                       dict(ref='refs/tags/v9.1.0'), dict(after='d' * 40)]:
            self.push(**change)
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                self.cli('verify')
        self.push(after=self.commit)
        with patch.dict(self.ref, type='commit'), self.assertRaisesRegex(RuntimeError, 'annotated'):
            self.cli('verify')
        with self.assertRaisesRegex(RuntimeError, 'changed after'):
            self.cli('publish', '--verified-object', 'd' * 40)
        self.assertFalse(self.writes)

    def test_both_signatures_and_the_run_binding_are_mandatory(self):
        self.approve()
        for part, key in [('source', 'commit'), ('signatures', 'stable'), ('signatures', 'update')]:
            proof = json.loads(self.tag['message'])
            proof[part][key] = '00' * 64
            with self.subTest(key=key), patch.dict(self.tag, message=json.dumps(proof)), self.assertRaises(InvalidSignature):
                self.publish_cli()
        self.item['id'] += 1
        with self.assertRaisesRegex(RuntimeError, 'source changed'):
            self.publish_cli()
        self.assertFalse(self.writes)

    def test_existing_draft_and_incomplete_upload_stop_publication(self):
        self.approve()
        self.drafts.append(dict(tag_name=beta.TAG, draft=True, prerelease=False))
        with self.assertRaisesRegex(RuntimeError, 'already exists'):
            self.publish_cli()
        self.assertFalse(self.writes)
        self.drafts.clear()

        def partial(*args):
            result = self.gh(*args)
            if self.drafts:
                self.drafts[0]['assets'].pop()
            return result

        self.shell.side_effect = partial
        with self.assertRaisesRegex(RuntimeError, 'remote files'):
            self.publish_cli()
        self.assertEqual(self.writes, ['draft'])

    def test_reject_changed_assets_in_final_release_listing(self):
        self.approve()

        def remove(path, **kwargs):
            result = self.api(path, **kwargs)
            if path == 'releases/42':
                self.drafts[0] = dict(result, assets=result['assets'][:-1])
            return result

        self.gh_api.side_effect = remove
        with self.assertRaisesRegex(RuntimeError, 'remote files'):
            self.publish_cli()
        self.assertEqual(self.writes, ['draft'])

    def test_stop_if_tag_moves_during_final_draft_read(self):
        self.approve()

        def move(path, **kwargs):
            result = self.api(path, **kwargs)
            if path == 'releases/42' and 'body' not in kwargs:
                self.ref['sha'] = 'c' * 40
            return result

        self.gh_api.side_effect = move
        with self.assertRaisesRegex(RuntimeError, 'moved before'):
            self.publish_cli()
        self.assertEqual(self.writes, ['draft'])


class WorkflowTests(unittest.TestCase):
    def test_transient_reads_retry_but_release_writes_never_repeat(self):
        failure = subprocess.CalledProcessError(1, 'gh', stderr=b'EOF')
        success = subprocess.CompletedProcess('gh', 0, stdout=b'{}')
        with patch.object(beta.time, 'sleep') as wait, patch.object(subprocess, 'run') as command:
            command.side_effect = [failure, success]
            self.assertEqual(beta.api('actions/runs/23'), {})
            wait.assert_called_once()
            command.side_effect = failure
            command.reset_mock()
            with self.assertRaises(subprocess.CalledProcessError):
                beta.api('releases/42', body={'draft': False})
            command.assert_called_once()
            command.reset_mock()
            with self.assertRaises(subprocess.CalledProcessError):
                beta.gh('release', 'create', beta.TAG)
            command.assert_called_once()

    def test_release_cannot_rebuild_or_write_before_verification(self):
        base = beta.ROOT / '.github' / 'workflows'
        windows = yaml.load((base / 'windows.yml').read_bytes(), Loader=yaml.BaseLoader)
        self.assertEqual(windows['on']['push'], {'branches': ['main']})
        self.assertEqual(set(windows['jobs']), {'check', 'package'})
        self.assertEqual(windows['permissions'], {'contents': 'read'})
        self.assertIn('pull_request', windows['on'])
        self.assertIn('workflow_dispatch', windows['on'])
        text = (base / 'publish-release.yml').read_text('utf8')
        workflow = yaml.load(text, Loader=yaml.BaseLoader)
        self.assertEqual(workflow['on'], {'push': {'tags': ['v*']}})
        self.assertEqual(workflow['permissions'], {'contents': 'read', 'actions': 'read'})
        self.assertEqual(set(workflow['jobs']), {'verify', 'publish'})
        self.assertNotIn('permissions', workflow['jobs']['verify'])
        publish = workflow['jobs']['publish']
        self.assertEqual(publish['needs'], 'verify')
        self.assertEqual(publish['permissions'], {'contents': 'write', 'actions': 'read'})
        for forbidden in ('cargo ', 'rustup ', 'Build-WindowsRelease', 'makensis', 'scripts/check.py',
                          'secrets.', 'sign_release.py sign'):
            self.assertNotIn(forbidden, text)
