#!/usr/bin/env python3
# =============================================================================
# EH3D-SERVER - deploy/eh3d-update.py
# Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
# GPL-3.0-or-later - see LICENSE
# =============================================================================
# EH3D-SERVER - deploy/eh3d-update.py
# Copyright (C) 2026 JuanenRac (Electro Hobby 3D). GPL-3.0-or-later.
"""The helper that updates the installed EH3D services from the releases of GitHub.

The server does not talk to GitHub and does not replace itself: this program does, started by systemd as root when the server leaves a request in the shared folder
(`eh3d-update.path` watches `request.json`). They talk through three files in that folder:

    request.json     what the server asks for: {"action": "check"} or {"action": "apply", "components": ["server", "studio"]}
    inbox/<id>/      the files of a release that an administrator uploaded from Studio, for {"action": "apply_upload", "components": [...]}
    components.json  what the last check found: [{"id", "repo", "latest", "url", "published"}]
    status.json      what this helper is doing: {"state": "idle|checking|updating|done|error", "message", "log": [...], "percent", "steps": [{"id", "state", "percent"}]}
    history.json     the last jobs: [{"id", "started", "kind", "label", "state"}]
    previous.json    the version that each update left behind: {"<id>": {"available": true, "version": "0.0.7" | null}}

When the mark of the open jobs (`jobs.json`) is damaged or old, the helper installs but does not restart, and leaves `restart-pending.json`; a person's
confirmation comes back as {"action": "restart", "components": ["server"], "confirmed": "<its id>"}.

A request may also be {"action": "undo", "components": [...]}, which puts back the version an update left behind (the one installed becomes the one left behind),
or {"action": "clear_history"}, which empties history.json.

    eh3d-update.py --dir /var/lib/eh3d-updates [--config /etc/eh3d-update.json]     # does what request.json says, once

Every download is checked against the SHA-256 that the release publishes next to the file before anything is replaced. That proves the file arrived whole, not who made it
(the hash is published in the same place as the file). So the helper also demands a signature, by default: the machine needs a file of allowed signers (`--signers`, or
`/etc/eh3d-update.signers`) and the release must publish `<file>.sig`, an OpenSSH signature of the file made with `ssh-keygen -Y sign -n eh3d-release`, which must verify with
`ssh-keygen -Y verify` against one of those keys: then a stolen account of GitHub, which can replace the file and its hash, still cannot make this machine install what the
owner did not sign. Without the file of signers, or without a valid `.sig`, NOTHING is installed.

A signature of a file does not say which repository, version or architecture the file is for, and every repository is signed with the same key. So a release also publishes
its record, `eh3d-release.json` (the repository, the version and, for every file, its name, architecture, size and SHA-256), signed the same way (`eh3d-release.json.sig`).
When is it demanded:

    * the version is later than the last one of that repository published without a record (`LAST_WITHOUT_RECORD`): always. Taking the record away from such a release does
      not turn it into an old one, because what decides is its version;
    * any release that publishes the record or its signature, whatever its version: both must be there;
    * an earlier release that publishes neither: not demanded, the `.sig` of the file is enough.

A record that is demanded must be signed by an allowed signer and name this repository, this version and the downloaded file with its SHA-256 and an architecture that fits
this machine, or nothing is installed.

The installation checked by the hash only has to be allowed on purpose, in any of three places: the option `--allow-unsigned`, the setting `{"settings": {"require_signature": false}}`
in the file of `--config`, or the switch `update_allow_unsigned` of the security page of Studio, which the server passes in the request as `"allow_unsigned": true`. Even then a
signature that is published must verify, and so must a record that is published: only a release with no `.sig` (and no record) falls back to the hash, and the log says that
the files are not checked for who made them.

A release whose version is lower than the installed one is refused (a signed old release published again as the latest would otherwise be installed): `--allow-downgrade`, or
`{"settings": {"allow_downgrade": true}}` in the file of `--config`, allows going back on purpose.

A signature covers the bytes of a package, not the release it is published under, so the version a package declares inside must also be the one the release announces: the
`version` of its `version.json` (the pages), or else the name of the one folder it holds, which is the name of the file without its extension (the server). A package that
declares another version, or none, is not installed.

A release can also come with no network, as files that an administrator uploaded from Studio ("apply_upload"). The server only leaves them in `inbox/<id>/` of the shared
folder; nothing it did to them is believed. The helper copies them into a folder of its own, never through a link, and runs on the copy the same checks as on a download:
the record, the SHA-256, the architecture, the version, no going back, and the earlier version kept to be put back. For an uploaded release the signature of the record
and of the file are ALWAYS required: neither `--allow-unsigned`, `require_signature`, nor the switch of Studio applies, and a machine with no file of signers installs none.

The files are written beside the old ones and moved into place, and the old ones are kept as `.previous` so that a bad update can be put back by hand. Only the standard
library is used.
"""
import argparse
import hashlib
import json
import os
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.request
from pathlib import Path

OWNER = "JuanenRac"
#: The file of allowed signers (the format of `ssh-keygen -Y verify`): one line per public key, `eh3d-release <key type> <key>`. Used when it exists.
DEFAULT_SIGNERS = "/etc/eh3d-update.signers"
SIGNATURE_NAMESPACE = "eh3d-release"
SIGNATURE_IDENTITY = "eh3d-release"
#: The record of a release and its signature; the most bytes a record may have.
RECORD = "eh3d-release.json"
RECORD_SIG = RECORD + ".sig"
MAX_RECORD = 256 * 1024
#: The last version of each repository that was published without a record. Every later version has one, and nothing of it is installed without it.
LAST_WITHOUT_RECORD = {"EH3D-SERVER": "0.2.5", "EH3D-STUDIO": "0.2.0"}
SIGNERS = DEFAULT_SIGNERS if os.path.exists(DEFAULT_SIGNERS) else None
#: Whether a release with no signature may be installed when its hash is right. Off: a signature is required. Turned on by `--allow-unsigned` or by
#: `{"settings": {"require_signature": false}}` in the file of `--config`; a request can allow it for one installation (`"allow_unsigned": true`).
ALLOW_UNSIGNED = False
#: Whether a release OLDER than the installed version may be installed. Off: a signed old release that someone publishes again as the latest is refused. Turned on by
#: `--allow-downgrade` or by `{"settings": {"allow_downgrade": true}}` in the file of `--config`.
ALLOW_DOWNGRADE = False
#: Whether the data is copied before an update (`copy_data`). On; `{"settings": {"backup_before_update": false}}` in the file of `--config` turns it off.
BACKUP_BEFORE_UPDATE = True
#: The file the helper leaves in what it installs, so that the version left behind by the next update can be told.
VERSION_MARK = ".eh3d-version"
#: This script: the release of the server carries a newer copy of it (`deploy/eh3d-update.py`), which takes its place when the server is installed.
HELPER_PATH = Path(__file__).resolve()
DEFAULT_CONFIG = {
    "server": {
        "repo": "EH3D-SERVER",
        # the file of the release that holds the program: {version} is the number of the version, {arch} the architecture of this machine
        "asset": "eh3d-server-{version}-linux-{arch}.tar.gz",
        "install_dir": "/opt/eh3d-server",
        "program": "eh3d-server",
        "restart": ["systemctl", "restart", "eh3d-server"],
        # asked a few times after the restart: a version that does not stay up is taken out and the one before is put back
        "alive": ["systemctl", "is-active", "--quiet", "eh3d-server"],
        # the file of the release that replaces this script, so that what the pages show (steps, notes, undo) does not wait for somebody to copy it by hand
        "helper": "deploy/eh3d-update.py",
        # the copy of the data made before an update, with the script and the settings of the nightly copy: [script, settings file], run as the account of the server
        "backup": ["/usr/local/lib/eh3d/eh3d-backup.py", "/etc/eh3d-server/backup.cfg"],
    },
    "studio": {
        "repo": "EH3D-STUDIO",
        "asset": "eh3d-studio-{version}.tar.gz",
        "install_dir": "/opt/eh3d-studio",
        "program": None,
        "restart": None,
    },
}

