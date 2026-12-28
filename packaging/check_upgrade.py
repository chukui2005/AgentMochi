"""Check the v1 CLI and config contract with trusted builds, offline and in isolation."""
import argparse
from copy import deepcopy
import json
import os
from pathlib import Path
import subprocess
import tempfile

from build_release import VERSION
from check_artifacts import require

READS = ('status', 'history 1', 'diagnostics', 'settings show', 'summary activity status')


def compatible(old, new, key='root'):
    """Scripts may ignore additional object keys, but not changed values or types."""
    require(type(old) is type(new), f'{key}: changed type')
    if isinstance(old, dict):
        require(old.keys() <= new.keys(), f'{key}: dropped field')
        for name, value in old.items():
            compatible(value, new[name], key + '.' + name)
    elif isinstance(old, list):
        require(len(old) == len(new), f'{key}: changed length')
        for a, b in zip(old, new):
            compatible(a, b, key + '[]')
    else:
        require(old == new, f'{key}: changed value')


def exercise(current, previous, beta):
    with tempfile.TemporaryDirectory(prefix='mochi-contract-') as tmp:
        env = dict(os.environ)
        env['PATH'] = str(Path(env['SYSTEMROOT']) / 'System32')

        def profile(name):
            path = Path(tmp) / name
            path.mkdir()
            env.update(dict.fromkeys(('APPDATA', 'LOCALAPPDATA', 'USERPROFILE', 'TEMP',
                                      'TMP', 'HOME', 'CODEX_HOME'), str(path)))
            return path / 'AgentMochi'

        def run(app, *args, ok=True):
            proc = subprocess.run([app, *args], env=env, cwd=tmp, timeout=30,
                                  capture_output=True, creationflags=subprocess.CREATE_NO_WINDOW)
            require((proc.returncode == 0) == ok, f'unexpected exit: {args[0]}')
            return proc.stdout.decode('utf8').strip()

        def read(app):
            values = {cmd: json.loads(run(app, *cmd.split(), '--json')) for cmd in READS}
            for obj in values.values():
                compatible({'schema_version': 1}, obj)
            return values

        root = profile('升级 Upgrade')
        old_version = run(previous, '--version')
        require(run(current, '--version') == 'AgentMochi ' + VERSION, 'wrong release')
        run(previous, 'config', 'init')
        run(previous, 'config', 'interval', '73')
        run(previous, 'account', 'add', 'deepseek', '旧账号')
        run(previous, 'account', 'add', 'codex', 'Offline Codex')
        legacy = tuple(map(int, old_version.split()[-1].split('.'))) < (0, 1, 1)
        if legacy:
            run(previous, 'summary', 'mode', 'smart')
        else:
            run(previous, 'summary', 'show')
        export = Path(tmp) / 'earlier-settings.json'
        run(previous, 'settings', 'export', export)
        original = read(previous)
        config = root / 'config.json'
        saved = config.read_bytes()
        accounts = [dict(id=1, provider='deepseek', alias='旧账号', enabled=False),
                    dict(id=2, provider='codex', alias='Offline Codex', enabled=False)]
        compatible(dict(schema_version=1, refresh_seconds=73, accounts=accounts), json.loads(saved))
        run(current, 'config', 'check')
        after = read(current)
        # v0.1.1 maps retired layouts to the ring. Keep the original snapshot
        # for rollback and compare every other v1 key and value unchanged.
        expected = deepcopy(original)
        summary = expected['settings show']['summary']
        require(summary['mode'] == ('smart' if legacy else 'ball'), 'unexpected source layout')
        summary.update(mode='ball', indicator_style='ring',
                       provider_layout=dict(mode='auto', providers=[]))
        compatible(expected, after)
        compatible({'accounts': [dict(account_id=a['id'], provider=a['provider'], alias=a['alias'],
                                     status='disabled', stale=False, last_success_unix=None, metrics=[])
                                 for a in accounts]}, after['status'])
        compatible({'summary': summary, 'refresh_seconds': 73}, after['settings show'])
        require(config.read_bytes() == saved, 'read-only upgrade changed config')
        run(current, 'config', 'interval', '90')
        run(previous, 'config', 'check')
        original['settings show']['refresh_seconds'] = 90
        compatible(original, read(previous))
        compatible(dict(schema_version=1, refresh_seconds=90, accounts=accounts),
                   json.loads(config.read_bytes()))
        fresh = profile('import')
        run(current, 'settings', 'import', export)
        imported = read(current)
        compatible(after['status'], imported['status'])
        compatible({'summary': summary, 'refresh_seconds': 73}, imported['settings show'])
        require(not (fresh / 'updates.json').exists(), 'unexpected update consent after import')
        if beta:
            run(current, 'update', 'verify', beta)
            # Populate the same on-disk state that a successful Beta check produced.
            cache = fresh / 'updates.json'
            for automatic in (False, True):
                state = dict(automatic=automatic, attempted=1000, checked=1000,
                             offer=dict(payload=(beta / 'update.json').read_text('ascii'),
                                        signature=list((beta / 'update.sig').read_bytes())))
                cache.write_text(json.dumps(state), 'ascii')
                raw = cache.read_bytes()
                run(current, 'update', 'download', '0.0.24', 'portable', ok=False)
                require(cache.read_bytes() == raw, 'old offer changed consent')
        print('PASS', old_version, '->', VERSION, '-> previous: config v1, five JSON views, import, old offer')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--trusted', required=True, type=Path)
    parser.add_argument('--previous', action='append', required=True, type=Path)
    parser.add_argument('--beta', type=Path, help='Signed v0.0.24 public archive directory')
    args = parser.parse_args()
    for old in args.previous:
        exercise(args.trusted.resolve(strict=True), old.resolve(strict=True),
                 args.beta.resolve(strict=True) if args.beta else None)
