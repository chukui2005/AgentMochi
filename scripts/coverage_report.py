"""Collect profiles during the normal test run, then check merged line counts."""
import json
from pathlib import Path
import subprocess as sp
import sys

from impact import PYTHON_SUITES, ROOT


def instrument(env, work, target):
    sysroot = Path(sp.check_output(['rustc', '+stable', '--print', 'sysroot'], text=True).strip())
    host = sp.check_output(['rustc', '+stable', '--print', 'host-tuple'], text=True).strip()
    llvm = sysroot / 'lib' / 'rustlib' / host / 'bin'
    if not (llvm / 'llvm-cov.exe').is_file():
        raise ValueError('Run rustup component add llvm-tools-preview --toolchain stable')
    wrapper = target / 'checks' / 'coverage-rustc.exe'
    wrapper.parent.mkdir(parents=True, exist_ok=True)
    sp.run(['rustc', '+stable', '--edition=2024', ROOT / 'scripts/coverage-rustc.rs',
            '-o', wrapper], check=True)
    (work / 'profiles').mkdir()
    return llvm, dict(env, RUSTC_WORKSPACE_WRAPPER=str(wrapper),
                      LLVM_PROFILE_FILE=str(work / 'profiles' / '%m-%p.profraw'))


def check_lines(language, covered, total, minimum):
    if not 0 < covered <= total:
        raise ValueError(f'{language}: missing or empty coverage')
    percent = 100 * covered / total
    print(f'{language} lines: {covered}/{total} ({percent:.2f}%)', flush=True)
    if minimum is not None and percent < minimum:
        raise ValueError(f'{language} line coverage {percent:.4f}% below {minimum}%')
    return dict(covered=covered, count=total, percent=percent)


def require_python_data(work):
    for folder in PYTHON_SUITES:
        if not any(p.stat().st_size for p in work.glob(f'.coverage.{folder}.*')):
            raise ValueError(f'Missing Python coverage: {folder}')


def merge(llvm, work, out, objects, packages, python_env, args):
    require_python_data(work)
    profiles = work / 'profiles'
    if not objects or not any(profiles.glob('*.profraw')):
        raise ValueError('Missing LLVM input')
    merged = work / 'tests.profdata'
    sp.run([llvm / 'llvm-profdata.exe', 'merge', '-sparse', profiles, '-o', merged], check=True)
    first, *rest = sorted(objects)
    sources = [Path(p['manifest_path']).parent / 'src' for p in packages.values()]
    command = [llvm / 'llvm-cov.exe', 'export', first, *[f'--object={p}' for p in rest],
               f'--instr-profile={merged}', '--summary-only', '--sources', *sources]
    data = json.loads(sp.check_output(command))['data'][0]
    files = {Path(f['filename']): f['summary']['lines'] for f in data['files']}
    for src in sources:
        if not any(p.is_relative_to(src) and counts['covered'] for p, counts in files.items()):
            raise ValueError(f'No coverage for {src.name} in {src.parent.name}')
    rust = data['totals']['lines']
    (out / 'rust-lines.json').write_text(json.dumps(
        {p.relative_to(ROOT).as_posix(): c for p, c in files.items()}, indent=2), encoding='utf8')

    def coverage(*arguments):
        sp.run([sys.executable, '-m', 'coverage', *arguments], env=python_env, cwd=ROOT, check=True)

    coverage('combine', '--quiet', work)
    coverage('json', '-o', out / 'python.json')
    python = json.loads((out / 'python.json').read_bytes())['totals']
    return {
        'Rust': check_lines('Rust', rust['covered'], rust['count'], args.min_rust_lines),
        'Python': check_lines('Python', python['covered_lines'], python['num_statements'],
                              args.min_python_lines),
    }