#: The Android app. It is not a service: it is only ever uploaded (never asked of GitHub), nothing is restarted, and "installing" it is leaving the checked APK in the
#: folder the server offers it from (`app_update_dir` of server.cfg; `{"settings": {"app_dir": "..."}}` in the file of `--config` changes it here).
APP_ID = "android"
APP_APK = "EH3D-ANDROID-CONTROL-release.apk"
#: What the folder of the app says about it, for the server.
APP_MANIFEST = "app.json"
APP_COMPONENT = {"repo": "EH3D-ANDROID-CONTROL", "asset": APP_APK, "install_dir": "/opt/eh3d-android", "program": None, "restart": None}


def arch() -> str:
    m = os.uname().machine if hasattr(os, "uname") else "x86_64"
    return {"aarch64": "aarch64", "arm64": "aarch64", "x86_64": "x86_64", "amd64": "x86_64"}.get(m, m)


#: Not to follow a link when a file is opened (Linux; the helper runs nowhere else).
NOFOLLOW = getattr(os, "O_NOFOLLOW", 0)

#: The actions of a request; any other word is a request that the helper refuses.
KINDS = ("check", "apply", "apply_upload", "undo", "restart", "clear_history")

#: The folder of the shared folder where the server leaves the files of an uploaded release, one folder for each component.
INBOX = "inbox"
#: The most bytes read of an uploaded package, of a signature and of a file of hashes (the record has `MAX_RECORD`).
MAX_UPLOAD = 256 << 20
MAX_SIGNATURE = 16 * 1024
MAX_SUM = 4 * 1024

#: The file where the server says, every half second or so, how many jobs it has open (`{"active": 0, "at": <unix seconds>}`). It is read just before the server is restarted.
JOBS_MARK = "jobs.json"
MAX_MARK = 4 * 1024
#: A mark older than this many seconds (or dated in the future) says nothing about the jobs: the restart is not done until a person confirms it.
JOBS_FRESH_S = 30
#: What the helper leaves when it did not restart because it cannot tell whether a job runs: the server shows it, a person confirms it (the action `restart`).
RESTART_PENDING = "restart-pending.json"
#: How long the restart waits for the jobs to end, and how often it looks again.
RESTART_WAIT_S = 120
RESTART_LOOK_S = 2
#: How many times the service is asked whether it is up after the restart of a new version, and the seconds before each time.
START_LOOKS = 10
START_LOOK_S = 1


def read_mark(shared: Path, now=time.time) -> dict:
    """The mark of the open jobs that the server leaves in the shared folder, as `{"active", "why", "jobs", "age_s"}`. `active` is the number of open jobs, 0 when
    there is no mark at all, and None when there is a mark that cannot be trusted: `why` is then `damaged` (not a plain small file with the two numbers) or `old`
    (not fresh, or dated in the future), and `jobs` and `age_s` are what it says, when it says it.
    The folder belongs to the account of the server: a link is never followed and no more than `MAX_MARK` bytes are read."""
    damaged = {"active": None, "why": "damaged", "jobs": None, "age_s": None}
    try:
        fd = os.open(shared / JOBS_MARK, os.O_RDONLY | NOFOLLOW)
    except FileNotFoundError:
        return {"active": 0, "why": "", "jobs": None, "age_s": None}
    except OSError:
        return damaged
    try:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            return damaged
        raw = os.read(fd, MAX_MARK + 1)
    except OSError:
        return damaged
    finally:
        os.close(fd)
    if len(raw) > MAX_MARK:
        return damaged
    try:
        mark = json.loads(raw.decode("utf-8"))
    except ValueError:
        return damaged
    if not isinstance(mark, dict):
        return damaged
    active, at = mark.get("active"), mark.get("at")
    if isinstance(active, bool) or not isinstance(active, int) or active < 0 or isinstance(at, bool) or not isinstance(at, (int, float)):
        return damaged
    age = now() - at
    if not abs(age) <= JOBS_FRESH_S:
        return {"active": None, "why": "old", "jobs": active, "age_s": int(age) if abs(age) < 10**9 else None}
    return {"active": active, "why": "", "jobs": active, "age_s": int(age)}


def jobs_open(shared: Path, now=time.time):
    """How many jobs the server says are open: a number, or None when its mark is there and cannot be trusted (`read_mark`)."""
    return read_mark(shared, now)["active"]


def wait_for_jobs(folder, comp_id: str, looking=jobs_open, sleep=time.sleep, now=time.monotonic, confirmed: bool = False) -> None:
    """Just before the server is restarted: a restart stops every job that runs, so the jobs are looked at once more (one may have begun between the request and now).
    The restart waits up to `RESTART_WAIT_S` for them to end and is refused if one still runs: the new version is installed but the service is not restarted.
    When it cannot be told whether a job runs (the mark is damaged or old) the restart is not done either, and `restart-pending.json` asks for a person to confirm it;
    `confirmed` is that confirmation: it lets the restart go on over a mark that cannot be trusted, never over one that says a job is open."""

    def clear(found) -> bool:
        return found == 0 or (confirmed and found is None)

    open_now = looking(folder.path)
    if clear(open_now):
        return
    told = "the mark of the open jobs cannot be trusted" if open_now is None else f"{open_now} job(s) are open"
    folder.say("updating", f"{comp_id}: {told}, the restart waits")
    give_up = now() + RESTART_WAIT_S
    while not clear(open_now) and now() < give_up:
        sleep(RESTART_LOOK_S)
        open_now = looking(folder.path)
    if clear(open_now):
        return
    if open_now is None:
        mark = read_mark(folder.path)
        asked = int(time.time())
        folder.write(RESTART_PENDING, {"id": f"{asked}-{comp_id}", "components": [comp_id], "why": mark["why"] or "damaged", "at": asked, "mark_jobs": mark["jobs"], "mark_age_s": mark["age_s"]})
        raise RuntimeError(
            f"{comp_id}: it cannot be told whether a job is running (the mark of the open jobs is damaged or old): the restart was not done; confirm it in Studio or the app, the new version is installed and runs when the service is restarted"
        )
    raise RuntimeError(
        f"{comp_id}: {open_now} job(s) are still open after {RESTART_WAIT_S} seconds: the restart was not done, so that no job is stopped; the new version runs when the service is restarted"
    )


