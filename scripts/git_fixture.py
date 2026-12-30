"""Dispose of both the working directory and Git overrides after each test."""
from contextlib import contextmanager
import os
from pathlib import Path
import subprocess as sp
import tempfile
from unittest.mock import patch


@contextmanager
def isolated_git_repo():
    isolated = {k: v for k, v in os.environ.items() if not k.startswith('GIT_')}
    isolated.update(GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL=os.devnull)
    with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, isolated, clear=True):
        sp.run(['git', 'init', '--quiet', '-b', 'main'], cwd=tmp, check=True)
        yield Path(tmp)
