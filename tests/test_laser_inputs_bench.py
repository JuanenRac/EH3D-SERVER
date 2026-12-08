# EH3D-SERVER - tests/test_laser_inputs_bench.py
# Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
# GPL-3.0-or-later - see LICENSE
"""The bench stand-in of the readings of a laser: off without --bench, every reading given by the person, plain HTTP only to private addresses,
and what it sends is the body the server asks for (against a small local HTTP server)."""
import json
import os
import sys
import threading
import unittest
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "tools"))
import laser_inputs_bench as bench  # noqa: E402


class Recorder(BaseHTTPRequestHandler):
    seen: list = []

    def do_POST(self):  # noqa: N802 - the name http.server asks for
        length = int(self.headers.get("Content-Length", "0"))
        Recorder.seen.append((self.path, self.headers.get("Authorization"), json.loads(self.rfile.read(length))))
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(b"{}")

    def log_message(self, *_args):
        pass


class BenchTests(unittest.TestCase):
    def test_nothing_is_sent_without_the_bench_flag_or_the_token(self):
        args = ["--server", "http://127.0.0.1:1", "--machine", "l1", "--enclosure", "closed", "--air", "on", "--focus", "focused"]
        self.assertEqual(bench.main(args), 2)
        old = os.environ.pop("EH3D_TOKEN", None)
        try:
            self.assertEqual(bench.main([*args, "--bench"]), 2)
        finally:
            if old is not None:
                os.environ["EH3D_TOKEN"] = old

    def test_the_readings_are_the_ones_given_and_named_as_the_server_asks(self):
        self.assertEqual(bench.body("closed", "on", "focused"), {"enclosure_closed": True, "air_assist_on": True, "focused": True})
        self.assertEqual(bench.body("open", "off", "unfocused"), {"enclosure_closed": False, "air_assist_on": False, "focused": False})
        with self.assertRaises(KeyError):
            bench.body("ajar", "on", "focused")

    def test_plain_http_goes_only_to_this_computer_or_a_private_address(self):
        self.assertTrue(bench.target("http://192.168.1.5:18200", "l1").endswith("/api/v1/work/machines/l1/laser/inputs"))
        self.assertTrue(bench.target("http://127.0.0.1:18200/", "l1").startswith("http://127.0.0.1:18200/api/"))
        self.assertTrue(bench.target("https://server.example.com", "l1").startswith("https://"))
        for bad in ("http://server.example.com", "ftp://10.0.0.1", "http://8.8.8.8"):
            with self.assertRaises(ValueError):
                bench.target(bad, "l1")
        with self.assertRaises(ValueError):
            bench.target("http://127.0.0.1", "../users")

    def test_it_posts_the_reading_with_the_token(self):
        server = HTTPServer(("127.0.0.1", 0), Recorder)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        Recorder.seen.clear()
        os.environ["EH3D_TOKEN"] = "test-token"
        try:
            code = bench.main(["--server", f"http://127.0.0.1:{server.server_port}", "--machine", "laser1", "--bench",
                               "--enclosure", "closed", "--air", "off", "--focus", "focused", "--count", "2", "--every", "0.2"])
        finally:
            del os.environ["EH3D_TOKEN"]
            server.shutdown()
        self.assertEqual(code, 0)
        self.assertEqual(len(Recorder.seen), 2)
        path, auth, sent = Recorder.seen[0]
        self.assertEqual(path, "/api/v1/work/machines/laser1/laser/inputs")
        self.assertEqual(auth, "Bearer test-token")
        self.assertEqual(sent, {"enclosure_closed": True, "air_assist_on": False, "focused": True})


if __name__ == "__main__":
    unittest.main()
