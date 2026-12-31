"""Use Cargo's current artifacts and libtest's own inventory, never stale glob matches."""
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
import json
from pathlib import Path
import re
import subprocess as sp
import tempfile
from time import monotonic

from impact import ROOT, target_name


# These integration targets invoke the real CARGO_BIN_EXE_agentmochi.
CLI_PROCESS_TARGETS = {
    'balance', 'claude_quota', 'cli', 'cli_commands', 'codex_quota', 'copilot_quota',
    'monitor_commands', 'records_cli', 'settings_accounts', 'summary', 'summary_modes_activity', 'tray_cli',
}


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
    # A desktop application's name can appear in tests that only write SQLite.
    # Classify known consumers before falling back to keywords.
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
    if re.search(r'(^|::|_)(browser|webdriver|desktop)(::|_|$)', name):
        return 'desktop'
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
    if not names:
        raise ValueError(f'Empty libtest inventory in {exe.name}')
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


@dataclass(frozen=True)
class TestBinary:
    package: str
    target: str
    exe: Path
    cwd: Path

    @property
    def required_modules(self):
        return 2 if self.package == 'cli' and self.target in CLI_PROCESS_TARGETS else 1


@dataclass(frozen=True)
class TestGroup:
    binary: TestBinary
    feature: str
    group: str
    names: list[str]

    @property
    def prefix(self):
        return f'{self.feature}-{self.binary.package}-{self.binary.target}-{self.group}-'

    def verify_profiles(self, profiles):
        # %m identifies an instrumented binary and %p a process. Several
        # processes from the same binary cannot stand in for the CLI child.
        modules = set()
        for path in profiles.glob(self.prefix + '*.profraw'):
            if path.stat().st_size:
                modules.add(path.stem.rsplit('-', 1)[0])
                if len(modules) >= self.binary.required_modules:
                    return
        if not modules:
            raise ValueError(f'Missing coverage: {self.prefix}')
        raise ValueError(f'Missing subprocess coverage: {self.prefix}')


def run_group(job, env, threads):
    binary = job.binary
    limit = threads if job.group == 'unit' else 1
    start = monotonic()
    with tempfile.TemporaryDirectory(prefix='mochi-case-') as tmp:
        child = isolated(env, tmp)
        if 'LLVM_PROFILE_FILE' in env:
            profiles = Path(env['LLVM_PROFILE_FILE']).parent
            child['LLVM_PROFILE_FILE'] = str(profiles / (job.prefix + '%m-%p.profraw'))
        output = test_output([binary.exe, '--test-threads', str(limit), '--color', 'never',
                              '--exact', *job.names], binary.cwd, child)
        actual = results(output, job.names)
        if 'LLVM_PROFILE_FILE' in env:
            job.verify_profiles(profiles)
    duration = monotonic() - start
    print(f'{job.feature} {binary.package}:{binary.target} {job.group} x{limit}: '
          f'{len(job.names)} tests in {duration:.2f}s',
          flush=True)
    return dict(feature=job.feature, package=binary.package, target=binary.target, group=job.group,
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
        inventories = {}
        for (pkg, target), exe in binaries.items():
            cwd = Path(packages[pkg]['manifest_path']).parent
            inventories[TestBinary(pkg, target, exe, cwd)] = pool.submit(inventory, exe, cwd, listing)
        for binary, future in inventories.items():
            pkg, target = binary.package, binary.target
            filters = plan.filters(pkg, target)
            groups = defaultdict(list)
            for name in future.result():
                if any(part in name for part in filters):
                    groups[resource(pkg, target, name)].append(name)
            if not groups:
                raise ValueError(f'No matching tests: {pkg}:{target} {filters}')
            objects.add(binary.exe)
            for group, names in groups.items():
                lane = group if group in ('unit', 'desktop') else 'io'
                lanes[lane].append(TestGroup(binary, feature, group, names))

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
        for pkg, target, pattern in unmatched.copy():
            if (pkg, target) == (batch['package'], batch['target']) and any(
                    pattern in n and outcome == 'ok' for n, outcome in batch['cases'].items()):
                unmatched.remove((pkg, target, pattern))
    if unmatched:
        raise ValueError(f'Extra tests not found or ignored: {sorted(unmatched)}')
    if plan.packages:
        with timed('doctests'):
            sp.run(['cargo', '+stable', 'test', '--locked', '--doc',
                    *cargo_packages(plan.packages, packages), '--', '--test-threads', '1'],
                   cwd=ROOT, env=env, check=True)
    return objects
