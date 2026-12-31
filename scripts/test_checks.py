"""Regression tests for the local and CI entry point, using synthetic data only."""
import os
from pathlib import Path
import subprocess as sp
import sys
import tempfile
import unittest
from unittest.mock import patch

from coverage_report import check_lines, require_python_data, rust_files, wrapper_path
from git_fixture import isolated_git_repo
from impact import ROOT, changes, select
from rust_tests import TestBinary, TestGroup, inventory, resource, results, test_output as run_binary


def package(name, deps=(), tests=()):
    return {'name': 'agentmochi-' + name, 'dependencies': [{'name': 'agentmochi-' + d} for d in deps],
            'targets': [{'kind': ['lib'], 'name': name},
                        *[{'kind': ['test'], 'name': t} for t in tests]]}


PACKAGES = {
    'core': package('core', tests=['history']),
    'windows': package('windows', ['core', 'ui']),
    'ui': package('ui'),
    'adapters': package('adapters', ['core']),
    'cli': package('cli', ['adapters', 'windows'], ['cli', 'balance']),
}


class SelectionTests(unittest.TestCase):
    def test_integrations_and_supplements_are_unioned(self):
        plan = select(PACKAGES, ['crates/agentmochi-cli/tests/cli.rs'],
                      ['cli:cli:version', 'core:lib:update::', 'core:lib:update::'])
        self.assertEqual(plan.selected(), {'core', 'cli'})
        self.assertEqual(plan.filters('cli', 'cli'), {''})
        self.assertEqual(plan.filters('core', 'lib'), {'update::'})
        self.assertFalse(plan.filters('cli', 'balance'))
        self.assertEqual(len(plan.extras), 2)

    def test_unknown_target_is_an_error(self):
        for arg in ('core:invented', 'wrong:lib', 'core:', 'core:lib:'):
            with self.subTest(arg=arg), self.assertRaises(ValueError):
                select(PACKAGES, [], [arg])

    def test_private_unit_helpers_only_expand_to_their_consumers(self):
        oauth = select(PACKAGES, ['crates/agentmochi-cli/src/codex_oauth/tests.rs'])
        self.assertEqual(oauth.filters('cli', 'lib'), {'codex_oauth::', 'monitor::runtime::tests::oauth::'})
        self.assertFalse(oauth.filters('cli', 'balance'))
        for name, pkg, part in [
            ('src/update/tests.rs', 'core', 'update::'),
            ('src/update/fallback_tests.rs', 'adapters', 'update::fallback_tests::'),
            ('src/risk/forecast_history_tests.rs', 'cli', 'risk::forecast_history_tests::'),
        ]:
            plan = select(PACKAGES, [f'crates/agentmochi-{pkg}/{name}'])
            self.assertEqual(plan.selected(), {pkg})
            self.assertEqual(plan.filters(pkg, 'lib'), {part})

    def test_links_cover_new_documents_and_removed_assets(self):
        docs = select(PACKAGES, ['examples/skins/deepseek/README.md'])
        self.assertEqual(docs.checks, {'docs'})
        self.assertFalse(docs.selected())
        path = 'examples/skins/deepseek/skin.json'
        removed = select(PACKAGES, [path, 'examples/skins/deepseek/Skin.json'], removed={path})
        self.assertIn('docs', removed.checks)
        self.assertEqual(removed.packages, {'windows', 'cli'})
        module = 'crates/agentmochi-adapters/src/update/fallback_tests.rs'
        self.assertEqual(select(PACKAGES, [module], removed={module}).packages, {'adapters', 'cli'})

    def test_shared_inputs_include_consumers(self):
        plan = select(PACKAGES, ['crates/agentmochi-ui/src/brand_geometry.rs'])
        self.assertEqual(plan.packages, {'ui', 'windows', 'cli'})
        self.assertIn('text-marks', dict(plan.configurations()))
        self.assertEqual(select(PACKAGES, ['crates/agentmochi-adapters/src/glm.rs']).packages,
                         {'adapters', 'cli'})

    def test_writes_children_assets_and_fallbacks(self):
        for name in ['crates/agentmochi-core/src/history.rs', 'crates/agentmochi-core/src/config.rs',
                     'crates/agentmochi-windows/agentmochi.manifest', 'examples/skins/custom/skin.json']:
            plan = select(PACKAGES, [name])
            self.assertTrue({'windows', 'cli'} <= plan.packages)
        for name in ['Cargo.lock', 'packaging/update-key.pub', 'unknown.build']:
            self.assertEqual(select(PACKAGES, [name]).packages, set(PACKAGES))
        self.assertIn('packaging', select(PACKAGES, ['crates/agentmochi-core/src/update/state.rs']).checks)

    def test_docs_only_and_full_do_not_share_filters(self):
        plan = select(PACKAGES, ['openspec/specs/example/spec.md'])
        self.assertFalse(plan.selected())
        self.assertEqual(plan.checks, {'spec', 'docs'})
        full = select(PACKAGES, [], ['cli:cli:version'], full=True)
        self.assertEqual(full.selected(), set(PACKAGES))
        self.assertEqual(full.filters('cli', 'balance'), {''})
        marks = dict(full.configurations())['text-marks']
        self.assertEqual(marks.filters('windows', 'lib'), {'icon::tests'})
        readme = select(PACKAGES, ['packaging/README.md'])
        self.assertEqual(readme.checks, {'docs'})


