"""Exercise the delivery boundary without a login, network or production signing key."""
import copy
import hashlib
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import zipfile

from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

import beta
import build_release as build
import sign_release


class BetaFixture(unittest.TestCase):
    commit = 'a' * 40

    def setUp(self):
        self.enterContext(patch('builtins.print'))  # Simulated releases must not look like real writes in CI.
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.folder = self.root / 'package'
        self.folder.mkdir()
        self.trusted = self.root / 'trusted.exe'
        self.trusted.write_bytes(hashlib.shake_256(b'fixture').digest(120000))
        self.notes = self.root / 'notes.md'
        self.notes.write_text('Beta notes\n', encoding='utf8')
        self.enterContext(patch.object(beta, 'NOTES', self.notes))
        self.enterContext(patch.object(beta, 'check_binary'))
        self.enterContext(patch.object(beta, 'verify_provider_icons'))
        self.version = self.enterContext(patch.object(beta, 'run', return_value=f'AgentMochi {beta.VERSION}'.encode()))
        self.shell = self.enterContext(patch.object(beta, 'gh', side_effect=AssertionError('real GitHub call')))
        self.gh_api = self.enterContext(patch.object(beta, 'api', side_effect=AssertionError('real API call')))
        self.git = self.enterContext(patch.object(beta.subprocess, 'check_output',
            side_effect=lambda args, **kw: self.commit if 'rev-parse' in args else b''))
        (self.folder / beta.SETUP).write_bytes(b'MZ' + b'i' * 120000)
        build.archive(self.folder / beta.PORTABLE, [('agentmochi.exe', self.trusted),
                      ('README.md', self.notes), ('LICENSE', build.ROOT / 'LICENSE')])
        manifests = self.root / 'manifests'
        build.manifest(manifests, self.folder / beta.SETUP, native=False)
        build.archive(self.folder / beta.WINGET, [(x.name, x) for x in manifests.iterdir()])
        self.sums(True)

    def sums(self, candidate):
        build.write_checksums(self.folder / beta.SUMS, [self.folder / n for n in beta.expected(candidate)[:-1]])

    def fixture_key(self):
        key = Ed25519PrivateKey.generate()
        pin = self.root / 'fixture.pub'
        pin.write_text(key.public_key().public_bytes_raw().hex(), encoding='ascii')
        self.enterContext(patch.object(sign_release, 'PIN', pin))
        return key

    def signed(self):
        key = self.fixture_key()
        for stem, channel in sign_release.channels(beta.VERSION).items():
            data = sign_release.release_data(self.folder, beta.VERSION, channel)
            (self.folder / f'{stem}.json').write_bytes(data)
            (self.folder / f'{stem}.sig').write_bytes(key.sign(data))
        self.sums(False)
        # Only the production executable knows the fixed production key.
        # Use a one-time test key here and run real client verification separately.
        self.enterContext(patch.object(beta, 'check_signed',
                          side_effect=lambda folder, *_: sign_release.verify(folder, beta.VERSION)))
        assets = beta.verify(self.folder, self.trusted)
        return dict(id=42, draft=True, prerelease=False, name=beta.TITLE, tag_name=beta.TAG,
                    body='Beta notes\r\n', assets=[dict(name=n, digest=d, size=s, state='uploaded')
                                                 for n, (s, d) in assets.items()])

    def deliver(self, **options):
        remote = options.get('create') or options.get('publish') is not None
        beta.deliver(self.folder, self.trusted, stable=remote, **options)


