"""Exercise trusted historical packages on Windows 11 without occupying a tray slot.

Pass a local build folder followed by one or more trusted earlier release
folders. SHA256SUMS checks integrity, not the origin of those files.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import zipfile

from build_release import VERSION
from check_windows_compat import check_binary
from smoke_install import digest, invoke, registration, require


def packages(folder):
    version = folder.name.removeprefix("v")
    require(re.fullmatch(r"\d+\.\d+\.\d+", version), "Unexpected release directory")
    base = f"AgentMochi-v{version}-windows-x64"
    files = (folder / (base + "-setup.exe"), folder / (base + ".zip"))
    hashes = (folder / "SHA256SUMS").read_text("ascii").splitlines()
    for file in files:
        require(not file.is_symlink() and file.is_file(), "Missing local artifact")
        require(hashes.count(f"{digest(file)}  {file.name}") == 1, "Incorrect artifact digest")
    return version, files


def portable(archive, dest):
    dest.mkdir()
    binary = dest / "agentmochi.exe"
    with zipfile.ZipFile(archive) as source:
        require(source.namelist().count("agentmochi.exe") == 1 and not source.testzip(),
                "Portable package failed validation")
        binary.write_bytes(source.read("agentmochi.exe"))
    return binary


def exercise(root, new, previous):
    current, (setup, archive) = new
    old_version, (old_setup, old_zip) = previous
    require(current == VERSION and tuple(map(int, current.split("."))) >
            tuple(map(int, old_version.split("."))), "Expected a strictly older release")
    profile = root / "临时资料 Profile"
    target = root / "应用 安装"
    profile.mkdir()
    target.mkdir()
    env = {k: os.environ[k] for k in ("SYSTEMROOT", "WINDIR", "SYSTEMDRIVE") if k in os.environ}
    env.update(dict.fromkeys(("APPDATA", "LOCALAPPDATA", "TEMP", "TMP", "HOME",
                             "USERPROFILE", "CODEX_HOME"), str(profile)))
    env["PATH"] = str(Path(env["SYSTEMROOT"]) / "System32")
    registered = registration()
    prior = portable(old_zip, root / "旧 便携目录")
    client = portable(archive, root / "新版 Portable")
    check_binary(client)
    installed = target / "agentmochi.exe"
    rollback = target / "agentmochi.previous.exe"
    un = target / "AgentMochi-uninstall.exe"
    cfg = profile / "AgentMochi/config.json"

    def cli(app, *args):
        result = subprocess.run([app, *args], stdin=subprocess.DEVNULL, capture_output=True,
                                creationflags=subprocess.CREATE_NO_WINDOW, timeout=30,
                                env=env, cwd=profile)
        require(result.returncode == 0, f"{args[0]} failed ({result.returncode})")
        return result.stdout

    def start(app, version):
        require(cli(app, "--version").decode().strip() == "AgentMochi " + version,
                "Wrong executable version")

    def accounts(app):
        cli(app, "config", "check")
        listing = cli(app, "account", "list")
        require(b"OfflineDS" in listing and b"OfflineCodex" in listing, "Missing local accounts")
        return json.loads(cli(app, "status", "--json")).keys()

    start(prior, old_version)
    start(client, current)
    cli(prior, "config", "init")
    cli(prior, "config", "interval", "73")
    cli(prior, "account", "add", "deepseek", "OfflineDS")
    cli(prior, "account", "add", "codex", "OfflineCodex")
    schema = accounts(prior)
    before = digest(cfg)
    require(schema == accounts(client) and digest(cfg) == before, "Portable changed old profile")
    invoke(old_setup, f"/S /LOCAL /D={target}", env)
    require(digest(installed) == digest(prior), "Unexpected previous installer payload")
    invoke(setup, f"/S /LOCAL /D={target}", env)
    require(digest(rollback) == digest(prior), "Backup does not match actual old program")
    require(digest(installed) == digest(client), "Installed client differs from ZIP")
    start(installed, current)
    require(accounts(installed) == schema and digest(cfg) == before, "Upgrade changed profile")
    cli(installed, "config", "interval", "90")
    after = digest(cfg)
    require(before != after, "Expected new interval")
    invoke(un, f"/S /ROLLBACK _?={target}", env)
    require(digest(installed) == digest(prior) and not rollback.exists(), "Rollback mismatch")
    start(installed, old_version)
    require(accounts(installed) == schema and digest(cfg) == after, "Rollback lost new settings")
    invoke(un, f"/S _?={target}", env)
    require(set(target.iterdir()) == {un}, "Unexpected installation residue")
    require(registration() == registered, "Changed user registration")
    require(digest(cfg) == after and not list(profile.rglob("authorizations.json")),
            "Uninstall changed profile or enabled monitoring")
    print(f"PASS {old_version} -> {current} -> {old_version} actual installer, ZIP, "
          "two offline accounts, settings and removal", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("current", type=Path)
    parser.add_argument("previous", type=Path, nargs="+")
    opts = parser.parse_args()
    new = packages(opts.current.resolve(strict=True))
    for folder in opts.previous:
        with tempfile.TemporaryDirectory(prefix="mochi-upgrade-") as temp:
            exercise(Path(temp), new, packages(folder.resolve(strict=True)))