class GitTests(unittest.TestCase):
    def setUp(self):
        self.root = self.enterContext(isolated_git_repo())
        (self.root / 'old.md').write_text('initial\n', encoding='utf8')
        self.git('add', '.')
        self.git('commit', '-q', '-m', 'base')

    def git(self, *args):
        sp.run(['git', '-c', 'user.email=checks@example.invalid', '-c', 'user.name=Checks', *args],
               cwd=self.root, check=True, capture_output=True)

    def test_branch_rename_index_unstaged_and_new_files(self):
        self.git('switch', '-q', '-c', 'test')
        self.git('mv', 'old.md', '中文 name.md')
        self.git('commit', '-q', '-m', 'rename')
        for file in ('staged.rs', 'untracked.rs'):
            (self.root / file).write_text('test')
        self.git('add', 'staged.rs')
        (self.root / 'staged.rs').unlink()
        paths, removed = changes(root=self.root)
        self.assertEqual(paths, {'old.md', '中文 name.md', 'staged.rs', 'untracked.rs'})
        self.assertEqual(removed, {'old.md', 'staged.rs'})

    def test_staged_revert_does_not_erase_a_branch_change_from_scope(self):
        self.git('switch', '-q', '-c', 'feature')
        (self.root / 'old.md').write_text('changed\n')
        self.git('commit', '-qam', 'branch edit')
        (self.root / 'old.md').write_text('initial\n')
        self.git('add', 'old.md')
        self.assertEqual(changes(root=self.root), ({'old.md'}, set()))

    def test_head_uses_one_status_for_index_worktree_and_untracked(self):
        self.git('mv', 'old.md', 'new name.md')
        (self.root / 'new name.md').write_text('local edit\n')
        (self.root / 'extra').mkdir()
        (self.root / 'extra' / '文档.md').write_text('text')
        with patch.object(sp, 'Popen', wraps=sp.Popen) as invoked:
            paths, removed = changes('HEAD', self.root)
            self.assertEqual(paths, {'old.md', 'new name.md', 'extra/文档.md'})
            self.assertEqual(removed, {'old.md'})
            self.assertEqual(invoked.call_count, 1)