def restarted(folder) -> None:
    """The service was restarted: nothing waits for a confirmation any more."""
    try:
        (folder.path / RESTART_PENDING).unlink()
    except OSError:
        pass


class Folder:
    """The shared folder: the files that the server and this helper leave for each other."""

    def __init__(self, path: Path):
        self.path = path
        self.log: list[str] = []
        self.state = "idle"
        self.message = ""
        self.steps: list[dict] = []
        self.percent = 0

    def read(self, name: str):
        """A file of the folder, or None; a link is never followed (the folder belongs to the account of the server, which could leave one)."""
        try:
            fd = os.open(self.path / name, os.O_RDONLY | NOFOLLOW)
            with os.fdopen(fd, "r", encoding="utf-8") as f:
                return json.loads(f.read())
        except (OSError, ValueError):
            return None

    def write(self, name: str, value) -> None:
        """Writes a file of the folder through a new temporary file: a link left in its place is removed, never written through, and the final rename replaces a link instead of following it."""
        tmp = self.path / (name + ".tmp")
        try:
            os.unlink(tmp)
        except FileNotFoundError:
            pass
        fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | NOFOLLOW, 0o644)
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            f.write(json.dumps(value, ensure_ascii=False))
        os.replace(tmp, self.path / name)

    def say(self, state: str, message: str) -> None:
        self.log = (self.log + [message])[-40:]
        self.state, self.message = state, message
        self.flush()

    def flush(self) -> None:
        self.write("status.json", {"state": self.state, "message": self.message, "log": self.log, "percent": self.percent, "steps": self.steps})

    def plan(self, ids: list) -> None:
        """The steps that a job will go through, all waiting: the Studio draws a bar for each."""
        self.steps = [{"id": i, "state": "pending", "percent": 0} for i in ids]
        self.percent = 0
        self.flush()

    def step(self, step_id: str, state: str) -> None:
        """Marks a step running, done or failed (a step that is not in the plan is ignored) and works out the percent of the whole job."""
        for st in self.steps:
            if st["id"] == step_id:
                st["state"] = state
                st["percent"] = 100 if state in ("done", "skipped") else 50 if state == "running" else st["percent"]
        done = sum(1 for st in self.steps if st["state"] in ("done", "skipped"))
        self.percent = round(100 * done / len(self.steps)) if self.steps else 0
        self.flush()

    def fail_running(self) -> None:
        """The step that was running when the job stopped is the one that failed."""
        for st in self.steps:
            if st["state"] == "running":
                st["state"] = "failed"
        self.flush()

    def remember(self, kind: str, label: str, state: str, started: int) -> None:
        """Keeps the job in the history (the last fifteen)."""
        history = self.read("history.json")
        history = history if isinstance(history, list) else []
        history.append({"id": str(started), "started": started, "kind": kind, "label": label, "state": state})
        self.write("history.json", history[-15:])


#: The most bytes the helper reads from one address: a release file is far smaller, and a bigger answer is not read to the end.
MAX_DOWNLOAD = 1 << 30


def http_get(url: str, timeout: int = 30, limit: int = MAX_DOWNLOAD) -> bytes:
    req = urllib.request.Request(url, headers={"User-Agent": "eh3d-update", "Accept": "application/vnd.github+json"})
    with urllib.request.urlopen(req, timeout=timeout) as r:  # noqa: S310 - the addresses are the ones of GitHub
        data = r.read(limit + 1)
    if len(data) > limit:
        raise RuntimeError(f"{url}: the answer is bigger than {limit} bytes, it was not read")
    return data


def latest_release(repo: str, get=http_get) -> dict:
    """The latest release of a repository: the version (without the v), its page, its date and its files."""
    data = json.loads(get(f"https://api.github.com/repos/{OWNER}/{repo}/releases/latest"))
    return {
        "latest": str(data["tag_name"]).lstrip("v"),
        "url": data.get("html_url", ""),
        "published": data.get("published_at", ""),
        "notes": str(data.get("body") or "")[:8000],
        "assets": {a["name"]: a["browser_download_url"] for a in data.get("assets", [])},
    }


