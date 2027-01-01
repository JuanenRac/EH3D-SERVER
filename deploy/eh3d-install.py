#!/usr/bin/env python3
# =============================================================================
# EH3D-SERVER - deploy/eh3d-install.py
# Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
# GPL-3.0-or-later - see LICENSE
# =============================================================================
"""Installs the EH3D server on a Debian computer (Raspberry Pi OS, Debian) with one command, and takes it off again.

    sudo python3 deploy/eh3d-install.py install [--binary PATH] [--no-security-updates] [--firewall]
    sudo python3 deploy/eh3d-install.py uninstall

`install` makes the account, the folders, the program, the settings, the units and the nightly copy, turns on the security updates of the system (without any
restart of its own) and waits until the server answers. The firewall of the computer is left as it is; it is turned on only with `--firewall` or when the
question that is asked at a terminal is answered with yes. It can be run again: what is already so is left, the settings that are there are never rewritten, and a
server that is running is not restarted (a restart stops the machines), only said. `uninstall` removes the program and the units and keeps the data, the settings
and the copies. The release has to be verified first (docs/DEPLOY.md). Only the standard library is used.
"""
import argparse
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
PACKAGE = HERE.parent
UNITS = (
    "eh3d-server.service",
    "eh3d-backup.service",
    "eh3d-backup.timer",
    "eh3d-update.service",
    "eh3d-update.path",
    "eh3d-update-recover.service",
)
SCRIPTS = ("eh3d-backup.py", "eh3d-update.py")
ENABLED = ("eh3d-server.service", "eh3d-backup.timer", "eh3d-update.path")
SECURITY_FILE = "etc/apt/apt.conf.d/52eh3d-security-updates"
SECURITY_TEXT = """// Written by the installer of the EH3D server: the security updates of the system are installed by themselves. The computer never restarts by itself.
APT::Periodic::Update-Package-Lists "1";
APT::Periodic::Unattended-Upgrade "1";
Unattended-Upgrade::Automatic-Reboot "false";
"""
HEALTH = "http://127.0.0.1:18200/api/v1/health"
# what stays open: SSH (so that the computer can still be reached), the HTTPS of the proxy, the port of the server and the announcement on the local network
OPEN_PORTS = ("22/tcp", "443/tcp", "18200/tcp", "5353/udp")


def run(command):
    """Runs one command of the system; True when it ended well."""
    try:
        # long enough for apt on a slow network, and never for ever
        return subprocess.run(command, timeout=900).returncode == 0
    except (OSError, subprocess.TimeoutExpired):
        return False