class ExecutionTests(unittest.TestCase):
    def test_limits(self):
        self.assertEqual(resource('adapters', 'lib', 'parse::tests::decimal'), 'unit')
        self.assertEqual(resource('cli', 'lib', 'monitor::runtime::tests::codex_desktop_upgrade'), 'runtime')
        for pkg, target, name in [('core', 'history', 'roundtrip'), ('cli', 'cli', 'version'),
                                  ('windows', 'lib', 'tray::tests::create'), ('ui', 'lib', 'browser_test'),
                                  ('cli', 'lib', 'git::status')]:
            self.assertNotEqual(resource(pkg, target, name), 'unit')

    def test_empty_target_inventory_is_fatal(self):
        with patch('rust_tests.test_output', return_value=''), self.assertRaises(ValueError):
            inventory(Path('empty.exe'), ROOT, {})

    def test_cli_coverage_needs_a_distinct_child_binary(self):
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            binary = TestBinary('cli', 'records_cli', work / 'test.exe', work)
            job = TestGroup(binary, 'default', 'system', ['sqlite_failure'])
            with self.assertRaisesRegex(ValueError, 'Missing coverage'):
                job.verify_profiles(work)
            for pid in (1, 2):
                (work / f'{job.prefix}100_0-{pid}.profraw').write_bytes(b'test')
            with self.assertRaisesRegex(ValueError, 'subprocess'):
                job.verify_profiles(work)
            (work / f'{job.prefix}200_0-3.profraw').write_bytes(b'cli')
            job.verify_profiles(work)

    def test_missing_duplicate_and_failed_cases_are_errors(self):
        ok = 'test a ... ok\n'
        self.assertEqual(results(ok + 'test b ... ignored, manual\n', ['a', 'b']),
                         {'a': 'ok', 'b': 'ignored'})
        for output in ('', ok + ok, ok + 'test b ... ok\n', 'test a ... FAILED\n'):
            with self.assertRaises(ValueError):
                results(output, ['a'])

    def test_failed_process_preserves_exit_status(self):
        with self.assertRaises(sp.CalledProcessError) as failure:
            run_binary([sys.executable, '-c', 'raise SystemExit(19)'], ROOT, os.environ)
        self.assertEqual(failure.exception.returncode, 19)

    def test_missing_or_below_threshold_coverage_fails_without_rounding(self):
        self.assertEqual(check_lines('example', 7, 10, 70)['percent'], 70)
        for covered, total, minimum in [(0, 0, None), (0, 8, None), (2, 3, 66.67)]:
            with self.assertRaises(ValueError):
                check_lines('example', covered, total, minimum)

    def test_missed_regions_locate_branches_without_recounting_lines(self):
        lines = dict(count=2, covered=1, percent=50)
        # LLVM region fields: start line/column, end line/column, hits, file, expansion, kind.
        data = {
            'files': [{'filename': 'src/lib.rs', 'summary': {'lines': lines}}],
            'functions': [{'filenames': ['unrelated.rs', 'src/lib.rs'], 'regions': [
                [4, 9, 4, 12, 0, 1, 0, 0],
                [4, 1, 4, 3, 1, 1, 0, 0],  # Hit on the same line.
                [3, 2, 3, 8, 0, 1, 0, 0],
                [1, 2, 2, 3, 0, 1, 0, 3],  # Gap, not executable code.
                [7, 4, 7, 9, 0, 0, 0, 0],  # Outside the source filter.
            ]}, {'filenames': ['src/lib.rs'], 'regions': [
                [4, 1, 4, 3, 0, 0, 0, 0],  # Same source in another binary.
                [3, 2, 3, 8, 0, 0, 0, 0],
            ]}],
        }
        self.assertEqual(rust_files(data), {
            Path('src/lib.rs'): dict(lines, missed_regions=[(3, 2, 3, 8), (4, 9, 4, 12)],
                                     partial_regions=[(4, 1, 4, 3)])})

    def test_shared_target_separates_checkouts_and_wrapper_revisions(self):
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp) / 'shared'
            a, b = (Path(tmp) / tree / 'coverage-rustc.rs' for tree in ('a', 'b'))
            for source in (a, b):
                source.parent.mkdir()
                source.write_bytes(b'v1')
            first = wrapper_path(a, target)
            self.assertEqual(first, wrapper_path(a, target))
            self.assertNotEqual(first, wrapper_path(b, target))
            a.write_bytes(b'v2')
            self.assertNotEqual(first, wrapper_path(a, target))

    def test_python_coverage_needs_both_suites(self):
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            (work / '.coverage.scripts.one').write_bytes(b'one')
            (work / '.coverage.packaging.two').touch()
            with self.assertRaisesRegex(ValueError, 'packaging'):
                require_python_data(work)
            (work / '.coverage.packaging.two').write_bytes(b'two')
            require_python_data(work)