def sha256_of(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def expected_hash(text: str, name: str) -> str:
    """The hash that a `.sha256` file gives for `name` (`HASH  NAME`, or only the hash)."""
    for line in text.splitlines():
        parts = line.split()
        if parts and len(parts[0]) == 64 and (len(parts) == 1 or parts[-1].lstrip("*") == name):
            return parts[0].lower()
    return ""


def safe_members(tar: tarfile.TarFile, dest: Path):
    """The members of an archive that stay inside the folder they are extracted to (no absolute names, no `..`, no links out)."""
    root = dest.resolve()
    for m in tar.getmembers():
        target = (dest / m.name).resolve()
        if not target.is_relative_to(root) or m.islnk() or m.issym() or m.isdev():
            raise ValueError(f"the archive holds an unsafe entry: {m.name}")
        yield m


def verify_signature(archive: Path, signature: bytes, signers: str, run=subprocess.run) -> bool:
    """True when `signature` (the text of an OpenSSH signature) is a valid signature of `archive` by one of the keys in `signers`."""
    with tempfile.TemporaryDirectory(prefix="eh3d-sig-") as tmp:
        sig_file = Path(tmp) / "file.sig"
        sig_file.write_bytes(signature)
        with archive.open("rb") as data:
            done = run(
                ["ssh-keygen", "-Y", "verify", "-f", signers, "-I", SIGNATURE_IDENTITY, "-n", SIGNATURE_NAMESPACE, "-s", str(sig_file)],
                stdin=data,
                capture_output=True,
            )
    return done.returncode == 0


def record_expected(repo: str, release: dict) -> bool:
    """Whether the release must have its record: it publishes the record or its signature, or its version is later than the last one published without."""
    if RECORD in release["assets"] or RECORD_SIG in release["assets"]:
        return True
    floor = LAST_WITHOUT_RECORD.get(repo)
    return floor is not None and is_older(floor, release["latest"])


def check_record(folder: Folder, comp_id: str, repo: str, release: dict, name: str, archive: Path, get, unsigned_allowed: bool) -> None:
    """Refuses the downloaded file `name` unless the record of the release is signed and names this repository, this version and this file as it arrived."""
    version = release["latest"]

    def refuse(why: str):
        raise RuntimeError(f"{comp_id}: {why}; nothing was installed")

    url, sig_url = release["assets"].get(RECORD), release["assets"].get(RECORD_SIG)
    if not url:
        refuse(f"the release {version} of {repo} has no {RECORD}, and this version must have one")
    data = get(url)
    if len(data) > MAX_RECORD:
        refuse(f"{RECORD} is bigger than {MAX_RECORD} bytes")
    if SIGNERS and sig_url:
        with tempfile.TemporaryDirectory(prefix="eh3d-record-") as tmp:
            record = Path(tmp) / RECORD
            record.write_bytes(data)
            if not verify_signature(record, get(sig_url), SIGNERS):
                refuse(f"the signature of {RECORD} is not one of the allowed signers")
    elif not unsigned_allowed:
        refuse(f"the release has no {RECORD_SIG}, and a record has to be signed")
    try:
        document = json.loads(data.decode("utf-8"))
        kind = (document["format"], document["format_version"])
        said_repo, said_version = document["repository"], document["version"]
        entries = [f for f in document["files"] if f["name"] == name]
    except (ValueError, KeyError, TypeError):
        refuse(f"{RECORD} is not a record of a release")
    if kind != ("eh3d-release", 1):
        refuse(f"{RECORD} is not a record of a release that this helper reads")
    if said_repo != f"{OWNER}/{repo}":
        refuse(f"{RECORD} is the record of {str(said_repo)[:80]!r}, not of {OWNER}/{repo}")
    if said_version != version:
        refuse(f"{RECORD} is the record of the version {str(said_version)[:40]!r}, not of {version}")
    if len(entries) != 1:
        refuse(f"{RECORD} does not name {name} once")
    if entries[0].get("sha256") != sha256_of(archive):
        refuse(f"{name} is not the file that {RECORD} names")
    if entries[0].get("arch") not in ("any", f"linux-{arch()}"):
        refuse(f"{RECORD} says {name} is built for {str(entries[0].get('arch'))[:40]!r}, not for this machine")
    folder.say("updating", f"{comp_id}: the record of the release agrees ({repo} {version})")


def refresh_helper(folder: Folder, comp_id: str, comp: dict, tree: Path, own: Path = None) -> bool:
    """Puts the copy of this script that comes in the release in its place (written beside it and moved, never half written). Only a file that parses is taken; the next
    request is answered by it. True when the script was replaced."""
    rel = comp.get("helper")
    if not rel:
        return False
    own = own or HELPER_PATH
    new = tree / rel
    if not new.is_file():
        return False
    data = new.read_bytes()
    try:
        if own.read_bytes() == data:
            return False
    except OSError:
        pass
    try:
        compile(data, str(new), "exec")
    except SyntaxError as e:
        folder.say("updating", f"{comp_id}: the update helper in this release was left aside ({e.msg}, line {e.lineno})")
        return False
    tmp = own.with_name(own.name + ".new")
    tmp.write_bytes(data)
    os.chmod(tmp, 0o644)
    os.replace(tmp, own)
    folder.say("updating", f"{comp_id}: the update helper was replaced by the one of this release")
    return True


def version_key(text) -> tuple | None:
    """The numbers of a version (`1.2.3`, `v1.2`) to compare two of them, or None when it does not start with numbers."""
    match = re.match(r"v?(\d+(?:\.\d+)*)", str(text or "").strip())
    return tuple(int(part) for part in match.group(1).split(".")) if match else None


def is_older(candidate, installed) -> bool:
    """True when both versions can be read and the candidate is lower than the installed one (the shorter one is completed with zeros)."""
    a, b = version_key(candidate), version_key(installed)
    if a is None or b is None:
        return False
    size = max(len(a), len(b))
    return a + (0,) * (size - len(a)) < b + (0,) * (size - len(b))


def check_declared_version(comp_id: str, stage: Path, name: str, version: str) -> None:
    """Refuses an unpacked package (the file `name`, in `stage`) that does not say inside that it is `version`: its signature says who made the bytes, not which release
    they are, so a package of an earlier release renamed and published as a newer one would otherwise be installed."""
    entries = list(stage.iterdir())
    folder = entries[0] if len(entries) == 1 and entries[0].is_dir() else None
    declaration = (folder or stage) / "version.json"
    if declaration.is_file():
        try:
            declared = json.loads(declaration.read_text(encoding="utf-8")).get("version")
        except (OSError, ValueError, AttributeError):
            declared = None
        if declared == version:
            return
        raise RuntimeError(f"{comp_id}: {name} is published as {version} but its version.json says {str(declared)[:40]!r}; nothing was installed")
    stem = name.removesuffix(".tar.gz")
    if folder is not None and folder.name == stem:
        return
    raise RuntimeError(f"{comp_id}: {name} does not say inside that it is {version} (no version.json and no folder called {stem}); nothing was installed")


def copy_data(folder: Folder, comp_id: str, comp: dict, run=subprocess.run) -> None:
    """Runs the backup of the data of a component that says how (`backup`: [script, settings file]). A copy that fails stops the update; a machine without the
    script goes on and says that no copy was made. `backup_before_update: false` in the settings of the helper leaves it out."""
    if not comp.get("backup") or not BACKUP_BEFORE_UPDATE:
        return
    script, settings = (Path(p) for p in comp["backup"])
    if not script.is_file():
        folder.say("updating", f"{comp_id}: no copy of the data was made before the update ({script.name} is not installed)")
        return
    command = ["runuser", "-u", "eh3d", "--", "/usr/bin/python3", str(script)]
    if settings.is_file():
        command += ["--config", str(settings)]
    folder.say("updating", f"{comp_id}: copying the data before the update")
    try:
        run(command, check=True)
    except (subprocess.CalledProcessError, OSError) as e:
        raise RuntimeError(f"{comp_id}: the copy of the data failed, nothing was changed (see eh3d-backup.service): {e}") from None


def install(folder: Folder, comp_id: str, comp: dict, release: dict, get=http_get, run=subprocess.run, allow_unsigned: bool = False, signed_only: bool = False, source: str = "downloading") -> None:
    """Checks the files of a release and installs it. `signed_only` (an uploaded release) leaves out every way of allowing the hash alone."""
    version = release["latest"]
    hash_allowed = not signed_only and (ALLOW_UNSIGNED or allow_unsigned)
    if not re.fullmatch(r"\d+(\.\d+){0,3}", version):
        raise RuntimeError(f"{comp_id}: the latest release is not named by a version; nothing was installed")
    installed = version_in(Path(comp["install_dir"]))
    if not ALLOW_DOWNGRADE and is_older(version, installed):
        raise RuntimeError(f"{comp_id}: the latest release says {version} but {installed} is installed; nothing was installed (allow_downgrade in the settings of the helper allows going back)")
    name = comp["asset"].format(version=version, arch=arch())
    url = release["assets"].get(name)
    if not url:
        raise RuntimeError(f"the release {version} has no file called {name}")
    folder.step(f"{comp_id}.download", "running")
    folder.say("updating", f"{comp_id}: {source} {name}")
    with tempfile.TemporaryDirectory(prefix="eh3d-update-") as tmp:
        tmpdir = Path(tmp)
        archive = tmpdir / name
        archive.write_bytes(get(url, 600))
        folder.step(f"{comp_id}.download", "done")
        folder.step(f"{comp_id}.verify", "running")
        hash_url = release["assets"].get(name + ".sha256")
        if not hash_url:
            raise RuntimeError(f"the release has no {name}.sha256 to check the file with")
        want = expected_hash(get(hash_url).decode("utf-8", "replace"), name)
        if not want or sha256_of(archive) != want:
            raise RuntimeError(f"{name}: the hash does not match, nothing was installed")
        sig_url = release["assets"].get(name + ".sig")
        if SIGNERS and sig_url:
            # a signature that is published must verify, also when the hash alone is allowed
            if not verify_signature(archive, get(sig_url), SIGNERS):
                raise RuntimeError(f"{name}: the signature is not one of the allowed signers, nothing was installed")
            folder.say("updating", f"{comp_id}: the signature is right")
        elif hash_allowed:
            why = "the release has no signature" if SIGNERS else "no file of allowed signers"
            folder.say("updating", f"{comp_id}: {why}, and the installation by the hash alone is allowed: the hash proves the file arrived whole, not who made it")
        elif SIGNERS:
            raise RuntimeError(f"the release has no {name}.sig and this machine only installs what is signed ({SIGNERS}); nothing was installed")
        else:
            raise RuntimeError(
                f"this machine has no file of allowed signers ({DEFAULT_SIGNERS}) and installs only what is signed: nothing was installed. "
                "Put the file there, or allow the installation checked by the hash alone (update_allow_unsigned in the security page of Studio, require_signature in the settings of the helper)"
            )
        unsigned_allowed = hash_allowed
        # the record is judged before anything else is taken for good: the hash alone is never enough for a version that must have its record
        if record_expected(comp["repo"], release):
            check_record(folder, comp_id, comp["repo"], release, name, archive, get, unsigned_allowed)
        folder.say("updating", f"{comp_id}: the hash is right, unpacking")
        folder.step(f"{comp_id}.verify", "done")
        folder.step(f"{comp_id}.install", "running")
        stage = tmpdir / "stage"
        stage.mkdir()
        with tarfile.open(archive) as tar:
            tar.extractall(stage, members=list(safe_members(tar, stage)))  # noqa: S202 - the members were checked
        check_declared_version(comp_id, stage, name, version)
        entries = [p for p in stage.iterdir()]
        # an archive with one folder inside is taken from inside it
        src = entries[0] if len(entries) == 1 and entries[0].is_dir() else stage
        target = Path(comp["install_dir"])
        target.parent.mkdir(parents=True, exist_ok=True)
        # a new version may write the data in a way the one before cannot read: the data is copied before anything is changed
        if target.exists():
            copy_data(folder, comp_id, comp, run)
        new = target.parent / (target.name + ".new")
        if new.exists():
            shutil.rmtree(new)
        shutil.copytree(src, new)
        if comp.get("program"):
            os.chmod(new / comp["program"], 0o755)
        (new / VERSION_MARK).write_text(version + chr(10), encoding="utf-8")
        refresh_helper(folder, comp_id, comp, new)
        old = target.parent / (target.name + ".previous")
        if old.exists():
            shutil.rmtree(old)
        settle()   # the new files are on the disk before anything takes the place of the old ones
        if target.exists():
            target.rename(old)
        new.rename(target)
        settle()
    folder.step(f"{comp_id}.install", "done")
    folder.say("updating", f"{comp_id}: installed {version}")
    if comp.get("restart"):
        folder.step(f"{comp_id}.restart", "running")
        wait_for_jobs(folder, comp_id)
        folder.say("updating", f"{comp_id}: restarting")
        if not starts(comp, run):
            put_back(comp_id, comp, version, run)
        restarted(folder)
        folder.step(f"{comp_id}.restart", "done")


def settle(folder_of_install: Path = None) -> None:
    """Writes to the disk what was copied and renamed, so that a power cut does not leave a name without its files (nothing to do where the system has no such call)."""
    if hasattr(os, "sync"):
        os.sync()


def recover(config: dict) -> list:
    """A power cut between the two renames of an update leaves a component with no folder: the version kept beside it is put back. Says which components were."""
    put = []
    for comp_id, comp in config.items():
        target, old = Path(comp["install_dir"]), previous_of(comp)
        if not target.exists() and old.is_dir():
            old.rename(target)
            put.append(comp_id)
    if put:
        settle()
    return put


def close_cut_status(shared: Path) -> bool:
    """At the start of the machine no helper is running: a status that still says checking or updating is what an interrupted run left, and no new request is
    taken while it stands. It is turned into an error. True when it was."""
    if not shared.is_dir():
        return False
    folder = Folder(shared)
    status = folder.read("status.json")
    if not isinstance(status, dict) or status.get("state") not in ("checking", "updating"):
        return False
    why = "the earlier run of the update helper was cut short: check what is installed and ask again"
    log = status.get("log") if isinstance(status.get("log"), list) else []
    try:
        folder.write("status.json", {**status, "state": "error", "message": why, "log": (log + [why])[-40:]})
    except OSError:
        return False
    return True


def starts(comp: dict, run) -> bool:
    """Restarts the service and says whether it stays up, when the component says how that is asked (`alive`)."""
    try:
        run(comp["restart"], check=True)
    except (subprocess.CalledProcessError, OSError):
        if not comp.get("alive"):
            raise
        return False
    if not comp.get("alive"):
        return True
    for _ in range(START_LOOKS):
        time.sleep(START_LOOK_S)
        if getattr(run(comp["alive"]), "returncode", 0) != 0:
            return False
    return True


def put_back(comp_id: str, comp: dict, version: str, run) -> None:
    """A new version that does not start: the one before takes its place and is started. It always ends in the error that says what was done."""
    target, old = Path(comp["install_dir"]), previous_of(comp)
    if not old.is_dir():
        raise RuntimeError(f"{comp_id}: {version} did not start and there is no earlier version to put back")
    failed = target.parent / (target.name + ".failed")
    if failed.exists():
        shutil.rmtree(failed)
    target.rename(failed)
    old.rename(target)
    if not starts(comp, run):
        raise RuntimeError(f"{comp_id}: {version} did not start; the version before was put back and it did not start either")
    raise RuntimeError(f"{comp_id}: {version} did not start; the version before was put back")


class Inbox:
    """The uploaded files of one component. The folder belongs to the account of the server, which could swap any name for a link, a pipe or another file while
    the helper looks: it is opened once, without following links, and each file is opened inside it the same way and judged by what was opened."""

    def __init__(self, shared: Path, comp_id: str):
        self.fd = None
        if os.open not in os.supports_dir_fd or not NOFOLLOW:
            raise RuntimeError("this system cannot read an uploaded release safely; nothing was installed")
        flags = os.O_RDONLY | os.O_DIRECTORY | NOFOLLOW
        try:
            top = os.open(shared / INBOX, flags)
            try:
                self.fd = os.open(comp_id, flags, dir_fd=top)
            finally:
                os.close(top)
        except OSError:
            raise RuntimeError(f"{comp_id}: there are no uploaded files to install; nothing was installed") from None

    def __enter__(self):
        return self

    def __exit__(self, *_):
        if self.fd is not None:
            os.close(self.fd)
            self.fd = None

    def copy(self, name: str, dest: Path, limit: int) -> None:
        """Copies the file `name` to `dest` (a folder of the helper), refusing anything but a plain file with one name and at most `limit` bytes."""
        try:
            # without O_NONBLOCK a pipe left in the place of the file would hold the helper for ever
            fd = os.open(name, os.O_RDONLY | NOFOLLOW | os.O_NONBLOCK, dir_fd=self.fd)
        except FileNotFoundError:
            raise RuntimeError(f"the uploaded files lack {name}; nothing was installed") from None
        except OSError:
            raise RuntimeError(f"the uploaded file {name} cannot be opened (a link?); nothing was installed") from None
        with os.fdopen(fd, "rb") as src:
            info = os.fstat(src.fileno())
            if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
                raise RuntimeError(f"the uploaded file {name} is not a plain file; nothing was installed")
            total = 0
            with dest.open("xb") as out:
                while chunk := src.read(1 << 20):
                    total += len(chunk)
                    if total > limit:
                        raise RuntimeError(f"the uploaded file {name} is bigger than {limit} bytes; nothing was installed")
                    out.write(chunk)

    def clear(self) -> None:
        """Removes the uploaded files (a link is removed, not what it points at)."""
        for name in os.listdir(self.fd):
            try:
                os.unlink(name, dir_fd=self.fd)
            except OSError:
                pass


def install_upload(folder: Folder, comp_id: str, comp: dict, run=subprocess.run) -> None:
    """Installs the release that was uploaded for a component, from a copy of its files that only the helper can touch. The version is the one the signed record says."""

    def refuse(why: str):
        raise RuntimeError(f"{comp_id}: {why}; nothing was installed")

    if not SIGNERS:
        refuse(f"this machine has no file of allowed signers ({DEFAULT_SIGNERS}), and an uploaded release is installed only when it is signed")
    with tempfile.TemporaryDirectory(prefix="eh3d-upload-") as tmp:
        own = Path(tmp)
        with Inbox(folder.path, comp_id) as inbox:
            inbox.copy(RECORD, own / RECORD, MAX_RECORD)
            inbox.copy(RECORD_SIG, own / RECORD_SIG, MAX_SIGNATURE)
            # nothing of the record is believed before its signature is
            if not verify_signature(own / RECORD, (own / RECORD_SIG).read_bytes(), SIGNERS):
                refuse(f"the signature of {RECORD} is not one of the allowed signers")
            try:
                document = json.loads((own / RECORD).read_text(encoding="utf-8"))
                said_repo, version = document["repository"], document["version"]
            except (ValueError, KeyError, TypeError):
                refuse(f"{RECORD} is not a record of a release")
            if said_repo != f"{OWNER}/{comp['repo']}":
                refuse(f"{RECORD} is the record of {str(said_repo)[:80]!r}, not of {OWNER}/{comp['repo']}")
            if not isinstance(version, str) or not re.fullmatch(r"\d+(\.\d+){0,3}", version):
                refuse(f"{RECORD} does not name a version")
            name = comp["asset"].format(version=version, arch=arch())
            inbox.copy(name, own / name, MAX_UPLOAD)
            inbox.copy(name + ".sha256", own / (name + ".sha256"), MAX_SUM)
            inbox.copy(name + ".sig", own / (name + ".sig"), MAX_SIGNATURE)
        release = {"latest": version, "assets": {n: n for n in (RECORD, RECORD_SIG, name, name + ".sha256", name + ".sig")}}

        def get(asset: str, timeout: int = 0) -> bytes:
            return (own / asset).read_bytes()

        install(folder, comp_id, comp, release, get, run, signed_only=True, source="reading the uploaded")
    try:
        with Inbox(folder.path, comp_id) as inbox:
            inbox.clear()
    except (OSError, RuntimeError):
        pass   # the release is installed; the server removes old uploads


def published_code(target: Path):
    """The version code of the app that is published, or None when there is none that can be read."""
    try:
        value = json.loads((target / APP_MANIFEST).read_text(encoding="utf-8")).get("version_code")
    except (OSError, ValueError, AttributeError):
        return None
    return value if type(value) is int else None


def publish_app(folder: Folder, comp: dict) -> None:
    """Publishes the Android app that was uploaded: the record has to be signed by an allowed signer (always) and name this app, its version, its version code and the
    APK as it arrived. A version code lower than the published one is refused. The phone checks the hash and the signature of the APK itself again."""

    def refuse(why: str):
        raise RuntimeError(f"{APP_ID}: {why}; nothing was installed")

    if not SIGNERS:
        refuse(f"this machine has no file of allowed signers ({DEFAULT_SIGNERS}), and an uploaded release is installed only when it is signed")
    with tempfile.TemporaryDirectory(prefix="eh3d-app-") as tmp:
        own = Path(tmp)
        folder.step(f"{APP_ID}.download", "running")
        folder.say("updating", f"{APP_ID}: reading the uploaded {APP_APK}")
        with Inbox(folder.path, APP_ID) as inbox:
            inbox.copy(RECORD, own / RECORD, MAX_RECORD)
            inbox.copy(RECORD_SIG, own / RECORD_SIG, MAX_SIGNATURE)
            inbox.copy(APP_APK, own / APP_APK, MAX_UPLOAD)
            inbox.copy(APP_APK + ".sha256", own / (APP_APK + ".sha256"), MAX_SUM)
        folder.step(f"{APP_ID}.download", "done")
        folder.step(f"{APP_ID}.verify", "running")
        # nothing of the record is believed before its signature is
        if not verify_signature(own / RECORD, (own / RECORD_SIG).read_bytes(), SIGNERS):
            refuse(f"the signature of {RECORD} is not one of the allowed signers")
        try:
            document = json.loads((own / RECORD).read_text(encoding="utf-8"))
            kind = (document["format"], document["format_version"])
            said_repo, version, code = document["repository"], document["version"], document["version_code"]
            entries = [f for f in document["files"] if f["name"] == APP_APK]
        except (ValueError, KeyError, TypeError):
            refuse(f"{RECORD} is not a record of a release of the app (it needs the version code)")
        if kind != ("eh3d-release", 1):
            refuse(f"{RECORD} is not a record of a release that this helper reads")
        if said_repo != f"{OWNER}/{comp['repo']}":
            refuse(f"{RECORD} is the record of {str(said_repo)[:80]!r}, not of {OWNER}/{comp['repo']}")
        if not isinstance(version, str) or not re.fullmatch(r"\d+(\.\d+){0,3}", version):
            refuse(f"{RECORD} does not name a version")
        if type(code) is not int or not 0 < code < 2**31:
            refuse(f"{RECORD} does not name a version code")
        if len(entries) != 1 or entries[0].get("arch") != "android":
            refuse(f"{RECORD} does not name {APP_APK} once, as an Android package")
        digest = sha256_of(own / APP_APK)
        if entries[0].get("sha256") != digest:
            refuse(f"{APP_APK} is not the file that {RECORD} names")
        if expected_hash((own / (APP_APK + ".sha256")).read_text(encoding="utf-8", errors="replace"), APP_APK) != digest:
            refuse(f"{APP_APK}: the hash does not match")
        target = Path(comp["install_dir"])
        before = published_code(target)
        if not ALLOW_DOWNGRADE and before is not None and code < before:
            refuse(f"the version code {code} is lower than the published one ({before})")
        folder.step(f"{APP_ID}.verify", "done")
        folder.step(f"{APP_ID}.install", "running")
        target.parent.mkdir(parents=True, exist_ok=True)
        new = target.parent / (target.name + ".new")
        if new.exists():
            shutil.rmtree(new)
        new.mkdir()
        for name in (APP_APK, RECORD, RECORD_SIG):
            shutil.copyfile(own / name, new / name)
        manifest = {"version": version, "version_code": code, "size": (new / APP_APK).stat().st_size, "sha256": digest}
        (new / APP_MANIFEST).write_text(json.dumps(manifest) + chr(10), encoding="utf-8")
        (new / VERSION_MARK).write_text(version + chr(10), encoding="utf-8")
        # the account of the server has to read it, and only root writes it
        os.chmod(new, 0o755)
        for entry in new.iterdir():
            os.chmod(entry, 0o644)
        old = target.parent / (target.name + ".previous")
        if old.exists():
            shutil.rmtree(old)
        if target.exists():
            target.rename(old)
        new.rename(target)
    folder.step(f"{APP_ID}.install", "done")
    folder.say("updating", f"{APP_ID}: published {version} (version code {code})")
    try:
        with Inbox(folder.path, APP_ID) as inbox:
            inbox.clear()
    except (OSError, RuntimeError):
        pass   # the app is published; the server removes old uploads


def apply_upload(folder: Folder, config: dict, ids: list, run=subprocess.run) -> None:
    if not ids:
        raise RuntimeError("say which components to install")
    folder.plan(steps_of(config, ids))
    for comp_id in ids:
        if comp_id == APP_ID:
            publish_app(folder, config[comp_id])
        else:
            install_upload(folder, comp_id, config[comp_id], run)
    folder.say("done", "updated: " + ", ".join(ids))


def version_in(path: Path):
    """The version of an installed folder: what the helper left in it, or the `version` of the `version.json` that the pages bring. None when it cannot be told."""
    try:
        text = (path / VERSION_MARK).read_text(encoding="utf-8").strip()
        if text:
            return text
    except OSError:
        pass
    try:
        value = json.loads((path / "version.json").read_text(encoding="utf-8")).get("version")
        return str(value) if value else None
    except (OSError, ValueError, AttributeError):
        return None


def previous_of(comp: dict) -> Path:
    target = Path(comp["install_dir"])
    return target.parent / (target.name + ".previous")


def write_previous(folder: Folder, config: dict) -> None:
    """Says which components have a version left behind that can be put back, and which version it is."""
    found = {}
    for comp_id, comp in config.items():
        old = previous_of(comp)
        found[comp_id] = {"available": old.is_dir(), "version": version_in(old) if old.is_dir() else None}
    folder.write("previous.json", found)


def undo_steps(config: dict, ids: list) -> list:
    out = []
    for comp_id in ids:
        comp = config.get(comp_id)
        if comp is None:
            continue
        out.append(f"{comp_id}.restore")
        if comp.get("restart"):
            out.append(f"{comp_id}.restart")
    return out


def undo(folder: Folder, config: dict, ids: list, run=subprocess.run) -> None:
    """Puts back the version that an update left behind. The one installed takes its place as the one left behind, so doing it twice goes forward again."""
    if not ids:
        raise RuntimeError("say which components to put back")
    for comp_id in ids:
        if not previous_of(config[comp_id]).is_dir():
            raise RuntimeError(f"{comp_id}: there is no earlier version kept to put back")
    folder.plan(undo_steps(config, ids))
    for comp_id in ids:
        comp = config[comp_id]
        target, old = Path(comp["install_dir"]), previous_of(comp)
        folder.step(f"{comp_id}.restore", "running")
        before, after = version_in(target), version_in(old)
        folder.say("updating", f"{comp_id}: putting back {after or 'the earlier version'}")
        aside = target.parent / (target.name + ".undone")
        if aside.exists():
            shutil.rmtree(aside)
        if target.exists():
            target.rename(aside)
        old.rename(target)
        if aside.exists():
            aside.rename(old)
        folder.step(f"{comp_id}.restore", "done")
        folder.say("updating", f"{comp_id}: back to {after or 'the earlier version'} (was {before or 'unknown'})")
        if comp.get("restart"):
            folder.step(f"{comp_id}.restart", "running")
            wait_for_jobs(folder, comp_id)
            folder.say("updating", f"{comp_id}: restarting")
            run(comp["restart"], check=True)
            restarted(folder)
            folder.step(f"{comp_id}.restart", "done")
    folder.say("done", "put back: " + ", ".join(ids))


def restart(folder: Folder, config: dict, ids: list, confirmed, run=subprocess.run) -> None:
    """The restart that was left waiting for a person, confirmed: `confirmed` names the one the person saw (`id` of `restart-pending.json`)."""
    pending = folder.read(RESTART_PENDING)
    if not isinstance(pending, dict) or not isinstance(confirmed, str) or pending.get("id") != confirmed:
        raise RuntimeError("there is no restart waiting for this confirmation; nothing was restarted")
    waiting = pending.get("components")
    named = [c for c in ids if isinstance(waiting, list) and c in waiting and config[c].get("restart")]
    if not named:
        raise RuntimeError("no component waits for this restart; nothing was restarted")
    folder.plan([f"{c}.restart" for c in named])
    for comp_id in named:
        comp = config[comp_id]
        folder.step(f"{comp_id}.restart", "running")
        wait_for_jobs(folder, comp_id, confirmed=True)
        folder.say("updating", f"{comp_id}: restarting")
        if not starts(comp, run):
            put_back(comp_id, comp, version_in(Path(comp["install_dir"])) or "the new version", run)
        restarted(folder)
        folder.step(f"{comp_id}.restart", "done")
    folder.say("done", "restarted: " + ", ".join(named))


def check(folder: Folder, config: dict, get=http_get) -> list:
    found, failed = [], []
    for comp_id, comp in config.items():
        folder.say("checking", f"{comp_id}: asking GitHub for the latest release of {comp['repo']}")
        try:
            r = latest_release(comp["repo"], get)
            found.append({"id": comp_id, "repo": comp["repo"], "latest": r["latest"], "url": r["url"], "published": r["published"], "notes": r["notes"]})
        except Exception as e:  # a repository without a release, or no network: said, and the rest goes on
            folder.say("checking", f"{comp_id}: {e}")
            if "404" not in str(e):
                failed.append(f"{comp_id}: {e}")
    # nothing could be asked: that is not "no news", and the list of the last check stays
    if failed and not found:
        raise RuntimeError("the releases could not be asked: " + failed[0])
    folder.write("components.json", found)
    return found


def steps_of(config: dict, ids: list) -> list:
    """The ids of the steps of an update: download, verify and install of each component, and its restart when it has one."""
    out = []
    for comp_id in ids:
        comp = config.get(comp_id)
        if comp is None:
            continue
        out += [f"{comp_id}.download", f"{comp_id}.verify", f"{comp_id}.install"]
        if comp.get("restart"):
            out.append(f"{comp_id}.restart")
    return out


def apply(folder: Folder, config: dict, ids: list, get=http_get, run=subprocess.run, allow_unsigned: bool = False) -> None:
    folder.plan(steps_of(config, ids))
    done = []
    for comp_id in ids:
        comp = config.get(comp_id)
        if comp is None:
            raise RuntimeError(f"{comp_id} is not a component of this helper")
        release = latest_release(comp["repo"], get)
        install(folder, comp_id, comp, release, get, run, allow_unsigned)
        done.append(comp_id)
    folder.say("done", "updated: " + ", ".join(done))


def handle(folder: Folder, config: dict, get=http_get, run=subprocess.run, app: dict = APP_COMPONENT) -> bool:
    """Does what request.json says (and removes it). False when there was no request."""
    request = folder.read("request.json")
    if request is None:
        return False
    try:
        (folder.path / "request.json").unlink()
    except OSError:
        pass
    folder.log = []
    folder.steps, folder.percent = [], 0
    started = int(time.time())
    kind = str(request.get("action", ""))
    if kind not in KINDS:
        kind = ""   # nothing the server's account wrote is copied into a file this helper writes as root
    if kind == "clear_history":
        # emptying the list is not a job to put in it
        folder.write("history.json", [])
        folder.say("done", "the history is empty")
        write_previous(folder, config)
        return True
    # the app of the phones can only be uploaded: it is known to that action and to no other
    uploadable = {**config, APP_ID: app}
    named = uploadable if kind == "apply_upload" else config
    label = ", ".join(c for c in request.get("components", []) if c in named) if kind in ("apply", "apply_upload", "undo", "restart") else kind
    state = "done"
    try:
        if kind == "check":
            found = check(folder, config, get)
            folder.say("done", f"{len(found)} component(s) checked")
        elif kind == "apply":
            # the server may restart itself: the result is written before that, so the Studio can show it when it comes back
            apply(folder, config, [c for c in request.get("components", []) if c in config], get, run, request.get("allow_unsigned") is True)
        elif kind == "apply_upload":
            apply_upload(folder, uploadable, [c for c in request.get("components", []) if c in uploadable], run)
        elif kind == "undo":
            undo(folder, config, [c for c in request.get("components", []) if c in config], run)
        elif kind == "restart":
            restart(folder, config, [c for c in request.get("components", []) if c in config], request.get("confirmed"), run)
        else:
            raise RuntimeError("the request is neither check, apply, apply_upload, undo, restart nor clear_history")
    except Exception as e:
        state = "failed"
        folder.fail_running()
        folder.say("error", str(e))
    folder.remember(kind or "unknown", label, state, started)
    try:
        write_previous(folder, config)
    except OSError:
        pass
    return True


def split_settings(config: dict):
    """The components of a configuration and its settings (the key `settings`, which is not a component): `(components, settings)`."""
    components = {k: v for k, v in config.items() if k != "settings"}
    settings = config.get("settings")
    return components, settings if isinstance(settings, dict) else {}


def main(argv=None) -> int:
    p = argparse.ArgumentParser(description="Updates the EH3D services from the releases of GitHub, as the server asks.")
    p.add_argument("--dir", required=True, help="the shared folder (updates_dir of server.cfg)")
    p.add_argument("--signers", help="the file of allowed signers (ssh-keygen format): when given or present at /etc/eh3d-update.signers, only signed releases are installed")
    p.add_argument("--allow-unsigned", action="store_true", help="install a release that has no signature when its hash is right (by default a signature is required)")
    p.add_argument("--allow-downgrade", action="store_true", help="install a release that is older than the installed version (by default it is refused)")
    p.add_argument("--recover", action="store_true", help="only put back the version of a component whose folder an interrupted update left missing (run at boot, before the server)")
    p.add_argument("--config", help="a JSON file that replaces the components (id: repo, asset, install_dir, program, restart) and may hold {\"settings\": {\"require_signature\": false}}")
    a = p.parse_args(argv)
    global SIGNERS, ALLOW_UNSIGNED, ALLOW_DOWNGRADE, BACKUP_BEFORE_UPDATE
    if a.signers:
        SIGNERS = a.signers
    config = DEFAULT_CONFIG
    if a.config:
        config = json.loads(Path(a.config).read_text(encoding="utf-8"))
    config, settings = split_settings(config)
    ALLOW_UNSIGNED = a.allow_unsigned or settings.get("require_signature") is False
    ALLOW_DOWNGRADE = a.allow_downgrade or settings.get("allow_downgrade") is True
    BACKUP_BEFORE_UPDATE = settings.get("backup_before_update") is not False
    if a.recover:
        for comp_id in recover(config):
            print(f"{comp_id}: an update was interrupted; the version before was put back")
        close_cut_status(Path(a.dir))
        return 0
    folder = Folder(Path(a.dir))
    folder.path.mkdir(parents=True, exist_ok=True)
    app = dict(APP_COMPONENT)
    if isinstance(settings.get("app_dir"), str) and settings["app_dir"]:
        app["install_dir"] = settings["app_dir"]
    handle(folder, config, app=app)
    return 0


if __name__ == "__main__":
    sys.exit(main())
