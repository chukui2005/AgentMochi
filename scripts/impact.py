"""Select local checks. The full CI run never needs git history."""
from dataclasses import dataclass, field
from pathlib import Path, PurePosixPath
import subprocess as sp


ROOT = Path(__file__).resolve().parents[1]
PYTHON_SUITES = ('scripts', 'packaging')
FULL_CHECKS = {'docs', 'spec', *PYTHON_SUITES}
PREFIX = 'agentmochi-'
# Only verified cfg(test) modules may bypass downstream package selection.
# The update state tests share helpers with update::tests, and OAuth fixtures
# are also imported by the monitor. Unlisted paths stay conservative.
TEST_MODULES = {
    ('adapters', 'src/update/fallback_tests.rs'): ('lib', 'update::fallback_tests::'),
    ('cli', 'src/risk/forecast_history_tests.rs'): ('lib', 'risk::forecast_history_tests::'),
    ('core', 'src/update/tests.rs'): ('lib', 'update::'),
    ('core', 'src/sprites/store/tests.rs'): ('lib', 'sprites::store::'),
    ('ui', 'src/dashboard/tests.rs'): ('lib', 'dashboard::'),
    ('windows', 'src/ring/strip/tests.rs'): ('lib', 'ring::strip::'),
    ('windows', 'src/settings_window/sprites/tests.rs'): ('lib', 'settings_window::sprites::'),
    ('cli', 'src/skin/tests.rs'): ('bin', 'skin::'),
    ('cli', 'src/monitor/runtime/tests.rs'): ('lib', 'monitor::runtime::tests::'),
    ('cli', 'src/monitor/runtime/tests/oauth.rs'): ('lib', 'monitor::runtime::tests::oauth::'),
    ('cli', 'src/codex_oauth/tests.rs'): ('lib', 'codex_oauth::', 'monitor::runtime::tests::oauth::'),
}


def changes(base=None, root=ROOT):
    def git(*args):
        return sp.check_output(['git', *args], cwd=root).decode('utf8')

    if not base:
        refs = git('for-each-ref', '--format=%(refname)', 'refs/remotes', 'refs/heads').splitlines()
        base = next((r for r in ('refs/remotes/upstream/main', 'refs/remotes/origin/main',
                                 'refs/heads/main') if r in refs), None)
    if not base:
        raise ValueError('No main reference. Use --base REF or --all.')
    # Each NUL-delimited v1 record has two status bytes and a space. With
    # rename detection off both paths are present, including staged reversions.
    status = git('--no-optional-locks', 'status', '--porcelain=v1', '-z', '--no-renames',
                 '--untracked-files=all')
    paths, removed = set(), set()
    for entry in status.split('\0')[:-1]:
        paths.add(entry[3:])
        if 'D' in entry[:2]:
            removed.add(entry[3:])
    if base == 'HEAD':
        print('Base HEAD')
        return paths, removed
    commit = git('rev-parse', '--verify', '--end-of-options', base + '^{commit}').strip()
    start = git('merge-base', 'HEAD', commit).strip()
    print(f'Base {base} ({start[:10]})')
    branch = git('diff', '--no-renames', '--name-status', '-z', start, 'HEAD', '--')
    entries = iter(branch.split('\0')[:-1])
    for code, path in zip(entries, entries, strict=True):
        paths.add(path)
        if code == 'D':
            removed.add(path)
    return paths, removed


def target_name(target):
    kind = target['kind'][0]
    return target['name'] if kind == 'test' else kind


@dataclass
class Plan:
    packages: set = field(default_factory=set)  # all tests, including doc tests
    targets: set = field(default_factory=set)  # (short package, target)
    extras: set = field(default_factory=set)  # (short package, target, substring)
    checks: set = field(default_factory=set)

    def configurations(self):
        yield 'default', self
        if 'windows' in self.packages:
            yield 'text-marks', Plan(extras={('windows', 'lib', 'icon::tests')})

    def selected(self):
        return self.packages | {pkg for pkg, _ in self.targets} | {pkg for pkg, _, _ in self.extras}

    def filters(self, pkg, target):
        if pkg in self.packages or (pkg, target) in self.targets:
            return {''}
        return {s for p, t, s in self.extras if (p, t) == (pkg, target)}


def select(packages, paths, extras=(), full=False, removed=()):
    plan = Plan()

    def everything(reason):
        print('Full checks:', reason)
        plan.packages.update(packages)
        plan.checks.update(FULL_CHECKS)

    for arg in extras:
        parts = arg.split(':', 2)
        if len(parts) < 2 or not parts[1] or (len(parts) == 3 and not parts[2]):
            raise ValueError('Expected --extra PACKAGE:TARGET[:FILTER]')
        pkg, target = parts[:2]
        if pkg not in packages or target not in {target_name(t) for t in packages[pkg]['targets']}:
            raise ValueError(f'Unknown package or target: {arg}')
        plan.extras.add((pkg, target, parts[2] if len(parts) == 3 else ''))

    if full:
        everything('--all')
        return plan

    # Even case-only renames can invalidate a link in an unchanged document.
    if removed:
        plan.checks.add('docs')
    for name in sorted(paths):
        path = PurePosixPath(name)
        if name.startswith('openspec/'):
            plan.checks.update(('spec', 'docs'))
        elif name.startswith('docs/') or path.suffix.lower() == '.md':
            plan.checks.add('docs')
        elif name in ('scripts/check-doc-links.py', 'scripts/test_doc_links.py'):
            plan.checks.update(('docs', 'scripts'))
        elif name in ('scripts/test_checks.py', 'scripts/git_fixture.py'):
            plan.checks.add('scripts')
        elif name.startswith('packaging/') and name != 'packaging/update-key.pub':
            plan.checks.update(('packaging', 'docs'))
            if path.suffix.lower() in ('.nsi', '.ps1'):
                plan.packages.update(('windows', 'cli'))
        elif name.startswith('examples/skins/'):
            plan.packages.update(('cli', 'windows'))
        elif name.startswith('crates/') and len(path.parts) >= 3:
            pkg = path.parts[1].removeprefix(PREFIX)
            if pkg not in packages or path.name == 'Cargo.toml':
                everything(name)
                break
            rel = '/'.join(path.parts[2:])
            targets = packages[pkg]['targets']
            module = TEST_MODULES.get((pkg, rel))
            if module and name not in removed:
                target, *filters = module
                plan.extras.update((pkg, target, part) for part in filters)
                continue
            if rel == f'tests/{path.stem}.rs' and any(
                    t['kind'] == ['test'] and t['name'] == path.stem for t in targets):
                plan.targets.add((pkg, path.stem))
                continue
            plan.packages.add(pkg)
            # Assets, the build-time manifest and process boundaries aren't
            # necessarily modelled by Cargo's normal dependency graph.
            if rel.startswith(('src/update', 'src/installer', 'src/settings_window/updates')):
                plan.checks.add('packaging')
            if rel.startswith(('assets/', 'src/marks/', 'src/sprites', 'src/skin', 'src/hd')):
                plan.packages.update(('cli', 'windows'))
            if rel.startswith(('src/config', 'src/transfer', 'src/history', 'src/credentials')):
                plan.packages.add('cli')
        else:
            everything(name)
            break

    # Follow reverse local dependencies, including build and dev dependencies.
    pending = list(plan.packages)
    while pending:
        changed = pending.pop()
        for name, pkg in packages.items():
            if name not in plan.packages and any(
                    d['name'] == packages[changed]['name'] for d in pkg['dependencies']):
                plan.packages.add(name)
                pending.append(name)
    return plan