class BetaTests(BetaFixture):
    def test_explicit_stable_required_and_old_metadata_still_recognized(self):
        self.assertEqual(sign_release.metadata('0.0.24'), ['update.json', 'update.sig'])
        self.assertEqual(sign_release.metadata(beta.VERSION),
                         ['update.json', 'update.sig', 'stable.json', 'stable.sig'])
        for operation in [dict(create=True), dict(publish=42)]:
            with self.assertRaisesRegex(RuntimeError, '--stable'):
                beta.deliver(self.folder, self.trusted, commit=self.commit, **operation)
        self.gh_api.assert_not_called()

    def test_compatibility_manifest_cannot_replace_stable(self):
        self.signed()
        for ext in ('json', 'sig'):
            (self.folder / ('stable.' + ext)).write_bytes((self.folder / ('update.' + ext)).read_bytes())
        self.sums(False)
        with self.assertRaisesRegex(ValueError, 'channel'):
            self.deliver(create=True, commit=self.commit)
        self.gh_api.assert_not_called()

    def test_default_is_offline_and_rejects_unsigned_or_mixed_outputs(self):
        self.deliver(candidate=True)
        with self.assertRaisesRegex(RuntimeError, 'unexpected release files'):
            self.deliver()
        (self.folder / 'leftover.pack').write_bytes(b'not approved')
        with self.assertRaisesRegex(RuntimeError, 'unexpected release files'):
            self.deliver(candidate=True)
        self.shell.assert_not_called()
        self.gh_api.assert_not_called()

    def test_windows_line_endings_do_not_change_the_zip_or_binary(self):
        source = self.root / 'payload'
        source.write_bytes(b'first\r\nsecond\r\n')
        self.assertEqual(build.entry_bytes('agentmochi.exe', source), source.read_bytes())
        self.assertEqual(build.entry_bytes('LICENSE', source), b'first\nsecond\n')
        win, unix = self.root / 'win.zip', self.root / 'unix.zip'
        build.archive(win, [('README.md', source)])
        source.write_bytes(b'first\nsecond\n')
        build.archive(unix, [('README.md', source)])
        self.assertEqual(win.read_bytes(), unix.read_bytes())
        beta.check_zip(win, {'README.md': source})

    def test_bad_checksums_versions_notes_and_program(self):
        (self.folder / beta.SUMS).write_bytes(b'wrong-checksum')
        with self.assertRaisesRegex(RuntimeError, 'checksum'):
            self.deliver(candidate=True)
        self.sums(True)
        self.version.return_value = b'AgentMochi 0.0.0'
        with self.assertRaisesRegex(RuntimeError, 'application version'):
            self.deliver(candidate=True)
        self.version.return_value = f'AgentMochi {beta.VERSION}'.encode()
        for p in [self.trusted, self.notes]:
            original = p.read_bytes()
            p.write_bytes(b'changed')
            with self.assertRaisesRegex(RuntimeError, 'ZIP mismatch'):
                self.deliver(candidate=True)
            p.write_bytes(original)

    def test_recalculated_checksums_do_not_hide_wrong_manifests_or_extra_entries(self):
        (self.folder / beta.SETUP).write_bytes(b'MZ' + b'x' * 120000)
        self.sums(True)
        with self.assertRaisesRegex(RuntimeError, 'ZIP mismatch'):
            self.deliver(candidate=True)
        with zipfile.ZipFile(self.folder / beta.PORTABLE, 'a') as archive:
            archive.writestr('unexpected.txt', 'extra')
        self.sums(True)
        with self.assertRaisesRegex(RuntimeError, 'ZIP contents'):
            self.deliver(candidate=True)

    def test_signature_mismatch_stops_before_remote(self):
        self.signed()
        self.deliver()
        (self.folder / 'update.sig').write_bytes(bytes(64))
        self.sums(False)
        with self.assertRaises(InvalidSignature):
            self.deliver(create=True, commit=self.commit)
        self.gh_api.assert_not_called()

    def test_no_implicit_authorization(self):
        for opts in [dict(create=True), dict(publish=1), dict(commit=self.commit),
                     dict(candidate=True, create=True, commit=self.commit),
                     dict(publish=0, commit=self.commit), dict(publish=1, create=True, commit=self.commit)]:
            with self.assertRaises(RuntimeError):
                self.deliver(**opts)
        self.gh_api.assert_not_called()

    def test_wrong_commit_or_tag_and_existing_release_stop_creation(self):
        draft = self.signed()
        with self.assertRaisesRegex(RuntimeError, 'checkout'):
            self.deliver(create=True, commit='c' * 40)
        self.gh_api.side_effect = [dict(object=dict(type='commit', sha='b' * 40))]
        with self.assertRaisesRegex(RuntimeError, 'tag target'):
            self.deliver(create=True, commit=self.commit)
        self.gh_api.side_effect = [dict(object=dict(type='commit', sha=self.commit)), [[], [draft]]]
        with self.assertRaisesRegex(RuntimeError, 'already exists'):
            self.deliver(create=True, commit=self.commit)
        self.shell.assert_not_called()

    def test_create_draft_does_not_publish(self):
        draft = self.signed()
        self.shell.side_effect = None
        self.gh_api.side_effect = [dict(object=dict(type='tag', sha='d' * 40)),
                                   dict(object=dict(type='commit', sha=self.commit)), [[]], [[draft]]]
        self.deliver(create=True, commit=self.commit)
        self.shell.assert_called_once()
        args = self.shell.call_args.args
        self.assertNotIn('--prerelease', args)
        for flag in ('--draft', '--verify-tag', '--latest=false'):
            self.assertIn(flag, args)
        self.assertEqual(set(args[-8:]), {str(self.folder / n) for n in beta.expected(False)})
        self.assertFalse(any('body' in c.kwargs for c in self.gh_api.call_args_list))

    def test_remote_drift_or_incomplete_upload_never_publishes(self):
        draft = self.signed()
        for change in [dict(id=7), dict(draft=False), dict(prerelease=True),
                       dict(tag_name='v9.0.1'), dict(body='other notes'),
                       dict(assets=draft['assets'][:-1]), dict(assets=draft['assets']*2),
                       dict(assets=[dict(a, digest=None) for a in draft['assets']]),
                       dict(assets=[dict(a, state='new') for a in draft['assets']])]:
            with self.subTest(change=list(change)):
                self.gh_api.reset_mock()
                self.gh_api.side_effect = [dict(object=dict(type='commit', sha=self.commit)),
                                           dict(draft, **change)]
                with self.assertRaises(RuntimeError):
                    self.deliver(publish=42, commit=self.commit)
                self.assertFalse(any('body' in c.kwargs for c in self.gh_api.call_args_list))

    def test_publish_exact_draft_once_and_never_retry_a_failed_write(self):
        draft = self.signed()
        for end in [dict(draft, draft=False), OSError('offline')]:
            self.gh_api.reset_mock()
            self.gh_api.side_effect = [dict(object=dict(type='commit', sha=self.commit)),
                                       copy.deepcopy(draft), end, end]
            if isinstance(end, OSError):
                with self.assertRaises(OSError):
                    self.deliver(publish=42, commit=self.commit)
            else:
                self.deliver(publish=42, commit=self.commit)
            self.assertEqual(self.gh_api.call_count, 3 if isinstance(end, OSError) else 4)
            self.gh_api.assert_any_call('releases/42', body={
                'draft': False, 'prerelease': False, 'make_latest': 'true'})
            if not isinstance(end, OSError):
                self.gh_api.assert_called_with('releases/latest')
            self.shell.assert_not_called()
