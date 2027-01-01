#!/usr/bin/env python3
# =============================================================================
# EH3D-SERVER - deploy/eh3d-backup.py
# Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
# GPL-3.0-or-later - see LICENSE
# =============================================================================
# EH3D-SERVER - deploy/eh3d-backup.py
# Copyright (C) 2026 JuanenRac (Electro Hobby 3D). GPL-3.0-or-later.
"""Copies the data folder of the EH3D server (users, tokens, machines, jobs) into one archive, and keeps only the newest ones.

    eh3d-backup.py [--config /etc/eh3d-server/backup.cfg] [--dry-run]
    eh3d-backup.py [--config ...] --restore COPY --server-stopped

Started every night by `eh3d-backup.timer`. The settings are the lines `key = value` of the config file (`source`, `dest`, `keep`, `passphrase_file`; see `deploy/backup.cfg.example`).
With `passphrase_file` the copy is encrypted with `gpg` (AES-256, the passphrase is the first line of that file) and its name ends in `.tar.gz.gpg`; no copy in clear is left.
The archive is written under a temporary name, read back to check it is whole and only then given its name (`eh3d-data-YYYYmmdd-HHMMSS.tar.gz`), so the folder of the copies
never holds a half-written one; it is readable by its owner only, because the data holds the hashes of the passwords and the tokens of the nodes. Files that the server is
writing at this moment (`*.tmp`) are left out. Only the standard library is used, and the program `gpg` for an encrypted copy.
"""
import argparse
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
from pathlib import Path

DEFAULTS = {"source": "/var/lib/eh3d-server", "dest": "/var/backups/eh3d-server", "keep": "14", "passphrase_file": ""}
NAME = re.compile(r"^eh3d-data-\d{8}-\d{6}(-\d+)?\.tar\.gz(\.gpg)?$")
GPG = "gpg"


