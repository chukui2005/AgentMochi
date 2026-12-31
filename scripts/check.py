"""AgentMochi developer checks. See docs/testing.md for scope and examples."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import json
import os
from pathlib import Path
import shutil
import subprocess as sp
import sys
import tempfile
from time import monotonic

import coverage_report
from impact import PYTHON_SUITES, ROOT, PREFIX, changes, select
import rust_tests


def options():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='compare the worktree with this merge base')
    parser.add_argument('--extra', action='append', default=[], metavar='PACKAGE:TARGET[:FILTER]',
                        help='add a Rust target or name substring, e.g. core:lib:update::')
    parser.add_argument('--all', action='store_true', help='run the whole workspace, including Python')
    parser.add_argument('--plan', action='store_true', help='show selection without executing tests')
    parser.add_argument('--offline', action='store_true', help='use only local tools and cached crates')
    parser.add_argument('--staged-docs', action='store_true', help='validate Markdown in the Git index')
    parser.add_argument('--coverage', action='store_true', help='run the full suite once with coverage')
    parser.add_argument('--min-rust-lines', type=float, metavar='PERCENT')
    parser.add_argument('--min-python-lines', type=float, metavar='PERCENT')
    parser.add_argument('--threads', type=int, default=min(os.cpu_count() or 1, 4),
                        help='parallel unit tests per binary (default up to four)')
    args = parser.parse_args()
    for value in (args.min_rust_lines, args.min_python_lines):
        if value is not None and (not args.coverage or not 0 <= value <= 100):
            parser.error('Line thresholds require --coverage and a percentage from 0 to 100')
    if args.threads < 1:
        parser.error('--threads must be positive')
    return args


def static_checks(plan, packages, args, env, timed):
    commands = {}
    if plan.selected():
        commands['fmt'] = ['cargo', '+stable', 'fmt', '--all', '--', '--check']
        commands['clippy'] = ['cargo', '+stable', 'clippy', '--all-targets', '--locked',
                              *rust_tests.cargo_packages(plan.selected(), packages), '--', '-D', 'warnings']
    if 'docs' in plan.checks:
        commands['docs'] = [sys.executable, '-B', 'scripts/check-doc-links.py',
                            '--staged' if args.staged_docs else '--include-untracked']
    if 'scripts' in plan.checks:
        commands['wrapper fmt'] = ['rustfmt', '+stable', '--edition', '2024',
                                   '--check', 'scripts/coverage-rustc.rs']
    if 'spec' in plan.checks:
        local = None if env.get('GITHUB_ACTIONS') and not args.offline else shutil.which('openspec')
        if not local and args.offline:
            raise ValueError('OpenSpec must be installed for --offline')
        tool = [local] if local else [shutil.which('npx') or 'npx', '--yes', '@fission-ai/openspec@2.4.1']
        commands['spec'] = [*tool, 'validate', '--all', '--strict']

    def verify(label):
        with timed(label):
            sp.run(commands[label], cwd=ROOT, env=env, check=True)

    with ThreadPoolExecutor(max_workers=4) as pool:
        for future in [pool.submit(verify, name) for name in commands]:
            future.result()


def python_tests(folder, env, coverage, work):
    output = work / (folder + '.json')
    cmd = [sys.executable, '-B']
    if coverage:
        env = dict(env, COVERAGE_FILE=env['COVERAGE_FILE'] + '.' + folder)
        sources = ','.join('./' + name for name in PYTHON_SUITES)
        cmd.extend(['-m', 'coverage', 'run', '--parallel-mode', '--source=' + sources])
    cmd.extend(['scripts/python_tests.py', folder, output])
    result = sp.run(cmd, env=env, cwd=ROOT, stdout=sp.PIPE, stderr=sp.STDOUT, text=True,
                    encoding='utf8', errors='replace')
    print(result.stdout, flush=True)
    result.check_returncode()
    return json.loads(output.read_bytes())


def main(args):
    start = monotonic()
    report = dict(seconds={}, python={}, python_ignored={}, rust=[])

    @contextmanager
    def timed(name):
        before = monotonic()
        try:
            yield
        finally:
            elapsed = monotonic() - before
            report['seconds'][name] = elapsed
            print(f'[{name}] {elapsed:.2f}s', flush=True)

    env = dict(os.environ, PYTHONUTF8='1', PYTHONDONTWRITEBYTECODE='1', OPENSPEC_TELEMETRY='0')
    if args.offline:
        env['CARGO_NET_OFFLINE'] = 'true'
    env.setdefault('CARGO_BUILD_JOBS', str(min(os.cpu_count() or 1, 4)))
    env.setdefault('CARGO_PROFILE_DEV_DEBUG', '0')
    env.setdefault('CARGO_PROFILE_TEST_DEBUG', '0')
    full = args.all or args.coverage
    metadata = json.loads(sp.check_output(['cargo', '+stable', 'metadata', '--locked', '--no-deps',
                                          '--format-version=1'], cwd=ROOT, env=env))
    packages = {p['name'].removeprefix(PREFIX): p for p in metadata['packages']}
    target = Path(metadata['target_directory'])
    paths, removed = (set(), set()) if full else changes(args.base)
    plan = select(packages, paths, args.extra, full, removed)
    if args.staged_docs:
        plan.checks.add('docs')
    configurations = dict(plan.configurations())
    print(f'Changed files: {len(paths)} | checks: {sorted(plan.checks)} | packages: {sorted(plan.packages)}'
          f' | targets: {sorted(plan.targets)} | extra: {sorted(plan.extras)}'
          f' | builds: {list(configurations) if plan.selected() else []}',
          flush=True)
    if args.plan:
        return
    if not plan.selected() and not plan.checks:
        print('No changes. Use --extra or --all to request checks.')
        return

    out = target / 'checks' / ('coverage' if args.coverage else 'local')
    out.mkdir(parents=True, exist_ok=True)
    # A failed run must not leave the previous success in its place.
    report_path = out / 'results.json'
    report_path.unlink(missing_ok=True)
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        work = Path(tmp)
        python_env = dict(env, COVERAGE_FILE=str(work / '.coverage'))
        with timed('static'):
            static_checks(plan, packages, args, env, timed)

        def run_suite(folder):
            with timed('python ' + folder):
                return python_tests(folder, python_env, args.coverage, work)

        suites = [p for p in PYTHON_SUITES if p in plan.checks]
        with ThreadPoolExecutor(max_workers=2) as pool:
            for name, results in zip(suites, pool.map(run_suite, suites), strict=True):
                report['python'][name] = results['passed']
                report['python_ignored'][name] = results['ignored']
        if plan.selected():
            if args.coverage:
                llvm, env = coverage_report.instrument(env, work, target)
            with timed('rust'):
                objects = set()
                for feature, config in configurations.items():
                    objects |= rust_tests.execute(config, packages, env, args.threads, report, timed, feature)
            if args.coverage:
                with timed('coverage'):
                    report['lines'] = coverage_report.merge(llvm, work, out, objects, packages, python_env, args)
    report['seconds']['total'] = monotonic() - start
    counts = [s for group in report['rust'] for s in group['cases'].values()]
    total_python = sum(map(len, report['python'].values()))
    report_path.write_text(json.dumps(report, indent=2), encoding='utf8')
    ignored_python = sum(map(len, report['python_ignored'].values()))
    print(f"Rust {counts.count('ok')} passed, {counts.count('ignored')} ignored. "
          f"Python {total_python} passed, {ignored_python} ignored. "
          f"Total {report['seconds']['total']:.2f}s. {report_path}")


if __name__ == '__main__':
    try:
        main(options())
    except sp.CalledProcessError as exc:
        print(str(exc)[:500], file=sys.stderr)
        sys.exit(exc.returncode or 1)
    except (ValueError, OSError) as exc:
        sys.exit(str(exc))
