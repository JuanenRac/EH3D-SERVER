# =============================================================================
# EH3D-SERVER - tests/test_backup.py
# Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
# GPL-3.0-or-later - see LICENSE
# =============================================================================
# EH3D-SERVER - tests/test_backup.py: the backup of the data folder (deploy/eh3d-backup.py).    python -I tests/test_backup.py
import importlib.util
import os
import shutil
import stat
import tarfile
import tempfile
import unittest
from pathlib import Path

SPEC = importlib.util.spec_from_file_location("eh3d_backup", Path(__file__).resolve().parent.parent / "deploy" / "eh3d-backup.py")
B = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(B)


class Backup(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.source = self.root / "data"
        (self.source / "requests").mkdir(parents=True)
        (self.source / "users.json").write_text('{"users": []}')
        (self.source / "requests" / "j1.json").write_text("{}")
        (self.source / "jobs.json.tmp").write_text("half")
        self.dest = self.root / "copies"
        self.dest.mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def test_the_copy_holds_the_data_and_leaves_out_the_files_being_written(self):
        made = B.make_backup(self.source, self.dest)
        self.assertTrue(B.NAME.match(made.name))
        with tarfile.open(made) as tar:
            names = sorted(tar.getnames())
        self.assertIn("data/users.json", names)
        self.assertIn("data/requests/j1.json", names)
        self.assertNotIn("data/jobs.json.tmp", names)
        self.assertEqual([p.name for p in self.dest.iterdir()], [made.name], "no .part is left")

    @unittest.skipIf(os.name == "nt", "file modes are those of POSIX")
    def test_the_copy_is_readable_by_its_owner_only(self):
        made = B.make_backup(self.source, self.dest)
        self.assertEqual(stat.S_IMODE(made.stat().st_mode), 0o600)

    def test_a_file_removed_while_the_copy_is_made_does_not_cost_the_copy(self):
        real = tarfile.TarFile.gettarinfo

        def gone(tar, name=None, arcname=None, fileobj=None):
            info = real(tar, name, arcname, fileobj)
            if arcname == "data/requests/j1.json":
                os.remove(name)
            return info

        tarfile.TarFile.gettarinfo = gone
        try:
            made = B.make_backup(self.source, self.dest)
        finally:
            tarfile.TarFile.gettarinfo = real
        with tarfile.open(made) as tar:
            names = tar.getnames()
        self.assertIn("data/users.json", names)
        self.assertNotIn("data/requests/j1.json", names)

    def test_two_runs_in_the_same_second_do_not_overwrite_each_other(self):
        first = B.make_backup(self.source, self.dest, now=1_000_000)
        second = B.make_backup(self.source, self.dest, now=1_000_000)
        self.assertNotEqual(first, second)
        self.assertTrue(first.exists() and second.exists())

    def test_only_the_newest_copies_are_kept_and_other_files_are_left_alone(self):
        (self.dest / "notes.txt").write_text("mine")
        for i in range(5):
            B.make_backup(self.source, self.dest, now=1_000_000 + i * 100)
        removed = B.prune(self.dest, 3)
        self.assertEqual(len(removed), 2)
        left = sorted(p.name for p in self.dest.iterdir() if B.NAME.match(p.name))
        self.assertEqual(len(left), 3)
        self.assertEqual(removed, sorted(removed))
        self.assertTrue(all(r < left[0] for r in removed), "the oldest go")
        self.assertTrue((self.dest / "notes.txt").exists())

    def test_a_missing_folder_is_an_error_and_leaves_nothing(self):
        with self.assertRaises(FileNotFoundError):
            B.make_backup(self.root / "nowhere", self.dest)
        with self.assertRaises(FileNotFoundError):
            B.make_backup(self.source, self.root / "nowhere")
        self.assertEqual(list(self.dest.iterdir()), [])

    def test_a_restore_puts_the_copy_in_place_and_moves_the_data_there_was_aside(self):
        made = B.make_backup(self.source, self.dest)
        (self.source / "users.json").write_text("changed since")
        (self.source / "new.json").write_text("{}")
        aside = B.restore(self.source, made)
        self.assertEqual((self.source / "users.json").read_text(), '{"users": []}')
        self.assertEqual((self.source / "requests" / "j1.json").read_text(), "{}")
        self.assertFalse((self.source / "new.json").exists())
        self.assertEqual((aside / "users.json").read_text(), "changed since")
        # onto a computer with no data folder yet
        other = self.root / "elsewhere"
        self.assertIsNone(B.restore(other, made))
        self.assertTrue((other / "users.json").is_file())

    def test_a_copy_that_is_cut_or_reaches_outside_changes_nothing(self):
        made = B.make_backup(self.source, self.dest)
        cut = self.root / "cut.tar.gz"
        cut.write_bytes(made.read_bytes()[:-20])
        outside = self.root / "outside.tar.gz"
        with tarfile.open(outside, "w:gz") as tar:
            tar.add(self.source / "users.json", arcname="data/../escaped.json")
        for bad in (cut, outside):
            with self.assertRaises((ValueError, OSError, EOFError, tarfile.TarError), msg=bad.name):
                B.restore(self.source, bad)
            self.assertEqual((self.source / "users.json").read_text(), '{"users": []}')
            self.assertEqual(sorted(p.name for p in self.root.iterdir() if p.name.startswith("data")), ["data"])
        self.assertFalse((self.root / "escaped.json").exists())

    def test_a_restore_is_not_done_without_saying_the_server_is_stopped(self):
        made = B.make_backup(self.source, self.dest)
        cfg = self.root / "backup.cfg"
        cfg.write_text(f"source = {self.source}\ndest = {self.dest}\n")
        (self.source / "users.json").write_text("changed since")
        self.assertEqual(B.main(["--config", str(cfg), "--restore", str(made)]), 1)
        self.assertEqual((self.source / "users.json").read_text(), "changed since")
        self.assertEqual(B.main(["--config", str(cfg), "--restore", str(made), "--server-stopped"]), 0)
        self.assertEqual((self.source / "users.json").read_text(), '{"users": []}')

    def test_with_a_passphrase_no_copy_in_clear_is_left_and_a_restore_opens_it(self):
        secret = self.root / "passphrase"
        secret.write_text("a long passphrase of the workshop\n")

        def seal(passphrase_file, source, target, decrypt=False):
            data = source.read_bytes()
            target.write_bytes(bytes(b ^ 0x5A for b in data))

        real, B.gpg = B.gpg, seal
        try:
            made = B.make_backup(self.source, self.dest, passphrase_file=secret)
            self.assertTrue(made.name.endswith(".tar.gz.gpg") and B.NAME.match(made.name))
            self.assertEqual([p.name for p in self.dest.iterdir()], [made.name], "no copy in clear is left")
            with self.assertRaises(ValueError):
                B.restore(self.source, made)
            (self.source / "users.json").write_text("changed since")
            B.restore(self.source, made, passphrase_file=secret)
        finally:
            B.gpg = real
        self.assertEqual((self.source / "users.json").read_text(), '{"users": []}')

    def test_a_copy_that_cannot_be_encrypted_is_not_kept_in_clear(self):
        with self.assertRaises(ValueError):
            B.make_backup(self.source, self.dest, passphrase_file=self.root / "missing")
        self.assertEqual(list(self.dest.iterdir()), [])

    @unittest.skipUnless(os.name == "posix" and shutil.which("gpg"), "needs gpg on a POSIX system")
    def test_gpg_encrypts_the_copy_and_only_the_passphrase_opens_it(self):
        secret = self.root / "passphrase"
        secret.write_text("a long passphrase of the workshop\n")
        made = B.make_backup(self.source, self.dest, passphrase_file=secret)
        with self.assertRaises(tarfile.ReadError):
            tarfile.open(made)
        wrong = self.root / "wrong"
        wrong.write_text("another passphrase\n")
        with self.assertRaises(OSError):
            B.restore(self.source, made, passphrase_file=wrong)
        B.restore(self.source, made, passphrase_file=secret)
        self.assertEqual((self.source / "users.json").read_text(), '{"users": []}')

    def test_the_settings_are_read_and_mistakes_are_errors(self):
        cfg = self.root / "backup.cfg"
        cfg.write_text("# a comment\nsource = /a\ndest = /b\nkeep = 3\n")
        got = B.read_config(cfg)
        self.assertEqual((got["source"], got["dest"], got["keep"]), (Path("/a"), Path("/b"), 3))
        self.assertEqual(B.read_config(None)["keep"], 14)
        for bad in ("keep = 0", "keep = many", "keep = 99999", "colour = red", "just words", "dest ="):
            cfg.write_text(bad + "\n")
            with self.assertRaises(ValueError, msg=bad):
                B.read_config(cfg)

    def test_main_makes_a_copy_and_prunes_and_reports_errors_with_a_status(self):
        cfg = self.root / "backup.cfg"
        cfg.write_text(f"source = {self.source}\ndest = {self.dest}\nkeep = 1\n")
        self.assertEqual(B.main(["--config", str(cfg)]), 0)
        self.assertEqual(B.main(["--config", str(cfg), "--dry-run"]), 0)
        cfg.write_text(f"source = {self.root / 'nowhere'}\ndest = {self.dest}\n")
        self.assertEqual(B.main(["--config", str(cfg)]), 1)


if __name__ == "__main__":
    unittest.main()