def read_config(path):
    """The settings: the defaults, over them the lines of the file. A mistake is an error, never a silent default."""
    cfg = dict(DEFAULTS)
    if path is None:
        return finish(cfg)
    for number, raw in enumerate(Path(path).read_text(encoding="utf-8").splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith(("#", ";")):
            continue
        if "=" not in line:
            raise ValueError(f"line {number}: expected key = value")
        key, value = (part.strip() for part in line.split("=", 1))
        key = key.lower()
        if key not in DEFAULTS:
            raise ValueError(f"line {number}: unknown key '{key}'")
        if not value and key != "passphrase_file":
            raise ValueError(f"line {number}: {key} must not be empty")
        cfg[key] = value
    return finish(cfg)


def finish(cfg):
    try:
        keep = int(cfg["keep"])
    except ValueError:
        raise ValueError(f"keep must be a whole number, not '{cfg['keep']}'") from None
    if not 1 <= keep <= 3650:
        raise ValueError("keep must be from 1 to 3650")
    passphrase = Path(cfg["passphrase_file"]) if cfg["passphrase_file"] else None
    return {"source": Path(cfg["source"]), "dest": Path(cfg["dest"]), "keep": keep, "passphrase_file": passphrase}


def gpg(passphrase_file, source, target, decrypt=False):
    """Encrypts (or, with `decrypt`, opens) `source` into `target`, which must not exist. The passphrase is only read by gpg, from its file."""
    if not passphrase_file.is_file() or not passphrase_file.read_bytes().strip():
        raise ValueError(f"{passphrase_file}: the file of the passphrase is not there or is empty")
    with tempfile.TemporaryDirectory() as home:
        command = [GPG, "--homedir", home, "--batch", "--quiet", "--no-tty", "--pinentry-mode", "loopback", "--no-symkey-cache", "--passphrase-file", str(passphrase_file), "--output", str(target)]
        command += ["--decrypt", str(source)] if decrypt else ["--symmetric", "--cipher-algo", "AES256", str(source)]
        try:
            done = subprocess.run(command, capture_output=True, text=True, errors="replace", timeout=3600)
        finally:
            # the agent gpg may have started for this folder ends with it
            if shutil.which("gpgconf"):
                subprocess.run(["gpgconf", "--homedir", home, "--kill", "gpg-agent"], capture_output=True, timeout=60)
    if done.returncode != 0:
        if target.exists():
            target.unlink()
        raise OSError(f"gpg failed: {done.stderr.strip()[-200:]}")


def make_backup(source, dest, now=None, passphrase_file=None):
    """Writes the archive of `source` into `dest`, encrypted when there is a file with a passphrase, and returns its path."""
    if not source.is_dir():
        raise FileNotFoundError(f"{source}: the data folder is not there")
    if not dest.is_dir():
        raise FileNotFoundError(f"{dest}: the folder of the copies is not there (make it and give it to the user of the backup)")
    stamp = time.strftime("%Y%m%d-%H%M%S", time.localtime(now))
    end = ".tar.gz" if passphrase_file is None else ".tar.gz.gpg"
    final = dest / f"eh3d-data-{stamp}{end}"
    n = 1
    while final.exists():  # two runs in the same second
        final = dest / f"eh3d-data-{stamp}-{n}{end}"
        n += 1
    temp = dest / (final.name + ".part")
    sealed = dest / (final.name + ".sealed.part")

    def add(tar, path, name):
        # the server goes on while the copy is made: a file it removes meanwhile is left out and said, and does not cost the whole copy
        if name.endswith(".tmp"):
            return
        try:
            tar.add(path, arcname=name, recursive=False)
            children = sorted(os.listdir(path)) if path.is_dir() and not path.is_symlink() else []
        except FileNotFoundError:
            print(f"eh3d-backup: {name} was removed while the copy was made", file=sys.stderr)
            return
        for child in children:
            add(tar, path / child, f"{name}/{child}")

    try:
        fd = os.open(temp, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(fd, "wb") as handle:
            with tarfile.open(fileobj=handle, mode="w:gz") as tar:
                add(tar, source, "data")
            # the whole archive is on the disk before it gets its name
            handle.flush()
            os.fsync(handle.fileno())
        # read it back: every member must come out whole
        with tarfile.open(temp, "r:gz") as tar:
            for member in tar:
                if member.isfile():
                    stream = tar.extractfile(member)
                    while stream.read(1 << 20):
                        pass
        if passphrase_file is None:
            os.replace(temp, final)
        else:
            gpg(passphrase_file, temp, sealed)
            os.chmod(sealed, 0o600)
            os.replace(sealed, final)
    finally:
        # the copy in clear never stays, whether the encrypted one was made or not
        for left in (temp, sealed):
            if left.exists():
                left.unlink()
    return final


def prune(dest, keep):
    """Removes the oldest copies beyond `keep`. Only files with the name of a copy are touched. Returns the names removed."""
    copies = sorted(p for p in dest.iterdir() if NAME.match(p.name))
    removed = []
    for old in copies[: max(0, len(copies) - keep)]:
        old.unlink()
        removed.append(old.name)
    return removed


def restore(source, archive, now=None, passphrase_file=None):
    """Puts the data of a copy in place of the data folder. The whole copy is unpacked beside it first, so a bad copy changes nothing, and the data there was is
    moved aside, never removed. Returns where it was moved (None when there was no data folder). The server must be stopped."""
    if archive.name.endswith(".gpg"):
        if passphrase_file is None:
            raise ValueError(f"{archive.name} is encrypted: set passphrase_file in the settings")
        with tempfile.TemporaryDirectory() as folder:
            opened = Path(folder) / "copy.tar.gz"
            gpg(passphrase_file, archive, opened, decrypt=True)
            return restore(source, opened, now)
    new = source.with_name(source.name + ".restoring")
    if new.exists():
        raise FileExistsError(f"{new}: is left from an earlier restore; look at it and move it away")
    owner = (source if source.is_dir() else source.parent).stat()
    with tarfile.open(archive, "r:gz") as tar:
        new.mkdir(mode=0o700)
        try:
            files = 0
            for member in tar:
                parts = member.name.split("/")
                if parts[0] != "data" or any(x in ("", ".", "..") or "\\" in x or ":" in x for x in parts) or not (member.isfile() or member.isdir()):
                    raise ValueError(f"{member.name}: is not something a copy of the data holds")
                target = new.joinpath(*parts[1:])
                if member.isdir():
                    target.mkdir(mode=0o700, parents=True, exist_ok=True)
                else:
                    target.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
                    fd = os.open(target, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
                    with os.fdopen(fd, "wb") as out, tar.extractfile(member) as stream:
                        shutil.copyfileobj(stream, out)
                        out.flush()
                        os.fsync(out.fileno())
                    files += 1
            if not files:
                raise ValueError(f"{archive}: holds no data")
            if hasattr(os, "geteuid") and os.geteuid() == 0:
                for path in (new, *new.rglob("*")):
                    os.chown(path, owner.st_uid, owner.st_gid)
            aside = None
            if source.exists():
                stamp = time.strftime("%Y%m%d-%H%M%S", time.localtime(now))
                aside = source.with_name(f"{source.name}.before-restore-{stamp}")
                if aside.exists():
                    raise FileExistsError(f"{aside}: is there already")
                os.rename(source, aside)
            try:
                os.rename(new, source)
            except OSError:
                if aside:
                    os.rename(aside, source)
                raise
        except BaseException:
            shutil.rmtree(new, ignore_errors=True)
            raise
    return aside


def main(argv=None):
    parser = argparse.ArgumentParser(description="Backup of the data folder of the EH3D server")
    parser.add_argument("--config", help="the backup settings (default: the built-in ones)")
    parser.add_argument("--dry-run", action="store_true", help="say what would be done and do nothing")
    parser.add_argument("--restore", metavar="COPY", help="put the data of this copy in place of the data folder (the data there was is moved aside)")
    parser.add_argument("--server-stopped", action="store_true", help="needed with --restore: says the server is stopped")
    args = parser.parse_args(argv)
    try:
        cfg = read_config(args.config)
        if args.restore:
            if not args.server_stopped:
                raise ValueError("stop the server first (sudo systemctl stop eh3d-server) and add --server-stopped")
            aside = restore(cfg["source"], Path(args.restore), passphrase_file=cfg["passphrase_file"])
            print(f"eh3d-backup: restored into {cfg['source']}" + (f"; the data there was is in {aside}" if aside else ""))
            return 0
        if args.dry_run:
            print(f"would copy {cfg['source']} into {cfg['dest']} and keep the newest {cfg['keep']}")
            return 0
        made = make_backup(cfg["source"], cfg["dest"], passphrase_file=cfg["passphrase_file"])
        if cfg["passphrase_file"] is None:
            print("eh3d-backup: this copy is not encrypted: set passphrase_file in the settings", file=sys.stderr)
        removed = prune(cfg["dest"], cfg["keep"])
    except (OSError, ValueError, EOFError, tarfile.TarError) as e:
        print(f"eh3d-backup: {e}", file=sys.stderr)
        return 1
    print(f"eh3d-backup: {made.name} ({made.stat().st_size} bytes); removed {len(removed)} old")
    return 0


if __name__ == "__main__":
    sys.exit(main())