class Installer:
    def __init__(self, root=Path("/"), package=PACKAGE, runner=run, say=print):
        self.root, self.package, self.runner, self.say = Path(root), Path(package), runner, say
        self.changed = []

    def at(self, path):
        return self.root / path.lstrip("/")

    def must(self, command):
        if not self.runner(command):
            raise OSError(f"failed: {' '.join(command)}")

    def folder(self, path, owner=None, mode=0o755):
        where = self.at(path)
        if not where.is_dir():
            where.mkdir(parents=True)
            os.chmod(where, mode)
            if owner:
                self.must(["chown", owner, str(where)])
            self.changed.append(path)

    def put(self, source, path, mode=0o644, owner=None, keep=False, data=None):
        """Writes `path` with the bytes of `source` (or `data`). With `keep` a file that is there is left as it is."""
        where = self.at(path)
        if keep and where.exists():
            return
        if data is None:
            data = Path(source).read_bytes()
        if where.is_file() and where.read_bytes() == data:
            return
        # beside it and then renamed: a program that is running can be replaced, and a cut leaves the old file whole
        new = where.with_name(where.name + ".new")
        new.write_bytes(data)
        os.chmod(new, mode)
        if owner:
            self.must(["chown", owner, str(new)])
        os.replace(new, where)
        self.changed.append(path)

    def settings_text(self):
        """server.cfg for a new installation: the example with the folders of the service."""
        text = (self.package / "server.cfg.example").read_text(encoding="utf-8")
        for key, value in (("data_dir", "/var/lib/eh3d-server"), ("updates_dir", "/var/lib/eh3d-updates")):
            text, found = re.subn(rf"(?m)^{key}[ \t]*=.*$", f"{key} = {value}", text, count=1)
            if not found:
                text += f"\n{key} = {value}\n"
        return text

    def firewall(self):
        """Turns on ufw with only `OPEN_PORTS` open; every port is allowed before it is turned on."""
        self.must(["apt-get", "install", "-y", "ufw"])
        for port in OPEN_PORTS:
            self.must(["ufw", "allow", port])
        self.must(["ufw", "--force", "enable"])
        self.say(f"The firewall is on; open: {', '.join(OPEN_PORTS)}. If SSH listens on another port, allow it now: sudo ufw allow PORT/tcp")

    def install(self, binary, security_updates=True, firewall=False):
        binary = Path(binary)
        if not binary.is_file():
            raise OSError(f"{binary}: the program of the server is not there (--binary)")
        if not self.runner(["id", "-u", "eh3d"]):
            self.must(["useradd", "--system", "--home", "/var/lib/eh3d-server", "eh3d"])
            self.changed.append("user eh3d")
        self.folder("/var/lib/eh3d-server", "eh3d", 0o700)
        self.folder("/var/lib/eh3d-updates", "eh3d")
        self.folder("/var/backups/eh3d-server", "eh3d", 0o700)
        self.folder("/etc/eh3d-server", "eh3d")
        self.folder("/opt/eh3d-server")
        self.folder("/usr/local/lib/eh3d")
        self.folder("/etc/systemd/system")
        self.put(binary, "/opt/eh3d-server/eh3d-server", 0o755)
        self.put(None, "/etc/eh3d-server/server.cfg", 0o600, "eh3d", keep=True, data=self.settings_text().encode("utf-8"))
        self.put(self.package / "deploy" / "backup.cfg.example", "/etc/eh3d-server/backup.cfg", keep=True)
        for name in SCRIPTS:
            self.put(self.package / "deploy" / name, f"/usr/local/lib/eh3d/{name}", 0o755)
        for name in UNITS:
            self.put(self.package / "deploy" / name, f"/etc/systemd/system/{name}")
        self.must(["systemctl", "daemon-reload"])
        running = self.runner(["systemctl", "is-active", "--quiet", "eh3d-server.service"])
        for name in ENABLED:
            self.must(["systemctl", "enable", "--now", name])
        if security_updates:
            self.security_updates()
        if firewall:
            self.firewall()
        if running and any(p.startswith(("/opt/", "/etc/systemd/")) for p in self.changed):
            self.say("The server was running and was not restarted (a restart stops the machines): when none works, run: sudo systemctl restart eh3d-server")

    def security_updates(self):
        if not self.at("/etc/apt/apt.conf.d").is_dir():
            self.say("No apt on this computer: the security updates of the system are not set up.")
            return
        if not self.runner(["apt-get", "install", "-y", "unattended-upgrades"]):
            self.say("WARNING: unattended-upgrades could not be installed: install it when there is a network, the setting is written.")
        self.put(None, "/" + SECURITY_FILE, data=SECURITY_TEXT.encode("utf-8"))

    def uninstall(self):
        for name in ENABLED:
            self.runner(["systemctl", "disable", "--now", name])
        gone = [f"/etc/systemd/system/{name}" for name in UNITS]
        gone += [f"/usr/local/lib/eh3d/{name}" for name in SCRIPTS]
        gone.append("/" + SECURITY_FILE)
        for path in gone:
            where = self.at(path)
            if where.is_file():
                where.unlink()
                self.changed.append(path)
        program = self.at("/opt/eh3d-server")
        if program.is_dir():
            shutil.rmtree(program)
            self.changed.append("/opt/eh3d-server")
        self.runner(["systemctl", "daemon-reload"])
        self.say("Kept: the data (/var/lib/eh3d-server), the settings (/etc/eh3d-server), the copies (/var/backups/eh3d-server) and the account eh3d.")


def answers(url=HEALTH, tries=30, wait=1.0):
    for _ in range(tries):
        try:
            with urllib.request.urlopen(url, timeout=5) as answer:
                if answer.status == 200:
                    return True
        except OSError:
            pass
        time.sleep(wait)
    return False


def wants_firewall(asked, ask=input, terminal=None):
    """`--firewall`, or a yes to the question at a terminal; anything else leaves the firewall as it is."""
    if asked:
        return True
    if not (sys.stdin.isatty() if terminal is None else terminal):
        return False
    try:
        return ask(f"Turn on the firewall, with only {', '.join(OPEN_PORTS)} open? [y/N] ").strip().lower() in ("y", "yes")
    except EOFError:
        return False


def main(argv=None):
    parser = argparse.ArgumentParser(description="Installs or removes the EH3D server")
    parser.add_argument("what", choices=("install", "uninstall"))
    parser.add_argument("--binary", help="the program of the server (default: the one of the package)")
    parser.add_argument("--firewall", action="store_true", help="turn on the firewall (ufw) with only SSH, HTTPS, the server and mDNS open")
    parser.add_argument("--no-security-updates", action="store_true", help="leave the updates of the system as they are")
    args = parser.parse_args(argv)
    if hasattr(os, "geteuid") and os.geteuid() != 0:
        print("eh3d-install: run it with sudo", file=sys.stderr)
        return 1
    installer = Installer()
    try:
        if args.what == "uninstall":
            installer.uninstall()
        else:
            installer.install(args.binary or PACKAGE / "eh3d-server", not args.no_security_updates, wants_firewall(args.firewall))
            if not answers():
                print("eh3d-install: the server does not answer: look at journalctl -u eh3d-server", file=sys.stderr)
                return 1
    except OSError as e:
        print(f"eh3d-install: {e}", file=sys.stderr)
        return 1
    print(f"eh3d-install: done, {len(installer.changed)} change(s)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
