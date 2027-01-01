# =============================================================================
# EH3D-SERVER - tests/test_deploy_files.py
# Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
# GPL-3.0-or-later - see LICENSE
# =============================================================================
# EH3D-SERVER - tests/test_deploy_files.py: the files of the deployment (systemd units, the Caddy example) say what the guide says they do.    python -I tests/test_deploy_files.py
import importlib.util
import json
import os
import re
import shutil
import subprocess
import tempfile
import unittest
from datetime import datetime
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEPLOY = ROOT / "deploy"


def settings(path: Path) -> dict:
    """The `Key=value` lines of a unit, by key (a key that repeats keeps the last)."""
    found = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if line and not line.startswith("#") and not line.startswith("[") and "=" in line:
            key, value = line.split("=", 1)
            found[key.strip()] = value.strip()
    return found


class ServerUnit(unittest.TestCase):
    def setUp(self):
        self.unit = settings(DEPLOY / "eh3d-server.service")

    def test_it_stops_on_sigterm_and_gives_the_server_time_to_stop_the_machines(self):
        self.assertEqual(self.unit["KillSignal"], "SIGTERM")
        self.assertGreaterEqual(int(self.unit["TimeoutStopSec"]), 10)
        self.assertEqual(self.unit["Restart"], "on-failure")

    def test_the_longest_stop_a_setting_allows_fits_before_the_unit_kills_the_server(self):
        config = (ROOT / "src" / "config.rs").read_text(encoding="utf-8")
        longest = int(re.search(r'"grbl_stop_wait_s" => c\.grbl_stop_wait_s = number\(&key, value, \d+, (\d+)\)', config).group(1))
        # the stop of every machine waits that long and 2 s more, and the server then takes a few seconds to end
        self.assertGreaterEqual(int(self.unit["TimeoutStopSec"]), longest + 15)

    def test_it_is_hardened_but_can_use_the_serial_ports(self):
        self.assertEqual(self.unit["UMask"], "0077")
        self.assertIn("dialout", self.unit["SupplementaryGroups"].split())
        for key in ("NoNewPrivileges", "PrivateTmp", "ProtectHome", "ProtectKernelTunables", "ProtectControlGroups", "RestrictSUIDSGID", "LockPersonality"):
            self.assertEqual(self.unit[key], "true", key)
        self.assertEqual(self.unit["ProtectSystem"], "strict")
        # the controllers are devices: they would disappear
        self.assertNotIn("PrivateDevices", self.unit)
        self.assertEqual(set(self.unit["RestrictAddressFamilies"].split()), {"AF_INET", "AF_INET6", "AF_UNIX"})

    def test_it_writes_only_where_the_guide_says(self):
        self.assertEqual(
            set(self.unit["ReadWritePaths"].split()),
            {"/var/lib/eh3d-server", "/var/lib/eh3d-updates", "/etc/eh3d-server"},
        )

    def test_it_can_write_the_settings_file_without_loosening_the_rest(self):
        # PUT /api/v1/settings/values rewrites server.cfg: the folder of the file is writable, and only it of /etc
        paths = self.unit["ReadWritePaths"].split()
        self.assertIn("/etc/eh3d-server", paths)
        self.assertNotIn("/etc", paths)
        self.assertFalse([p for p in paths if p in ("/", "/usr", "/boot", "/home", "/opt/eh3d-server")])
        # the hardening that keeps everything else read only is still there
        self.assertEqual(self.unit["ProtectSystem"], "strict")
        self.assertEqual(self.unit["ProtectHome"], "true")
        self.assertEqual(self.unit["NoNewPrivileges"], "true")
        self.assertEqual(self.unit["UMask"], "0077")
        # the guide tells the same folder and names the owner it needs
        guide = (ROOT / "docs" / "DEPLOY.md").read_text(encoding="utf-8")
        self.assertIn("ReadWritePaths=", guide)
        self.assertIn("/etc/eh3d-server", guide)
        self.assertRegex(guide, r"install -d -o eh3d [^\n]*/etc/eh3d-server")


