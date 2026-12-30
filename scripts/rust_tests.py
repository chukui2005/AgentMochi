"""Use Cargo's current artifacts and libtest's own inventory, never stale glob matches."""
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import re
import subprocess as sp
import tempfile
from time import monotonic

from impact import ROOT, target_name


def cargo_packages(names, packages):
    if set(names) == set(packages):
        return ['--workspace']
    return [arg for name in sorted(names) for arg in ('-p', packages[name]['name'])]


def build(plan, packages, env, feature):
    selected = plan.selected()
    expected = {(p, target_name(t)) for p in selected for t in packages[p]['targets']
                if t['test'] and plan.filters(p, target_name(t))}
    args = cargo_packages(selected, packages)
    if feature != 'default':
        args.extend(['--features', feature])
    if selected - plan.packages:
        for target in sorted({t for _, t in expected}):
            if target == 'lib':
                args.append('--lib')
            elif target == 'bin':
                args.append('--bins')
            else:
                args.extend(['--test', target])

    events = sp.check_output(['cargo', '+stable', 'test', '--locked', '--no-run',
                              '--message-format=json-render-diagnostics', *args],
                             cwd=ROOT, env=env)
    ids = {packages[p]['id']: p for p in selected}
    binaries = {}
    objects = set()
    for line in events.splitlines():
        event = json.loads(line)
        if event['reason'] != 'compiler-artifact' or not event['executable'] or event['package_id'] not in ids:
            continue
        target = event['target']
        path = Path(event['executable'])
        if event['profile']['test']:
            key = (ids[event['package_id']], target_name(target))
            if key in binaries:
                raise ValueError(f'Ambiguous test target: {key}')
            binaries[key] = path
        elif target['kind'] == ['bin']:
            objects.add(path)  # Exercised by integration tests via CARGO_BIN_EXE.
    if not expected or expected - binaries.keys():
        raise ValueError(f'No test binary for: {expected - binaries.keys() or selected}')
    return {key: binaries[key] for key in sorted(expected)}, objects


def resource(pkg, target, name):
    # Separate process, storage and native desktop tests from pure libtest threads.
    if re.search(r'(^|::|_)(git|sqlite|database)(::|_|$)', name):
        return 'system'
    if re.search(r'(^|::|_)(browser|webdriver|desktop)(::|_|$)', name):
        return 'desktop'
    module = name.split('::', 1)[0]
    if pkg == 'cli':
        if target not in ('lib', 'bin'):
            return 'integration'
        if module in {'accounts', 'dashboard', 'monitor', 'risk', 'codex', 'copilot', 'connections',
                      'skin', 'sprites', 'codex_oauth', 'codex_package', 'relays', 'statistics', 'summary'}:
            return 'runtime'
    if pkg == 'core' and (target in ('history', 'credentials', 'core')
                          or module in {'history', 'update', 'transfer', 'accounts', 'settings',
                                        'sprites', 'subscriptions', 'usage', 'alerts'}):
        return 'storage'
    if pkg == 'windows' and module in {
            'tray', 'native', 'overlay', 'settings_host', 'autostart', 'installer', 'taskbar',
            'character_window', 'panels', 'details', 'lifecycle'}:
        return 'desktop'
    return 'unit'


def test_output(cmd, cwd, env):
    run = sp.run(cmd, cwd=cwd, env=env, stdout=sp.PIPE, text=True, encoding='utf8', errors='replace')
    if run.returncode:
        print(run.stdout, flush=True)
        run.check_returncode()
    return run.stdout


def inventory(exe, cwd, env):
    output = test_output([exe, '--list', '--format', 'terse'], cwd, env)
    names = []
    for line in output.splitlines():
        name, sep, kind = line.rpartition(': ')
        if not sep or kind not in ('test', 'benchmark'):
            raise ValueError(f'Unexpected libtest inventory: {line!r}')
        names.append(name)
    if len(names) != len(set(names)):
        raise ValueError(f'Duplicate libtest entries in {exe.name}')
    return names


