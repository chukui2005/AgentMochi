"""Exercise the link checker against a disposable index, independent of the worktree."""
from importlib.util import module_from_spec, spec_from_file_location
import os
from pathlib import Path
import subprocess as sp
import sys
import tempfile
import unittest
from unittest.mock import patch


class StagedDocsTests(unittest.TestCase):
    def test_staged_docs_use_constant_git_calls_and_exact_index_bytes(self):
        spec = spec_from_file_location('links', Path(__file__).with_name('check-doc-links.py'))
        checker = module_from_spec(spec)
        spec.loader.exec_module(checker)
        isolated = {k: v for k, v in os.environ.items() if not k.startswith('GIT_')}
        isolated.update(GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL=os.devnull)
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, isolated, clear=True):
            root = checker.ROOT = Path(tmp)
            checker.git('init', '--quiet')
            for i in range(4):
                (root / f'{i}.md').write_text(f'[next]({(i + 1) % 4}.md)\n', encoding='utf8')
            doc = root / '中文 name.md'
            doc.write_text('\ufeff[ok](0.md)\n\0inside\n', encoding='utf8')
            checker.git('add', '--', '.')
            doc.write_text('[bad](missing.md)', encoding='utf8')
            with patch.object(sys, 'argv', ['check-doc-links.py', '--staged']):
                with patch.object(sp, 'Popen', wraps=sp.Popen) as start:
                    self.assertEqual(checker.main(), 0)
                    git_calls = [c for c in start.call_args_list if c.args[0][0] == 'git']
                    self.assertLessEqual(len(git_calls), 2, 'batch the index instead of starting Git per file')
                checker.git('add', '--', doc.name)
                doc.write_text('[ok](0.md)', encoding='utf8')
                self.assertEqual(checker.main(), 1)
            with patch.object(sys, 'argv', ['check-doc-links.py']):
                self.assertEqual(checker.main(), 0)