class BackupUnits(unittest.TestCase):
    def test_the_service_reads_the_data_and_writes_only_the_copies(self):
        unit = settings(DEPLOY / "eh3d-backup.service")
        self.assertEqual(unit["Type"], "oneshot")
        self.assertEqual(unit["ReadOnlyPaths"], "/var/lib/eh3d-server")
        self.assertEqual(unit["ReadWritePaths"], "/var/backups/eh3d-server")
        self.assertEqual(unit["UMask"], "0077")
        self.assertIn("eh3d-backup.py", unit["ExecStart"])

    def test_the_timer_runs_every_day_and_catches_up(self):
        timer = settings(DEPLOY / "eh3d-backup.timer")
        self.assertIn("*-*-*", timer["OnCalendar"])
        self.assertEqual(timer["Persistent"], "true")
        self.assertEqual(timer["Unit"], "eh3d-backup.service")

    def test_the_example_settings_are_the_defaults_of_the_script(self):
        spec = importlib.util.spec_from_file_location("b", DEPLOY / "eh3d-backup.py")
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        got = mod.read_config(DEPLOY / "backup.cfg.example")
        default = mod.read_config(None)
        self.assertEqual(got, default)


class Documents(unittest.TestCase):
    def test_the_guide_of_the_clients_counts_the_keys_the_contract_has(self):
        contract = json.loads((ROOT / "docs" / "settings-contract.json").read_text(encoding="utf-8"))
        guide = (ROOT / "docs" / "CLIENT_SYNC.md").read_text(encoding="utf-8")
        self.assertIn(f"({len(contract['settings'])} today)", guide)

    def test_the_documents_the_support_page_sends_to_exist(self):
        for path in re.findall(r"`(docs/[A-Za-z_]+\.md)`", (ROOT / "SUPPORT.md").read_text(encoding="utf-8")):
            self.assertTrue((ROOT / path).is_file(), path)


class Workflows(unittest.TestCase):
    def test_no_workflow_takes_the_latest_of_another_repository_of_the_suite(self):
        for flow in (ROOT / ".github" / "workflows").glob("*.yml"):
            text = flow.read_text(encoding="utf-8")
            self.assertIsNone(re.search(r"git clone [^\n]*github\.com/JuanenRac/EH3D-", text), flow.name)

    def test_the_binaries_are_tested_with_the_feature_they_are_built_with(self):
        text = (ROOT / ".github" / "workflows" / "release-binaries.yml").read_text(encoding="utf-8")
        self.assertIn("cargo test --all-targets --features serial", text)


class Scripts(unittest.TestCase):
    def test_no_script_needs_a_newer_python_than_the_one_of_the_computer(self):
        # Debian 12 has Python 3.11, where a quote inside the braces of an f-string with the same quote is a syntax error: the nightly copy would not run
        for script in sorted(DEPLOY.glob("*.py")):
            found = re.findall(r'f"[^"\n{}]*\{[^{}"\n]*\["', script.read_text(encoding="utf-8"))
            self.assertEqual(found, [], script.name)


