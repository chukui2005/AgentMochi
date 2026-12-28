"""Benchmark the isolated MonitorService on Windows. No GUI or real account access."""
import argparse
import ctypes as c
from ctypes import wintypes as w
import json
import os
from pathlib import Path
import re
import secrets
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import threading
import time

if sys.platform != "win32" or c.sizeof(w.HANDLE) != 8:
    raise SystemExit("Use 64-bit Python on Windows.")

HERE = Path(__file__).resolve().parent
ROOT = next(p for p in HERE.parents if (p / "crates/agentmochi-core/src/history.rs").is_file())
OUTPUT = ROOT / "target" / "resident"
DEFAULT_DEPS = ROOT / "target" / "release" / "deps"
CPUS = os.cpu_count() or 1


def name(value):
    if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]*", value):
        raise argparse.ArgumentTypeError("Use a simple name, without a path.")
    return value


def output(filename):
    path = OUTPUT / name(filename)
    if path.resolve().parent != OUTPUT.resolve() or path.is_symlink():
        raise ValueError("Output must be a regular file under target/resident")
    return path


def executable(version):
    return output(f"resident-{version}.exe")


def build(args):
    deps = args.deps.resolve()
    cmd = ["rustc", "--edition=2024", "-C", "opt-level=s", "-C", "lto=thin", "-C", "strip=symbols",
           "-L", f"dependency={deps}", str(HERE / "resident_probe.rs"), "-o", str(executable(args.version))]
    if args.static_msvc:
        # Packaging builds proc macros for the host and the client for the explicit target.
        triple = "x86_64-pc-windows-msvc"
        if deps.parts[-3:] != (triple, "release", "deps"):
            raise ValueError(f"Expected --deps .../{triple}/release/deps")
        host_deps = deps.parents[2] / "release" / "deps"
        if not host_deps.is_dir():
            raise FileNotFoundError(host_deps)
        cmd += ["--target", triple, "-Ctarget-feature=+crt-static", "-L", f"dependency={host_deps}"]
    for crate in ("agentmochi_cli", "agentmochi_windows", "agentmochi_adapters"):
        matches = list(deps.glob(f"lib{crate}-*.rlib"))
        if not matches:
            raise RuntimeError(f"Missing {crate} rlib in {deps}")
        lib = max(matches, key=lambda p: p.stat().st_mtime_ns)
        print(lib.name, file=sys.stderr, flush=True)
        cmd += ["--extern", f"{crate}={lib}"]
    for directory in sorted((deps.parent / "build").glob("*/out")):
        if any(directory.glob("*.lib")):
            cmd += ["-L", f"native={directory}"]
    env = dict(os.environ, TEMP=str(OUTPUT), TMP=str(OUTPUT))
    subprocess.run(cmd, check=True, cwd=OUTPUT, env=env)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(required=True)
    b = sub.add_parser("build", help="Link a probe against existing release libraries using rustc")
    b.add_argument("version", type=name)
    b.add_argument("--deps", type=Path, default=DEFAULT_DEPS)
    b.add_argument("--static-msvc", action="store_true",
                   help="Link against the explicit x64 MSVC target used by Build-WindowsRelease.ps1")
    b.set_defaults(handler=build)
    r = sub.add_parser("run", help="Measure one or more probes in separate fresh profiles")
    r.add_argument("versions", type=name, nargs="+")
    r.add_argument("--warmup", type=float, default=3)
    r.add_argument("--seconds", type=float, default=20)
    r.add_argument("--repeat", type=int, default=1)
    r.add_argument("--scenario", choices=["normal", "dense", "both"], default="both")
    r.add_argument("--offline-transport", action="store_true")
    r.add_argument("--out", type=name, default="results.json", help="JSON filename under target/resident")
    r.set_defaults(handler=run)
    args = parser.parse_args()
    if not OUTPUT.resolve().is_relative_to((ROOT / "target").resolve()):
        parser.error("target/resident must be under target")
    OUTPUT.mkdir(parents=True, exist_ok=True)
    args.handler(args)


PROVIDERS = ("deepseek", "kimi", "claude_code", "codex", "cursor", "siliconflow",
             "glm", "github_copilot", "openrouter")


def write_json(path, data):
    path.parent.mkdir(exist_ok=True, parents=True)
    path.write_text(json.dumps(data, separators=(",", ":")), encoding="utf8")


