"""Start the release tray with temporary, fictional readings. Windows only."""
import ctypes
from ctypes import wintypes
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
EXE = ROOT / "target/release/agentmochi.exe"
USER = ctypes.windll.user32


def fixtures(base, env):
    root = base / "AgentMochi"
    root.mkdir()
    accounts = [
        dict(id=1, provider="deepseek", enabled=True, alias="主账号"),
        dict(id=2, provider="kimi", enabled=True, alias="个人"),
        dict(id=3, provider="claude_code", enabled=True, alias="工作"),
    ]
    config = dict(schema_version=1, accounts=accounts, refresh_seconds=300)
    (root / "config.json").write_text(json.dumps(config), encoding="utf-8")
    now = int(time.time())

    def balance(value):
        return [dict(kind="balance", currency="CNY", available=str(value))]

    for account, amount in zip(accounts, [12.51, 4.123]):
        provider, key = account["provider"], account["id"]
        folder = root / "snapshots" / provider
        folder.mkdir(parents=True)
        snapshot = dict(schema_version=1, provider=provider, account_id=key,
                        status="ok", last_success_unix=now, last_attempt_unix=now,
                        metrics=balance(amount))
        (folder / f"{key}.json").write_text(json.dumps(snapshot), encoding="utf-8")

    sample = dict(rate_limits=dict(
        five_hour=dict(used_percentage=25, resets_at=now + 3900),
        seven_day=dict(used_percentage=58, resets_at=now + 72000)))
    subprocess.run([EXE, "claude-bridge", "3"], env=env, check=True,
                   input=json.dumps(sample).encode(), stdout=subprocess.DEVNULL)
    subprocess.run([EXE, "summary", "pins", "claude_code"], env=env, check=True,
                   stdout=subprocess.DEVNULL)
    # Match the storage schema without copying a real database.
    source = (ROOT / "crates/agentmochi-core/src/history.rs").read_text(encoding="utf-8")
    ddl = source.split('const INIT_SCHEMA_SQL: &str = "', 1)[1].split('"', 1)[0]
    db = sqlite3.connect(root / "history.sqlite3")
    try:
        if not db.execute("PRAGMA user_version").fetchone()[0]:
            db.executescript(ddl)
            db.execute("PRAGMA user_version=1")
            db.execute("PRAGMA application_id=0x414D4F43")
        insert = ("INSERT OR IGNORE INTO samples "
                  "(provider,account_id,sampled_unix,metrics_json) VALUES(?,?,?,?)")
        for i, left in enumerate([91, 89, 88, 85, 84, 84, 82, 82, 79, 76, 75]):
            quota = dict(kind="quota", limit_id="five_hour", duration_minutes=300,
                         used_percent=str(100-left), remaining_percent=str(left),
                         reset_at_unix=now+3900)
            db.execute(insert, ("claude_code", "3", now-12000+i*1200, json.dumps([quota])))
        for i, value in enumerate([8.35, 8.12, 7.54, 6.95, 6.92, 6.48, 6.2, 5.91, 15.91, 14.22, 12.51]):
            db.execute(insert, ("deepseek", "1", now-12000+i*1200, json.dumps(balance(value))))
        db.commit()
    finally:
        db.close()


def own_window(proc, name):
    pid = wintypes.DWORD()
    hwnd = USER.FindWindowW(name, None)
    if hwnd:
        USER.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
    return hwnd if pid.value == proc.pid else None


def wait_for(proc, name):
    for _ in range(100):
        if proc.poll() is not None:
            raise RuntimeError("演示进程已退出，请检查是否已有托盘实例。")
        hwnd = own_window(proc, name)
        if hwnd:
            return hwnd
        time.sleep(0.1)
    raise TimeoutError(name)


def preview(base):
    env = dict(os.environ, APPDATA=str(base))
    fixtures(base, env)
    if USER.FindWindowW("AgentMochiTrayWindow", None):
        raise RuntimeError("请先退出运行中的托盘，避免演示操作干扰已有实例。")
    proc = subprocess.Popen([EXE], env=env, creationflags=subprocess.CREATE_NO_WINDOW)
    try:
        host = wait_for(proc, "AgentMochiTrayWindow")
        dashboard = wait_for(proc, "AgentMochiDashboard")
        if "--smoke" in sys.argv:
            time.sleep(1)
            if not USER.IsWindowVisible(dashboard):
                raise RuntimeError("仪表盘不可见")
            USER.PostMessageW(dashboard, 0x100, 27, 0)  # Esc
            time.sleep(0.5)
            if own_window(proc, "AgentMochiDashboard"):
                raise RuntimeError("Esc 未关闭仪表盘")
            # A second interactive start recalls the dashboard on the original process.
            for _ in range(2):
                subprocess.run([EXE], env=env, creationflags=subprocess.CREATE_NO_WINDOW,
                               check=True, timeout=8)
                dashboard = wait_for(proc, "AgentMochiDashboard")
                time.sleep(0.5)
                if not USER.IsWindowVisible(dashboard):
                    raise RuntimeError("再次启动未能唤回仪表盘")
            USER.PostMessageW(dashboard, 0x10, 0, 0)
            time.sleep(0.5)
            USER.PostMessageW(host, 0x8001, 1, 0x202)  # tray left button up
            dashboard = wait_for(proc, "AgentMochiDashboard")
            time.sleep(1.4)
            # Tab to the timeline, then settings. No mouse position or screen DPI assumptions.
            for key in (9, 9, 13):
                USER.PostMessageW(dashboard, 0x100, key, 0)
                time.sleep(0.15)
            settings = wait_for(proc, "AgentMochiSettings")
            for page, control in enumerate((10, 31, 6, 26)):
                USER.SendMessageW(USER.GetDlgItem(settings, 50 + page), 0xF5, 0, 0)
                if not USER.IsWindowVisible(USER.GetDlgItem(settings, control)):
                    raise RuntimeError(f"设置页面 {page + 1} 的控件不可见")
            USER.PostMessageW(settings, 0x10, 0, 0)
        else:
            input("当前为虚构账号预览。按回车关闭演示并清理临时数据。")
    finally:
        if proc.poll() is None:
            host = own_window(proc, "AgentMochiTrayWindow")
            if host:
                USER.PostMessageW(host, 0x10, 0, 0)
            try:
                proc.wait(timeout=8)
            except subprocess.TimeoutExpired:
                proc.terminate()
                proc.wait()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        preview(Path(tmp))