class Install(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name) / "root"
        (self.root / "etc" / "apt" / "apt.conf.d").mkdir(parents=True)
        self.binary = Path(self.temp.name) / "eh3d-server"
        self.binary.write_bytes(b"program 1")
        spec = importlib.util.spec_from_file_location("eh3d_install", DEPLOY / "eh3d-install.py")
        self.module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.module)
        self.commands, self.said, self.running = [], [], False

    def runner(self, command):
        self.commands.append(command)
        if command[:2] == ["systemctl", "is-active"]:
            return self.running
        return True

    def installer(self):
        return self.module.Installer(root=self.root, runner=self.runner, say=self.said.append)

    def at(self, path):
        return self.root / path

    def test_one_command_puts_everything_and_a_second_one_changes_nothing(self):
        self.installer().install(self.binary)
        for name in self.module.UNITS:
            self.assertTrue(self.at(f"etc/systemd/system/{name}").is_file(), name)
        self.assertEqual(self.at("opt/eh3d-server/eh3d-server").read_bytes(), b"program 1")
        settings = self.at("etc/eh3d-server/server.cfg").read_text(encoding="utf-8")
        self.assertRegex(settings, r"(?m)^data_dir = /var/lib/eh3d-server$")
        self.assertRegex(settings, r"(?m)^updates_dir = /var/lib/eh3d-updates$")
        self.assertEqual(len(re.findall(r"(?m)^data_dir\s*=", settings)), 1)
        self.assertIn(["systemctl", "enable", "--now", "eh3d-backup.timer"], self.commands)
        updates = self.at(self.module.SECURITY_FILE).read_text(encoding="utf-8")
        self.assertIn('Automatic-Reboot "false"', updates)
        self.at("etc/eh3d-server/server.cfg").write_text("listen = 0.0.0.0:18200\n", encoding="utf-8")
        again = self.installer()
        again.install(self.binary)
        self.assertEqual(again.changed, [])
        self.assertEqual(self.at("etc/eh3d-server/server.cfg").read_text(encoding="utf-8"), "listen = 0.0.0.0:18200\n")

    def test_a_running_server_is_not_restarted(self):
        self.installer().install(self.binary)
        self.running = True
        self.commands.clear()
        self.binary.write_bytes(b"program 2")
        self.installer().install(self.binary, security_updates=False)
        self.assertEqual(self.at("opt/eh3d-server/eh3d-server").read_bytes(), b"program 2")
        self.assertFalse([c for c in self.commands if "restart" in c or "stop" in c])
        self.assertIn("not restarted", " ".join(self.said))

    def test_uninstalling_keeps_the_data_and_the_settings_and_installing_again_finds_them(self):
        self.installer().install(self.binary)
        self.at("var/lib/eh3d-server/users.json").write_text("mine", encoding="utf-8")
        self.installer().uninstall()
        self.assertFalse(self.at("opt/eh3d-server").exists())
        self.assertFalse(self.at("etc/systemd/system/eh3d-server.service").exists())
        self.assertFalse(self.at(self.module.SECURITY_FILE).exists())
        self.assertTrue(self.at("etc/eh3d-server/server.cfg").is_file())
        self.installer().install(self.binary)
        self.assertEqual(self.at("var/lib/eh3d-server/users.json").read_text(encoding="utf-8"), "mine")

    def test_the_firewall_is_only_turned_on_when_asked_and_ssh_is_allowed_first(self):
        self.installer().install(self.binary)
        self.assertFalse([c for c in self.commands if c[0] == "ufw"])
        self.assertFalse(self.module.wants_firewall(False, ask=lambda _: "", terminal=True))
        self.assertFalse(self.module.wants_firewall(False, ask=lambda _: "y", terminal=False))
        self.assertTrue(self.module.wants_firewall(False, ask=lambda _: " Yes ", terminal=True))
        self.commands.clear()
        self.installer().install(self.binary, firewall=True)
        firewall = [c for c in self.commands if c[0] == "ufw"]
        self.assertEqual(firewall[0], ["ufw", "allow", "22/tcp"])
        self.assertEqual(firewall[-1], ["ufw", "--force", "enable"])

    def test_without_the_program_nothing_is_touched(self):
        with self.assertRaises(OSError):
            self.installer().install(self.binary.with_name("missing"))
        self.assertEqual(self.commands, [])


class Caddy(unittest.TestCase):
    def test_the_proxy_points_at_the_port_the_server_listens_on_by_default(self):
        text = (DEPLOY / "Caddyfile.example").read_text(encoding="utf-8")
        # a fixed certificate of its own: never the short-lived one of Caddy's own authority
        self.assertNotRegex(text, r"(?m)^\s*tls internal")
        self.assertRegex(text, r"(?m)^\s*tls /etc/caddy/eh3d\.crt /etc/caddy/eh3d\.key$")
        self.assertRegex(text, r"(?m)^\s*default_sni cm5\.local$")
        self.assertRegex(text, r"reverse_proxy 127\.0\.0\.1:18200")
        config = (ROOT / "src" / "config.rs").read_text(encoding="utf-8")
        self.assertIn('"0.0.0.0:18200"', config)

    def test_the_guide_tells_the_server_to_listen_only_here(self):
        guide = (ROOT / "docs" / "DEPLOY.md").read_text(encoding="utf-8")
        self.assertRegex(guide, r"listen = 127\.0\.0\.1:18200")
        self.assertIn("login_ip_limit", guide)