def metrics_at(provider, now, age):
    if provider in ("deepseek", "kimi"):
        cents = (1251 if provider == "deepseek" else 827) + age // 900
        return [dict(kind="balance", currency="CNY", available=f"{cents // 100}.{cents % 100:02}")]
    if provider == "claude_code":
        result = []
        for ident, minutes in (("five_hour", 300), ("seven_day", 10080)):
            window = minutes * 60
            offset = (window * 3 // 4 - age) % window
            used = offset * 68 // window
            result.append(dict(kind="quota", limit_id=ident, duration_minutes=minutes,
                               used_percent=str(used), remaining_percent=str(100 - used),
                               reset_at_unix=now - age + window - offset))
        return result
    if provider == "glm":
        return [dict(kind="tokens_limit", percentage="42", reset_at_unix=now + 7200)]
    if provider == "github_copilot":
        return [dict(kind="copilot_quota", quota_type="premium_interactions", entitlement_requests=300,
                     used_requests=75, remaining_percentage="75", reset_at_unix=now + 7200,
                     unlimited=False)]
    if provider == "openrouter":
        return [dict(kind="key_limit", currency="USD", limit_state="limited",
                     limit="100", remaining="63", used="37")]
    # Codex needs a grant to read a disk snapshot. No Cursor/SiliconFlow meter.
    return []


def fixtures(base, scenario):
    root = base / "AgentMochi"
    root.mkdir()
    accounts = [dict(id=i, provider=p, enabled=True, alias=f"Local {i}")
                for i, p in enumerate(PROVIDERS, 1)]
    write_json(root / "config.json", dict(schema_version=1, refresh_seconds=180, accounts=accounts))
    write_json(root / "updates.json", dict(automatic=False))
    source = (ROOT / "crates/agentmochi-core/src/history.rs").read_text(encoding="utf8")
    ddl = source.split('const INIT_SCHEMA_SQL: &str = "', 1)[1].split('"', 1)[0]

    def constant(name):
        value = re.search(rf"const {name}: i32 = ([0-9A-Fa-f_x]+);", source).group(1)
        return int(value, 0)

    now = int(time.time())
    count, interval = (3840, 180) if scenario == "dense" else (11, 1200)
    db_path = root / "history.sqlite3"
    db = sqlite3.connect(db_path)
    try:
        db.executescript(ddl)
        db.execute(f"PRAGMA application_id={constant('APPLICATION_ID')}")
        db.execute(f"PRAGMA user_version={constant('SCHEMA_VERSION')}")
        sql = "INSERT INTO samples(provider,account_id,sampled_unix,metrics_json) VALUES (?,?,?,?)"
        for key, provider in enumerate(PROVIDERS, 1):
            values = metrics_at(provider, now, 0)
            if not values:
                continue
            if provider == "claude_code":
                windows = [{k: v for k, v in m.items() if k not in ("kind", "remaining_percent")}
                           for m in values]
                write_json(root / "quota/claude" / f"{key}.json", dict(
                    schema_version=1, account_id=key, observed_at_unix=now, windows=windows))
            else:
                write_json(root / "snapshots" / provider / f"{key}.json", dict(
                    schema_version=1, account_id=key, provider=provider, status="ok",
                    last_success_unix=now, last_attempt_unix=now, metrics=values))
            db.executemany(sql, (
                (provider, str(key), now-age,
                 json.dumps(metrics_at(provider, now, age), separators=(",", ":")))
                for age in range((count-1)*interval, -1, -interval)
            ))
        db.commit()
        rows, keys = db.execute("SELECT COUNT(*), COUNT(DISTINCT account_id) FROM samples").fetchone()
        if rows != 6 * count or keys != 6:
            raise RuntimeError("Incomplete history fixture")
    finally:
        db.close()
    return dict(history_rows=rows, historical_accounts=keys, interval_s=interval, db_bytes=db_path.stat().st_size)


def environment(base):
    token = secrets.token_hex(16)
    (base / ".fixture").write_text(token, encoding="ascii")
    keep = ("SYSTEMROOT", "WINDIR", "SYSTEMDRIVE", "NUMBER_OF_PROCESSORS",
            "PROCESSOR_ARCHITECTURE", "OS")
    env = {key: os.environ[key] for key in keep if key in os.environ}
    for key in ("APPDATA", "LOCALAPPDATA", "USERPROFILE", "HOME", "TEMP", "TMP", "CODEX_HOME"):
        env[key] = str(base)
    env["MOCHI_RESIDENT_FIXTURE"] = token
    env["PATH"] = str(Path(env["SYSTEMROOT"]) / "System32")
    return env


class Counters(c.Structure):
    # PROCESS_MEMORY_COUNTERS_EX2. PrivateUsage is committed bytes.
    _fields_ = [("cb", w.DWORD), ("faults", w.DWORD)] + [
        (k, c.c_size_t) for k in
        "peak_ws ws peak_paged paged peak_nonpaged nonpaged page peak_page commit private_ws".split()
    ] + [("shared", c.c_uint64)]


class ProcessEntry(c.Structure):
    _fields_ = [
        ("size", w.DWORD), ("usage", w.DWORD), ("pid", w.DWORD), ("heap", c.c_size_t),
        ("module", w.DWORD), ("threads", w.DWORD), ("parent", w.DWORD),
        ("priority", w.LONG), ("flags", w.DWORD), ("exe", w.WCHAR * 260),
    ]


KERNEL = c.WinDLL("kernel32", use_last_error=True)
KERNEL.GetProcessTimes.argtypes = [w.HANDLE] + [c.POINTER(c.c_uint64)] * 4
KERNEL.GetProcessHandleCount.argtypes = [w.HANDLE, c.POINTER(w.DWORD)]
KERNEL.K32GetProcessMemoryInfo.argtypes = [w.HANDLE, c.POINTER(Counters), w.DWORD]
KERNEL.CreateToolhelp32Snapshot.argtypes = [w.DWORD, w.DWORD]
KERNEL.CreateToolhelp32Snapshot.restype = w.HANDLE
KERNEL.Process32FirstW.argtypes = [w.HANDLE, c.POINTER(ProcessEntry)]
KERNEL.Process32NextW.argtypes = [w.HANDLE, c.POINTER(ProcessEntry)]
KERNEL.CloseHandle.argtypes = [w.HANDLE]


def cpu_ticks(handle):
    created, exited, kernel, user = (c.c_uint64() for _ in range(4))
    if not KERNEL.GetProcessTimes(handle, created, exited, kernel, user):
        raise c.WinError(c.get_last_error())
    return kernel.value + user.value


def cpu_stats(ticks, elapsed):
    used = ticks / 1e7  # FILETIME units are 100 ns
    return dict(cpu_seconds=round(used, 4), elapsed=round(elapsed, 3),
                cpu_percent=round(100 * used / elapsed / CPUS, 4),
                single_core_percent=round(100 * used / elapsed, 4))


def thread_count(pid):
    snap = KERNEL.CreateToolhelp32Snapshot(2, 0)  # TH32CS_SNAPPROCESS
    if snap == w.HANDLE(-1).value:
        raise c.WinError(c.get_last_error())
    try:
        item = ProcessEntry(size=c.sizeof(ProcessEntry))
        more = KERNEL.Process32FirstW(snap, item)
        while more:
            if item.pid == pid:
                return item.threads
            more = KERNEL.Process32NextW(snap, item)
        raise RuntimeError("Resident probe exited during sampling")
    finally:
        KERNEL.CloseHandle(snap)


def counters(handle, pid):
    mem = Counters(cb=c.sizeof(Counters))
    handles = w.DWORD()
    if not KERNEL.GetProcessHandleCount(handle, handles):
        raise c.WinError(c.get_last_error())
    if not KERNEL.K32GetProcessMemoryInfo(handle, mem, mem.cb) or not mem.private_ws:
        raise RuntimeError("PROCESS_MEMORY_COUNTERS_EX2 requires a recent Windows build")
    return dict(private_ws=mem.private_ws, working_set=mem.ws, commit=mem.commit,
                handles=handles.value, threads=thread_count(pid), ticks=cpu_ticks(handle))


def measure(args, version, scenario):
    with tempfile.TemporaryDirectory(prefix="mochi-resident-", dir=OUTPUT) as tmp:
        base = Path(tmp).resolve()
        fixture = fixtures(base, scenario)
        env = environment(base)
        cmd = [executable(version)]
        if args.offline_transport:
            cmd += ["--offline-transport"]
        launched = time.perf_counter()
        proc = subprocess.Popen(cmd, env=env, cwd=base, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                creationflags=subprocess.CREATE_NO_WINDOW)
        try:
            lines = []

            def first_line():
                line = proc.stdout.readline()
                lines.append((line, time.perf_counter()))

            reader = threading.Thread(target=first_line, daemon=True)
            reader.start()
            reader.join(40)
            if not lines or not lines[0][0]:
                raise RuntimeError("No first-panel signal from probe")
            line, ready = lines[0]
            startup = json.loads(line)
            startup["launch_ready_ms"] = round(1000 * (ready - launched), 3)
            handle = c.c_void_p(int(proc._handle))
            startup["startup_cpu_ms"] = round(cpu_ticks(handle) / 10000, 3)
            start = ready + args.warmup
            deadline = start + args.seconds
            next_sample, next_poll = start, ready + 1
            polls = 0
            samples = []
            while True:
                now = time.perf_counter()
                if proc.poll() is not None:
                    raise RuntimeError("Unexpected monitor exit")
                if now >= next_sample:
                    if not samples:
                        first_sample = now
                    samples.append(dict(seconds=round(now-start, 4), **counters(handle, proc.pid)))
                    if now >= deadline:
                        break
                    next_sample = min(deadline, next_sample + 1)
                if now >= next_poll:
                    proc.stdin.write(b"poll\n")
                    proc.stdin.flush()
                    polls += 1
                    next_poll += 1
                time.sleep(max(0, min(next_sample, next_poll) - time.perf_counter()))
            elapsed = now - first_sample
            ticks = samples[-1]["ticks"] - samples[0]["ticks"]
            cpu = cpu_stats(ticks, elapsed)
            stopping = time.perf_counter()
            last, _ = proc.communicate(input=b"stop\n", timeout=15)
            if proc.returncode:
                raise RuntimeError(f"Probe failed ({proc.returncode})")
            stop = json.loads(last)
            stop["stop_to_exit_ms"] = round(1000 * (time.perf_counter() - stopping), 3)
            if stop["panel_polls"] != polls:
                raise RuntimeError("Panel poll count mismatch")
            stats = {}
            for field in ("private_ws", "working_set", "commit", "handles", "threads"):
                values = [s[field] for s in samples]
                stats[field] = dict(first=values[0], median=statistics.median(values),
                                    peak=max(values), last=values[-1])
            return dict(version=version, scenario=scenario, **fixture, **startup, **cpu,
                        **stats, **stop, samples=samples)
        finally:
            if proc.poll() is None:
                proc.kill()  # Only our own newly-created headless child on errors/timeouts.
                proc.wait()
            proc.stdin.close()
            proc.stdout.close()


def run(args):
    if not (0 <= args.warmup < 3600 and 1 <= args.seconds <= 86400 and args.repeat >= 1):
        raise ValueError("Need a nonnegative warmup, positive sample duration and repeat count")
    path = output(args.out)
    if path.suffix.lower() != ".json":
        raise ValueError("Report filename must end in .json")
    for version in args.versions:
        if not executable(version).is_file():
            raise RuntimeError(f"Missing probe. Run build {version} before sampling.")
    results = []
    report = dict(scope="MonitorService, no GUI/Explorer, no monitoring grants, no automatic updates",
                  logical_cpus=CPUS, transport="stub" if args.offline_transport else "default",
                  warmup_s=args.warmup, seconds=args.seconds, memory_unit="bytes", runs=results)
    scenarios = ["normal", "dense"] if args.scenario == "both" else [args.scenario]
    for iteration in range(args.repeat):
        for scenario in scenarios:
            order = args.versions if iteration % 2 == 0 else reversed(args.versions)
            for version in order:
                print(f"{iteration+1}/{args.repeat} {version} {scenario}", file=sys.stderr, flush=True)
                result = measure(args, version, scenario)
                results.append(dict(iteration=iteration+1, **result))
                print(json.dumps({k: v for k, v in result.items() if k != "samples"}),
                      file=sys.stderr, flush=True)
                path.write_text(json.dumps(report, indent=2), encoding="utf8")
    print(path)


if __name__ == "__main__":
    main()