def results(output, expected):
    actual = re.findall(r'^test (.+?) \.\.\. (ok|ignored|FAILED)(?:,.*)?$', output, re.M)
    seen = Counter(name for name, _ in actual)
    wanted = Counter(expected)
    if seen != wanted or any(result == 'FAILED' for _, result in actual):
        raise ValueError(f'Test mismatch: missing={wanted - seen}, unexpected={seen - wanted}')
    return dict(actual)


def isolated(env, tmp):
    paths = ('APPDATA', 'LOCALAPPDATA', 'CODEX_HOME', 'HOME', 'USERPROFILE', 'TMP', 'TEMP')
    return dict(env, **dict.fromkeys(paths, tmp))


def run_group(job, env, threads):
    feature, pkg, target, group, names, exe, cwd = job
    limit = threads if group == 'unit' else 1
    start = monotonic()
    with tempfile.TemporaryDirectory(prefix='mochi-case-') as tmp:
        child = isolated(env, tmp)
        if 'LLVM_PROFILE_FILE' in env:
            prefix = f'{feature}-{pkg}-{target}-{group}-'
            profiles = Path(env['LLVM_PROFILE_FILE']).parent
            child['LLVM_PROFILE_FILE'] = str(profiles / (prefix + '%m-%p.profraw'))
        output = test_output([exe, '--test-threads', str(limit), '--color', 'never',
                              '--exact', *names], cwd, child)
        actual = results(output, names)
        if 'LLVM_PROFILE_FILE' in env and not any(profiles.glob(prefix + '*.profraw')):
            raise ValueError(f'Missing coverage: {prefix}')
    duration = monotonic() - start
    print(f'{feature} {pkg}:{target} {group} x{limit}: {len(names)} tests in {duration:.2f}s',
          flush=True)
    return dict(feature=feature, package=pkg, target=target, group=group,
                seconds=duration, cases=actual)


def execute(plan, packages, env, threads, report, timed, feature):
    with timed('compile ' + feature):
        binaries, objects = build(plan, packages, env, feature)
    unmatched = plan.extras.copy()
    lanes = defaultdict(list)
    with (tempfile.TemporaryDirectory(prefix='mochi-list-') as tmp,
          ThreadPoolExecutor(max_workers=min(threads, 4)) as pool):
        listing = isolated(env, tmp)
        listing['LLVM_PROFILE_FILE'] = str(Path(tmp) / 'list-%m-%p.profraw')
        inventories = []
        for (pkg, target), exe in binaries.items():
            cwd = Path(packages[pkg]['manifest_path']).parent
            inventories.append((pkg, target, exe, cwd, pool.submit(inventory, exe, cwd, listing)))
        for pkg, target, exe, cwd, future in inventories:
            filters = plan.filters(pkg, target)
            groups = defaultdict(list)
            for name in future.result():
                if any(part in name for part in filters):
                    groups[resource(pkg, target, name)].append(name)
            if not groups and '' not in filters:
                raise ValueError(f'No matching tests: {pkg}:{target} {filters}')
            objects.add(exe)
            for group, names in groups.items():
                lane = group if group in ('unit', 'desktop') else 'io'
                lanes[lane].append((feature, pkg, target, group, names, exe, cwd))

    # Database, Git and CLI processes share one slot. Native UI and browser
    # work has its own slot. Only the pure unit lane uses libtest threads.
    def lane_results(lane):
        return [run_group(job, env, threads) for job in lane]

    with ThreadPoolExecutor(max_workers=3) as pool:
        for batches in pool.map(lane_results, lanes.values()):
            report['rust'].extend(batches)
    for batch in report['rust']:
        if batch['feature'] != feature:
            continue
        for key in unmatched.copy():
            if key[:2] == (batch['package'], batch['target']) and any(
                    key[2] in n and outcome == 'ok' for n, outcome in batch['cases'].items()):
                unmatched.remove(key)
    if unmatched:
        raise ValueError(f'Extra tests not found or ignored: {sorted(unmatched)}')
    if plan.packages:
        with timed('doctests'):
            sp.run(['cargo', '+stable', 'test', '--locked', '--doc',
                    *cargo_packages(plan.packages, packages), '--', '--test-threads', '1'],
                   cwd=ROOT, env=env, check=True)
    return objects