@unittest.skipUnless(os.name == "posix" and shutil.which("openssl") and shutil.which("sh"), "needs a POSIX shell and openssl")
class Certificate(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.dir = Path(self.temp.name)
        (self.dir / "caddy").mkdir()
        (self.dir / "server").mkdir()

    def run_script(self, *names):
        env = dict(os.environ, EH3D_CADDY_DIR=str(self.dir / "caddy"), EH3D_SERVER_DIR=str(self.dir / "server"))
        return subprocess.run(["sh", str(DEPLOY / "eh3d-cert.sh"), *names], env=env, capture_output=True, text=True, timeout=60)

    def openssl(self, *args):
        return subprocess.run(["openssl", "x509", "-in", str(self.dir / "caddy" / "eh3d.crt"), "-noout", *args], capture_output=True, text=True, check=True, timeout=60).stdout

    def test_a_renewal_keeps_the_key_and_the_pin(self):
        first = self.run_script("cm5.local", "192.0.2.10")
        self.assertEqual(first.returncode, 0, first.stderr)
        key = (self.dir / "caddy" / "eh3d.key").read_bytes()
        serial = self.openssl("-serial")
        pin = re.search(r"eh3d-pin:(\S{44})", first.stdout).group(1)
        second = self.run_script("cm5.local", "192.0.2.10")
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertEqual((self.dir / "caddy" / "eh3d.key").read_bytes(), key)
        self.assertNotEqual(self.openssl("-serial"), serial)
        self.assertIn("eh3d-pin:" + pin, second.stdout)
        self.assertEqual((self.dir / "server" / "eh3d.crt").read_bytes(), (self.dir / "caddy" / "eh3d.crt").read_bytes())

    def test_the_certificate_is_for_a_server_for_825_days_and_names_what_was_given(self):
        done = self.run_script("cm5.local", "192.0.2.10")
        self.assertEqual(done.returncode, 0, done.stderr)
        text = self.openssl("-text")
        self.assertIn("CA:FALSE", text)
        self.assertIn("TLS Web Server Authentication", text)
        self.assertIn("DNS:cm5.local", text)
        self.assertIn("IP Address:192.0.2.10", text)
        dates = dict(line.split("=", 1) for line in self.openssl("-dates").splitlines())
        stamp = "%b %d %H:%M:%S %Y %Z"
        life = datetime.strptime(dates["notAfter"], stamp) - datetime.strptime(dates["notBefore"], stamp)
        self.assertEqual(life.days, 825)
        fingerprint = self.openssl("-fingerprint", "-sha256").strip().split("=", 1)[1].replace(":", "").lower()
        self.assertIn(fingerprint, done.stdout)

    def test_a_lost_key_is_not_replaced_by_itself_and_a_bad_name_is_refused(self):
        self.assertEqual(self.run_script("cm5.local").returncode, 0)
        (self.dir / "caddy" / "eh3d.key").unlink()
        self.assertNotEqual(self.run_script("cm5.local").returncode, 0)
        self.assertFalse((self.dir / "caddy" / "eh3d.key").exists())
        for bad in ("a b", "x\ny", "-days", ""):
            self.assertNotEqual(self.run_script(bad).returncode, 0, repr(bad))
        self.assertNotEqual(self.run_script().returncode, 0)


class AvahiService(unittest.TestCase):
    def test_the_file_for_avahi_publishes_the_service_the_server_announces(self):
        text = (DEPLOY / "eh3d-server.avahi.service").read_text(encoding="utf-8")
        self.assertIn("<type>_eh3d._tcp</type>", text)
        self.assertIn("<port>443</port>", text)
        self.assertIn("scheme=https", text)
        self.assertNotIn("18200", text)
        self.assertIn("path=/api/v1", text)
        mdns = (ROOT / "src" / "mdns.rs").read_text(encoding="utf-8")
        self.assertIn('"_eh3d", "_tcp", "local"', mdns)
        guide = (ROOT / "docs" / "DEPLOY.md").read_text(encoding="utf-8")
        self.assertIn("deploy/eh3d-server.avahi.service", guide)


if __name__ == "__main__":
    unittest.main()
