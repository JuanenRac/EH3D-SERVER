#!/usr/bin/env python3
# EH3D-SERVER - tools/laser_inputs_bench.py
# Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
# GPL-3.0-or-later - see LICENSE
"""A bench stand-in for the controller of a laser that has none yet: it sends the readings of the enclosure, the air assist and the focus to
`POST /api/v1/work/machines/{id}/laser/inputs` every few seconds, as the controller of the machine will do.

    EH3D_TOKEN=<token of an administrator> python -I tools/laser_inputs_bench.py --server http://127.0.0.1:18200 --machine laser1 \\
        --bench --enclosure closed --air on --focus focused [--every 1.0] [--count 0]

It is OFF by default and is not part of the server: it sends nothing without `--bench`, and each of the three readings must be given by the person
(there is no default that opens the beam). It is for a bench without a real machine behind the laser plugin; a real machine needs its own controller
reading its own pins, because only the pins say whether the lid is really closed. The server keeps the machine safe in any case: a reading that is late
counts as the enclosure open, the air off and the head not focused (`interlock_max_age_s`). Plain HTTP goes only to this computer or a private address.
The token is read from the environment (EH3D_TOKEN), never from the command line. Only the standard library is used.
"""
from __future__ import annotations

import argparse
import ipaddress
import json
import os
import sys
import time
import urllib.parse
import urllib.request

READINGS = {
    "enclosure": {"closed": True, "open": False},
    "air": {"on": True, "off": False},
    "focus": {"focused": True, "unfocused": False},
}


def private_or_local(host: str) -> bool:
    """Whether plain HTTP may go to `host`: this computer, a private or link-local address, or a name of the local network."""
    if host in ("localhost",) or host.endswith(".local"):
        return True
    try:
        address = ipaddress.ip_address(host.strip("[]"))
    except ValueError:
        return False
    return address.is_loopback or address.is_private or address.is_link_local


def body(enclosure: str, air: str, focus: str) -> dict:
    """The body of one reading; KeyError for a word that is not one of the readings."""
    return {
        "enclosure_closed": READINGS["enclosure"][enclosure],
        "air_assist_on": READINGS["air"][air],
        "focused": READINGS["focus"][focus],
    }


def target(server: str, machine: str) -> str:
    """The address of the route of the readings; ValueError for a server that plain HTTP may not reach or a machine id that is not plain."""
    parts = urllib.parse.urlsplit(server)
    if parts.scheme not in ("http", "https") or not parts.hostname:
        raise ValueError("the server is http(s)://host:port")
    if parts.scheme == "http" and not private_or_local(parts.hostname):
        raise ValueError("plain HTTP goes only to this computer or a private address: use https")
    if not machine or not all(c.isalnum() or c in "-_" for c in machine):
        raise ValueError("the machine id is letters, digits, - and _")
    return f"{server.rstrip('/')}/api/v1/work/machines/{machine}/laser/inputs"


def send(url: str, token: str, reading: dict, timeout: float = 5.0) -> int:
    request = urllib.request.Request(url, data=json.dumps(reading).encode("utf-8"), method="POST",
                                     headers={"Content-Type": "application/json", "Authorization": f"Bearer {token}"})
    with urllib.request.urlopen(request, timeout=timeout) as answer:   # noqa: S310 - the scheme is checked in target()
        return answer.status


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Bench stand-in for the readings of a laser (off by default).")
    parser.add_argument("--server", required=True)
    parser.add_argument("--machine", required=True)
    parser.add_argument("--bench", action="store_true", help="say that this is a bench without a real machine: without it nothing is sent")
    parser.add_argument("--enclosure", choices=sorted(READINGS["enclosure"]), required=True)
    parser.add_argument("--air", choices=sorted(READINGS["air"]), required=True)
    parser.add_argument("--focus", choices=sorted(READINGS["focus"]), required=True)
    parser.add_argument("--every", type=float, default=1.0, help="seconds between readings (0.2 to 30)")
    parser.add_argument("--count", type=int, default=0, help="how many readings to send (0: until stopped)")
    args = parser.parse_args(argv)
    if not args.bench:
        print("NOTHING SENT: this stand-in runs only with --bench (a bench without a real machine).", file=sys.stderr)
        return 2
    if not 0.2 <= args.every <= 30:
        print("--every is from 0.2 to 30 seconds", file=sys.stderr)
        return 2
    token = os.environ.get("EH3D_TOKEN", "")
    if not token:
        print("EH3D_TOKEN is not set (the token of an administrator)", file=sys.stderr)
        return 2
    try:
        url = target(args.server, args.machine)
    except ValueError as error:
        print(error, file=sys.stderr)
        return 2
    reading = body(args.enclosure, args.air, args.focus)
    print(f"BENCH: sending {reading} to {url} every {args.every} s")
    sent = 0
    while args.count == 0 or sent < args.count:
        try:
            status = send(url, token, reading)
        except OSError as error:
            print(f"not sent: {error}", file=sys.stderr)
            return 1
        sent += 1
        print(f"reading {sent}: HTTP {status}")
        if args.count and sent >= args.count:
            break
        time.sleep(args.every)
    return 0


if __name__ == "__main__":
    sys.exit(main())
