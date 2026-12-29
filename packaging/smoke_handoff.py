"""Run the setup handshake against a redirected per-user installation.

Use a trusted, older AgentMochi executable and a current build's .res. The
new tray is a recording stub. No live tray, user registration or signing.
"""
import argparse
import ctypes as ct
from ctypes import wintypes as win
import os
from pathlib import Path
import subprocess as sp
import tempfile
import time

from build_release import VERSION, compile_installer, run
from smoke_install import digest, invoke, registration, require
from smoke_registration import read, redirect_script, temporary_registration


def fixture(root, args):
    # Use real Windows product/version resources for setup's CheckImage.
    source = root / "fixture.rs"
    source.write_text(r'''
#![windows_subsystem="windows"]
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args == ["--version"] {
        println!("AgentMochi {}", env!("FIXTURE_VERSION"));
    } else if args == ["tray"] {
        use std::io::Write;
        let file = std::env::current_exe().unwrap().with_file_name("started.txt");
        writeln!(std::fs::OpenOptions::new().create(true).append(true).open(file).unwrap(),
                 "tray").unwrap();
    } else {
        std::process::exit(2);
    }
}
''', "utf8")
    binary = root / "fixture.exe"
    sp.run(["rustc", source, "-C", f"link-arg={args.resource}", "-o", binary],
           check=True, env=dict(os.environ, FIXTURE_VERSION=VERSION), creationflags=sp.CREATE_NO_WINDOW)
    return binary


def exercise(root, args, key):
    binary = fixture(root, args)
    script = redirect_script(key, root)
    baseline, setup, fault = [root / (v + ".exe") for v in ("first", "second", "fault")]
    old = run(args.baseline, "--version").decode("ascii").strip().split()[-1]
    for image, version, dest in [(args.baseline, old, baseline), (binary, VERSION, setup),
                                 (binary, VERSION, fault)]:
        compile_installer(args.compiler, args.icon, image, dest, version,
                          fault=dest == fault, script=script)
    before = registration()
    env = {key: os.environ[key] for key in ("SYSTEMROOT", "WINDIR", "SYSTEMDRIVE")}
    env.update(dict.fromkeys(("APPDATA", "LOCALAPPDATA", "TEMP", "TMP", "HOME",
                             "USERPROFILE", "CODEX_HOME"), str(root)))
    env["PATH"] = str(Path(env["SYSTEMROOT"]) / "System32")
    target = root / "隔离 安装"
    app = target / "agentmochi.exe"
    started = target / "started.txt"
    invoke(baseline, f"/S /D={target}", env)
    original = digest(app)
    invoke(setup, f"/S /MOCHIUPDATE={os.getpid()}", env, 31)
    require(digest(app) == original and not started.exists(), "unrelated caller was accepted")
    handoff(setup, app, env, 31, accept=False)
    require(digest(app) == original and not started.exists(), "ordinary exit authorized an update")
    handoff(fault, app, env, 32)
    require(digest(app) == original and not started.exists(), "failed swap restarted or replaced app")
    require(read(key + r"\ARP", "DisplayVersion") == old, "failed swap changed registration")
    handoff(setup, app, env, 0)
    for _ in range(100):
        if started.is_file() and started.stat().st_size:
            break
        time.sleep(0.05)
    require(started.read_text("ascii").splitlines() == ["tray"], "expected one tray restart")
    require(digest(app) == digest(binary), "wrong installed image")
    require(read(key + r"\ARP", "DisplayVersion") == VERSION, "wrong registered version")
    require(digest(target / "agentmochi.previous.exe") == original, "backup lost")
    invoke(target / "AgentMochi-uninstall.exe", f"/S /ROLLBACK _?={target}", env)
    require(digest(app) == original and registration() == before, "rollback failed")
    print("PASS rejected foreign caller, missing event and unacknowledged exit, waited for editor, "
          "recovered from failed swap, upgraded, launched one tray, rolled back, preserved registration")


def handoff(setup, app, env, expected, *, accept=True):
    root = app.parent.parent
    original = digest(app)
    kernel = ct.WinDLL("kernel32", use_last_error=True)
    kernel.CreateEventW.argtypes = [win.LPVOID, win.BOOL, win.BOOL, win.LPCWSTR]
    kernel.CreateEventW.restype = win.HANDLE
    kernel.WaitForSingleObject.argtypes = [win.HANDLE, win.DWORD]
    kernel.SetEvent.argtypes = [win.HANDLE]
    kernel.CloseHandle.argtypes = [win.HANDLE]
    # The older settings child waits on its inherited input pipe. EOF releases
    # it without displaying a form, changing preferences or touching the tray.
    with sp.Popen([app, "--settings-window"], env=env, cwd=root, stdin=sp.PIPE,
                  stdout=sp.PIPE, stderr=sp.PIPE, creationflags=sp.CREATE_NO_WINDOW) as editor:
        cmd = f"/S /MOCHIUPDATE={editor.pid}"
        invoke(setup, cmd, env, 31)
        require(editor.poll() is None, "setup stopped the editor before readiness")
        name = rf"Local\AgentMochi.Update.{editor.pid}"
        event = kernel.CreateEventW(None, False, False, name)
        require(event and ct.get_last_error() != 183, "could not create fresh event")
        accepted = kernel.CreateEventW(None, False, False, name + ".Accepted")
        require(accepted and ct.get_last_error() != 183, "could not create acceptance event")
        try:
            with sp.Popen(f'"{setup}" {cmd}', cwd=root, env=env,
                          creationflags=sp.CREATE_NO_WINDOW) as updater:
                ready = kernel.WaitForSingleObject(event, 12000)
                waiting = updater.poll() is None and digest(app) == original
                if accept:
                    require(kernel.SetEvent(accepted), "could not acknowledge setup")
                editor.stdin.close()
                editor.wait(timeout=8)
                result = updater.wait(timeout=45)
                require(ready == 0 and waiting, f"handoff not ready, setup returned {result}")
                require(result == expected, f"unexpected setup result after editor exit ({result})")
        finally:
            kernel.CloseHandle(accepted)
            kernel.CloseHandle(event)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ["baseline", "compiler", "resource", "icon", "work"]:
        parser.add_argument("--" + flag, type=lambda raw: Path(raw).resolve(strict=True), required=True)
    options = parser.parse_args()
    with tempfile.TemporaryDirectory(dir=options.work, prefix="handoff-") as tmp:
        with temporary_registration() as base:
            exercise(Path(tmp), options, base)
