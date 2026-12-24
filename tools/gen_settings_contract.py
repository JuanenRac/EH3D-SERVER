#!/usr/bin/env python3
# =============================================================================
# EH3D-SERVER - tools/gen_settings_contract.py
# Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
# GPL-3.0-or-later - see LICENSE
# =============================================================================
"""Writes the contract of the settings of the server, `docs/settings-contract.json` (`eh3d.settings.contract/1`).

    python tools/gen_settings_contract.py            # writes docs/settings-contract.json
    python tools/gen_settings_contract.py --check    # exit 1 when the file is not what the code and the texts give
    python tools/gen_settings_contract.py --summary  # the number of settings by group

What a setting is (its type, its range, its default, whether it changes while the server runs, which route changes it) is READ FROM THE CODE: the
keys that `parse` of `src/config.rs` accepts with their ranges, the defaults of `ServerConfig::default()` and the lists of `src/policy.rs`. What a person
reads about it (group, risk, label, short help, in the eight languages) is in `tools/settings_contract_texts.py`. The check fails when
a key of the code has no texts, when the texts name a key the code does not have, when a language is missing, when `server.cfg.example` and the code
disagree on the keys or on the defaults, and when the file on disk is not the one these sources give. The server serves the same document at
`GET /api/v1/settings/contract` and the clients copy `docs/settings-contract.json` and run this check against it (see docs/CLIENT_SYNC.md).
Standard library only."""
from __future__ import annotations

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(Path(__file__).resolve().parent))
import machine_settings_texts as M  # noqa: E402
import settings_contract_texts as T  # noqa: E402

SCHEMA = "eh3d.settings.contract/1"
OUT = ROOT / "docs" / "settings-contract.json"
POLICY_PATH = "/api/v1/auth/policy"
VALUES_PATH = "/api/v1/settings/values"
UNITS = {"_mm_min": "mm/min", "_mm": "millimetres", "_um": "micrometres", "_s": "seconds", "_mb": "megabytes", "_kb": "kilobytes", "_gb": "gigabytes", "_hours": "hours", "_days": "days", "_lines": "lines", "_slots": "places", "_off_min": "minutes"}
# The light, read-only view for any login (viewer, operator, admin): no texts, no secret, no path. The limits are the constants of src/settings.rs (a test compares them).
READ_LIGHT = {
    "method": "GET", "path": "/api/v1/settings/values", "role": "viewer", "scope": None, "schema": "eh3d.settings.values/1",
    "answer": "settings: for each key `v` (the value in force), `origin` (`file` or `override`) and `editable` (the security page changes it); a key marked `secret` has `v` = secret_mark and `secret` true; a key whose format is `path` has `hidden` true and no `v`; `truncated` is true when a long text or list was cut. `contract_hash` is the SHA-256 of this document with LF line ends.",
    "cache": "ETag on every answer (the SHA-256 of its text, in quotes) and Cache-Control private, no-cache; If-None-Match with the tag is answered 304 with no body. A client that holds a copy of the contract asks for the whole of it again only when contract_hash changes.",
    "query": {"keys": "comma separated keys of this contract", "group": "the id of a group of this contract"},
    "errors": {"bad_request": "422: a key or a group the contract does not have, a query that does not decode, or one that is too long; the detail says which.", "unauthorized": "401: no valid login.", "forbidden": "403: never for a viewer, an operator or an administrator."},
    "secret_mark": "***",
    "limits": {"max_bytes": 16384, "max_text_chars": 120, "max_list_items": 16, "max_item_chars": 64, "max_query_bytes": 2048},
}
PATH_KEYS_FORMAT = {"listen": "address", "mdns_name": "name", "auth_extra_apps": "app-names"}


def read(name: str) -> str:
    return (ROOT / name).read_text(encoding="utf-8").replace("\r\n", "\n")


def parse_arms(config: str) -> dict[str, dict]:
    """The keys that `parse` accepts, with the type and the range each arm checks."""
    start = config.index("match key.as_str() {")
    end = config.index("other => return Err(at(", start)
    pieces = re.split(r'(?m)^\s{12}"([a-z0-9_]+)"\s*=>', config[start:end])
    found: dict[str, dict] = {}
    for key, body in zip(pieces[1::2], pieces[2::2]):
        number = re.search(r"number\(&key,\s*value,\s*([\d_]+),\s*([\d_]+)\)", body)
        if number:
            found[key] = {"type": "integer", "min": int(number.group(1).replace("_", "")), "max": int(number.group(2).replace("_", ""))}
        elif "flag(&key, value)" in body or '"true" | "yes"' in body:
            found[key] = {"type": "boolean"}
        elif "split(',')" in body:
            found[key] = {"type": "list", "format": PATH_KEYS_FORMAT.get(key, "text")}
        elif "PathBuf::from" in body:
            found[key] = {"type": "string", "format": "path"}
        else:
            entry = {"type": "string", "format": PATH_KEYS_FORMAT.get(key, "text")}
            length = re.search(r"count\(\) > (\d+)", body)
            if length:
                entry["max_length"] = int(length.group(1))
            found[key] = entry
    return found


def parse_defaults(config: str) -> dict[str, object]:
    block = config[config.index("impl Default for ServerConfig"):]
    block = block[:block.index("\n}\n")]
    out: dict[str, object] = {}
    for name, expr in re.findall(r"(?m)^\s+([a-z0-9_]+): (.+),$", block):
        if expr in ("true", "false"):
            out[name] = expr == "true"
        elif re.fullmatch(r"[\d_]+", expr):
            out[name] = int(expr.replace("_", ""))
        elif expr in ("None", "String::new()"):
            out[name] = ""
        elif expr == "Vec::new()":
            out[name] = []
        elif m := re.fullmatch(r'PathBuf::from\("([^"]*)"\)', expr):
            out[name] = m.group(1)
        elif m := re.fullmatch(r'"([^"]*)"\.parse\(\)\.expect\(.*\)', expr):
            out[name] = m.group(1)
        else:
            raise SystemExit(f"gen_settings_contract: cannot read the default of {name}: {expr}")
    return out


def rust_list(policy: str, name: str) -> list[str]:
    match = re.search(r"pub const " + name + r": &\[&str\] = &\[(.*?)\];", policy, re.S)
    if not match:
        raise SystemExit(f"gen_settings_contract: src/policy.rs has no {name}")
    return re.findall(r'"([a-z0-9_]+)"', match.group(1))


def example_values(text: str) -> tuple[set[str], dict[str, str]]:
    """The keys that server.cfg.example names (also in a commented line) and the values of the lines that are not commented."""
    keys = set(re.findall(r"(?m)^#?\s*([a-z0-9_]+) =", text))
    values = {k: v.strip() for k, v in re.findall(r"(?m)^([a-z0-9_]+) =(.*)$", text)}
    return keys, values


OBJECT_CODES = [
    ("PHOENIX-LASER-OBJ-TOO-LARGE", "the file of objects is larger than the limit or has more lines than allowed"),
    ("PHOENIX-LASER-OBJ-SYNTAX", "a line, a section or a list is not written as it should be"),
    ("PHOENIX-LASER-OBJ-BAD-ID", "the identity of an object is not valid"),
    ("PHOENIX-LASER-OBJ-BAD-KEY", "a key that an override does not have, or one given twice"),
    ("PHOENIX-LASER-OBJ-BAD-VALUE", "a value that is not a number, a mode or a name, or is out of its range"),
    ("PHOENIX-LASER-OBJ-DUPLICATE", "the same object is described twice"),
    ("PHOENIX-LASER-OBJ-TOO-MANY", "more overrides than max_overrides"),
    ("PHOENIX-LASER-OBJ-EMPTY", "an object that changes nothing"),
    ("PHOENIX-LASER-OBJ-UNKNOWN-ID", "no object of the drawing has that identity"),
    ("PHOENIX-LASER-OBJ-UNKNOWN-LAYER", "the layer an object is moved to is not one of the job"),
    ("PHOENIX-LASER-OBJ-POWER-ABOVE-LAYER", "the power is over the one of the layer (or of the machine)"),
    ("PHOENIX-LASER-OBJ-SPEED-BELOW-LAYER", "the speed is under the one of the layer"),
    ("PHOENIX-LASER-OBJ-SPEED-OVER-LIMIT", "the speed is over the limit of the machine"),
    ("PHOENIX-LASER-OBJ-PASSES-OVER-LIMIT", "the passes are more than the machine allows"),
    ("PHOENIX-LASER-OBJ-OVER-LIMIT", "the settings that result are not valid or are over a limit; never brought back to the limit"),
]


def build_objects(problems: list[str], langs: list[str]) -> dict:
    """The section `objects`: the settings of one object of a laser job, with the words, keys and codes of the contract of EH3D-PHOENIX-LASER.

    `write.mode` is as in `settings`: `any` (any value of the range) or `tighten_only`, with `stricter` saying which way is stricter (`lower`: a lower value; `higher`:
    a higher one; `reject`: the word that refuses). `bound` names what the value is held to: the layer of the object or the limit of the machine."""
    for key, (label, help_) in T.OBJECT_TEXTS.items():
        for what, value in (("label", label), ("help", help_)):
            if len(value) != 8 or not all(isinstance(v, str) and v.strip() for v in value):
                problems.append(f"objects.{key}: {what} needs eight texts ({', '.join(langs)})")

    def texts(key: str) -> dict:
        label, help_ = T.OBJECT_TEXTS[key]
        return {"label": dict(zip(langs, label)), "help": dict(zip(langs, help_))}

    object_keys = [
        {"key": "power", "kind": "number", "min_exclusive": 0, "max": 100, "unit": "percent", "default": None, "safety": True,
         "write": {"mode": "tighten_only", "stricter": "lower", "bound": {"max": ["layer.power_pct", "machine.max_power_pct"]}}, **texts("power")},
        {"key": "speed", "kind": "number", "min": 1, "max": 30000, "unit": "mm/min", "default": None, "safety": True,
         "write": {"mode": "tighten_only", "stricter": "higher", "bound": {"min": ["layer.speed"], "max": ["machine.max_speed"]}}, **texts("speed")},
        {"key": "passes", "kind": "whole", "min": 1, "max": 1000, "unit": None, "default": None, "safety": True,
         "write": {"mode": "any", "bound": {"max": ["machine.max_passes"]}}, **texts("passes")},
        {"key": "mode", "kind": "word", "values": ["cut", "engrave", "skip"], "unit": None, "default": None, "safety": False,
         "write": {"mode": "any"}, **texts("mode")},
        {"key": "layer", "kind": "text", "min_length": 1, "max_length": 64, "unit": None, "default": None, "safety": False,
         "write": {"mode": "any", "bound": {"in": ["job.layers"]}}, **texts("layer")},
    ]
    set_keys = [
        {"key": "on_excess", "kind": "word", "values": ["reject", "clamp"], "default": "reject", "safety": True,
         "write": {"mode": "tighten_only", "stricter": "reject", "bound": {"clamp_only_if": ["machine.over_limit = clamp"]}}, **texts("on_excess")},
        {"key": "max_overrides", "kind": "whole", "min": 1, "max": 1000, "default": 1000, "safety": True,
         "write": {"mode": "tighten_only", "stricter": "lower"}, **texts("max_overrides")},
    ]
    return {
        "schema": "eh3d.objects.contract/1",
        "source": "docs/objects-contract.md of EH3D-PHOENIX-LASER: the same words, keys and codes",
        "plugin": "laser",
        "routes": {
            "list": {"method": "POST", "path": "/api/v1/work/machines/{id}/laser/objects", "role": "operator", "scope": "jobs:prepare",
                     "body": "paths and operations of a vector job (or artifact_text)",
                     "answer": "objects (id, name, layer, strokes, length_mm), layers, limits, digest and count"},
            "check": {"method": "POST", "path": "/api/v1/work/machines/{id}/laser/objects/check", "role": "operator", "scope": "jobs:prepare",
                      "body": "the same job and overrides ([{id, power, speed, passes, mode, layer}]), on_excess, max_overrides and the digest of the list the overrides were made for",
                      "answer": "ok, applied, forwarded, overrides, notes (code, object, message), digest and digest_matches; a rule that fails is 422 bad_objects with the code first in the detail"},
        },
        "identity": {"max_chars": 70, "clean_max_chars": 64, "alphabet": "letters, figures, _ - . and ~", "repeat": "~2, ~3 after the identity, in the order of reading",
                     "path_members": ["id", "name", "part"]},
        "keys": object_keys,
        "set": set_keys,
        "codes": [code for code, _ in OBJECT_CODES],
        "codes_when": {code: when for code, when in OBJECT_CODES},
        "limits": {"file_bytes": 262144, "file_lines": 20000, "line_chars": 512, "overrides": 1000},
        "applies": "The server checks the overrides against the drawing, the layers of the job and the limits of the machine and says what is wrong; the route only checks (applied and forwarded are false). A vector job that carries overrides applies them when it is prepared, never with more power or less speed than the operation that works the object.",
    }


def build_bambu_write(problems: list[str], langs: list[str]) -> dict:
    """The section `bambu_write`: the orders a machine of the plugin bambu may be given, their switches and the words of their error codes."""
    for code, words in T.BAMBU_ORDER_TEXTS.items():
        if len(words) != 8 or not all(words):
            problems.append(f"bambu_write.{code}: needs eight texts")

    def order(path: str, group: str, scope: str, body: dict) -> dict:
        return {"method": "POST", "path": f"/api/v1/work/machines/{{id}}/bambu/{path}", "role": "operator", "scope": scope,
                "switches": ["bambu_write_enabled", group], "machine_settings": ["enabled", "write"], "body": {**body, "confirm": "true"}}

    return {
        "plugin": "bambu",
        "default": "off",
        "orders": [
            order("light", "bambu_write_light_fan_enabled", "jobs:start", {"mode": "on | off"}),
            order("fan", "bambu_write_light_fan_enabled", "jobs:start", {"percent": "whole, 0 to 100"}),
            order("temperature", "bambu_write_temperature_enabled", "jobs:start", {"heater": "nozzle | bed", "target_c": "whole, 0 to the ceiling", "seconds": "whole, 1 to the limit; optional"}),
            order("print", "bambu_write_print_enabled", "jobs:cancel", {"action": "pause | stop"}),
        ],
        "limits": {"nozzle_max_c": "bambu_write_nozzle_max_c", "bed_max_c": "bambu_write_bed_max_c", "heat_max_s": "bambu_write_heat_max_s",
                   "machine_settings": ["nozzle_max_c", "bed_max_c", "heat_max_s"], "rule": "the lowest wins; a client can only tighten"},
        "never": ["start a job", "resume", "move an axis", "extrude", "upload, read or delete a file", "a line of G-code of the client"],
        "codes": {code: dict(zip(langs, words)) for code, words in T.BAMBU_ORDER_TEXTS.items()},
        "evidence": "simulator",
    }


def plugin_keys(name: str) -> set[str]:
    """The keys of the settings of a plugin, read from its `SETTINGS_HELP` (the demonstration plugin names its only one in `capabilities`)."""
    source = read(f"src/{name}")
    if name == "plugins.rs":
        return set(re.findall(r'"settings": \{ "(\w+)":', source))
    block = re.search(r"const SETTINGS_HELP[^=]*=\s*&\[(.*?)\n\];", source, re.S)
    return set(re.findall(r'\(\s*"(\w+)"\s*,', block.group(1))) if block else set()


def record_fields() -> set[str]:
    """The fields of the record of a Bungard machine, apart from its id and its name."""
    block = re.search(r"pub struct MachineRecord \{(.*?)\n\}", read("src/machines.rs"), re.S)
    return set(re.findall(r"^    pub (\w+):", block.group(1), re.M)) - {"id", "name"} if block else set()


def build_bungard(problems: list[str], langs: list[str]) -> dict:
    """The fields of the Bungard machines (`/api/v1/machines`): to be read only, a client does not write them from this list."""
    real = record_fields()
    for key in sorted(real - set(M.BUNGARD)):
        problems.append(f"machine_settings.bungard.{key}: a field of the record that the contract does not list")
    for key in sorted(set(M.BUNGARD) - real):
        problems.append(f"machine_settings.bungard.{key}: not a field of the record")
    entries = []
    for key, spec in M.BUNGARD.items():
        label, help_ = M.BUNGARD_TEXTS.get(key, ([], []))
        for what, value in (("label", label), ("help", help_)):
            if len(value) != len(langs) or not all(v.strip() for v in value):
                problems.append(f"machine_settings.bungard.{key}: {what} needs eight texts ({', '.join(langs)})")
        entries.append({"key": key, "secret": False, **spec, "label": dict(zip(langs, label)), "help": dict(zip(langs, help_))})
    return {"plugin": "bungard", "title": dict(zip(langs, M.BUNGARD_TITLE)), "read_only": True,
            "read": {"method": "GET", "path": "/api/v1/machines", "role": "viewer", "scope": "machines:view"}, "settings": entries}


def build_machine_settings(problems: list[str], langs: list[str]) -> dict:
    """The section `machine_settings`: every setting a machine of a plugin has, with its type, range, default and texts. A client SHOWS them; it does not write them."""
    sources = {path.name for path in (ROOT / "src").glob("*.rs") if "const SETTINGS_HELP" in path.read_text(encoding="utf-8")}
    for name in sorted(sources - {file for file, _ in M.PLUGINS.values()}):
        problems.append(f"machine_settings: src/{name} has settings the contract does not list")
    used: set[str] = set()
    plugins = []
    for plugin, (file, keys) in sorted(M.PLUGINS.items()):
        real = plugin_keys(file)
        for key in sorted(real - set(keys)):
            problems.append(f"machine_settings.{plugin}.{key}: a setting of the code that the contract does not list")
        for key in sorted(set(keys) - real):
            problems.append(f"machine_settings.{plugin}.{key}: not a setting of the code")
        entries = []
        for key, spec in keys.items():
            used.add(key)
            label, help_ = M.TEXTS.get(key, ([], []))
            for what, value in (("label", label), ("help", help_)):
                if len(value) != len(langs) or not all(v.strip() for v in value):
                    problems.append(f"machine_settings.{key}: {what} needs eight texts ({', '.join(langs)})")
            entries.append({"key": key, "secret": False, **spec, "label": dict(zip(langs, label)), "help": dict(zip(langs, help_))})
        plugins.append({"plugin": plugin, "title": dict(zip(langs, M.PLUGIN_TITLES[plugin])), "settings": entries})
    for key in sorted(set(M.TEXTS) - used):
        problems.append(f"machine_settings.{key}: texts of a setting no plugin has")
    plugins.append(build_bungard(problems, langs))
    plugins.sort(key=lambda p: p["plugin"])
    return {
        "schema": "eh3d.machines.settings/1",
        "read": {"method": "GET", "path": "/api/v1/work/machines", "role": "viewer", "scope": "machines:view",
                 "values": "The settings of each machine are in its `settings`; a secret one is masked."},
        "write": {"method": "PUT", "path": "/api/v1/work/machines/{id}", "role": "admin", "scope": "machines:manage",
                  "client_rule": "A client shows these settings and does not loosen them: `stricter` says which way is stricter (`lower`, `higher`, or the value of a switch that is stricter)."},
        "plugins": plugins,
    }


def build() -> tuple[dict, list[str]]:
    problems: list[str] = []
    config, policy = read("src/config.rs"), read("src/policy.rs")
    arms, defaults = parse_arms(config), parse_defaults(config)
    hot, restart = rust_list(policy, "KEYS"), rust_list(policy, "RESTART_KEYS")
    writer = read("src/settings_write.rs")
    writable, file_only = rust_list(writer, "WRITABLE"), rust_list(writer, "FILE_ONLY")
    tighten = rust_list(writer, "TIGHTEN_ONLY")
    for key in sorted(arms):
        if (key in writable) + (key in tighten) + (key in file_only) + (key in hot) != 1:
            problems.append(f"{key}: must be in exactly one of WRITABLE, TIGHTEN_ONLY or FILE_ONLY of src/settings_write.rs or KEYS of src/policy.rs")
    texts = T.SETTINGS
    for key in sorted(set(arms) - set(texts)):
        problems.append(f"{key}: a key of src/config.rs with no entry in tools/settings_contract_texts.py")
    for key in sorted(set(texts) - set(arms)):
        problems.append(f"{key}: an entry of tools/settings_contract_texts.py that src/config.rs does not accept")
    for key in sorted(set(arms) - set(defaults)):
        problems.append(f"{key}: no default in ServerConfig::default()")
    for key in hot:
        if key not in arms:
            problems.append(f"{key}: in the KEYS of src/policy.rs but not a key of server.cfg")
    for key in restart:
        if key not in hot:
            problems.append(f"{key}: in RESTART_KEYS of src/policy.rs but not in KEYS")
    example_keys, example_set = example_values(read("server.cfg.example"))
    for key in sorted(set(arms) - example_keys):
        problems.append(f"{key}: not in server.cfg.example")
    for key in sorted(example_keys - set(arms)):
        problems.append(f"{key}: in server.cfg.example but not a key of src/config.rs")
    for key, shown in example_set.items():
        if key in defaults and arms.get(key, {}).get("type") in ("boolean", "integer", "string"):
            want = defaults[key]
            have: object = shown
            if isinstance(want, bool):
                have = shown.lower() == "true" if shown.lower() in ("true", "false") else shown
            elif isinstance(want, int):
                have = int(shown) if shown.isdigit() else shown
            if have != want:
                problems.append(f"{key}: server.cfg.example says {shown!r}, the default of the code is {want!r}")
    auth_doc = read("docs/AUTH.md")
    for key in hot:
        if f"`{key}`" not in auth_doc:
            problems.append(f"{key}: a switch that changes while the server runs but docs/AUTH.md does not name it")
    for group, labels in T.GROUPS.items():
        if len(labels) != 8 or not all(labels):
            problems.append(f"group {group}: needs eight texts")
    if len(T.TIGHTEN_MESSAGE) != 8 or not all(T.TIGHTEN_MESSAGE):
        problems.append("TIGHTEN_MESSAGE: needs eight texts")
    for text in T.TIGHTEN_MESSAGE:
        if not all(token in text for token in ("{key}", "{current}", "{wanted}")):
            problems.append("TIGHTEN_MESSAGE: every text names {key}, {current} and {wanted}")
    for name, table in (("APPLY_NOTES", T.APPLY_NOTES), ("RISK_NOTES", T.RISK_NOTES)):
        for kind, notes in table.items():
            if notes is not None and (len(notes) != 8 or not all(notes)):
                problems.append(f"{name}.{kind}: needs eight texts")
    langs = T.LANGUAGES
    settings = []
    for key, (group, risk, label, help_) in texts.items():
        if key not in arms:
            continue
        if group not in T.GROUPS:
            problems.append(f"{key}: unknown group {group}")
        if risk not in T.RISK_NOTES:
            problems.append(f"{key}: unknown risk {risk}")
        for what, value in (("label", label), ("help", help_)):
            if len(value) != 8 or not all(isinstance(v, str) and v.strip() for v in value):
                problems.append(f"{key}: {what} needs eight texts ({', '.join(langs)})")
        in_policy = key in hot
        apply = "restart" if (not in_policy or key in restart) else "now"
        in_tighten = key in tighten
        in_api = key in writable or in_tighten
        note_kind = "hot" if apply == "now" else ("restart_policy" if in_policy else (("restart_api_tighten" if in_tighten else "restart_api") if in_api else "restart_file"))
        risk_note = T.RISK_NOTES.get(risk)
        warning = {
            lang: T.APPLY_NOTES[note_kind][i] + (("" if lang in ("ja", "zh") else " ") + risk_note[i] if risk_note else "")
            for i, lang in enumerate(langs)
        }
        entry = {"key": key, "group": group, **arms[key], "default": defaults.get(key)}
        for suffix, unit in UNITS.items():
            if key.endswith(suffix) and arms[key]["type"] == "integer":
                entry["unit"] = unit
        entry.update({
            "apply": apply,
            "write": ({"via": "policy", "method": "PUT", "path": POLICY_PATH, "body": {"key": key, "value": "<value>", "confirm_weak": "<true when the new value is looser than recommended>"}}
                      if in_policy else ({"via": "api", "method": "PUT", "path": VALUES_PATH, "body": {"key": key, "value": "<value>"}, "file": "server.cfg",
                                                      "mode": "tighten_only" if in_tighten else "any", **({"stricter": "lower"} if in_tighten else {})}
                                         if in_api else {"via": "file", "method": None, "path": None, "file": "server.cfg"})),
            "role": "admin" if in_policy or in_api else None,
            "scope": "admin:policy" if in_policy or in_api else None,
            "confirm_when_looser": in_policy,
            "secret": key in T.SECRET_KEYS,
            "risk": risk,
            "label": dict(zip(langs, label)),
            "help": dict(zip(langs, help_)),
            "warning": warning,
        })
        settings.append(entry)
    doc = {
        "schema": SCHEMA,
        "languages": langs,
        "read": {"method": "GET", "path": "/api/v1/settings/contract", "role": "admin", "scope": "admin:policy",
                 "values": "The answer adds `values` (the value in force of each key; a secret key has no value) to this document."},
        "read_light": READ_LIGHT,
        "write": {
            "policy": {"method": "PUT", "path": POLICY_PATH, "role": "admin", "scope": "admin:policy",
                       "body": {"key": "string", "value": "boolean | integer", "confirm_weak": "boolean, default false"},
                       "applies": "At once, except the keys with apply = restart, which are kept at once and read when the server starts; the answer lists them in `restart_required`.",
                       "errors": {"bad_policy": "422: the key is not one the policy changes, or the value does not fit its type or range; the detail names the key.",
                                  "weak_confirm_required": "409: the new value is looser than recommended; send confirm_weak: true.",
                                  "forbidden": "403: the caller is not an administrator.", "forbidden_scope": "403: the token does not carry admin:policy."},
                       "audit": "policy_change: who, the key, the old and the new value (a secret key is written as ***)."},
            "api": {"method": "PUT", "path": VALUES_PATH, "role": "admin", "scope": "admin:policy", "file": "server.cfg",
                    "body": {"key": "string", "value": "boolean | integer"},
                    "applies": "The line of server.cfg is written at once, with its comments kept; the server reads it when it starts again. The answer says restart_required, and GET /api/v1/settings/contract lists what waits in pending_restart.",
                    "switch": "settings_write of server.cfg (on by default).",
                    "errors": {"bad_setting": "422: not a setting, or the value does not fit its type or range.",
                               "setting_not_stricter": "422: a limit with write.mode = tighten_only and the value asked is higher than the one in force (the lower of the file and the running server); the sentence in the eight languages is in write.api.tighten.message.",
                               "setting_not_writable": "422: a setting that only server.cfg or the security page changes.",
                               "settings_write_off": "501: the route is off.", "settings_file": "409: the file cannot be read, does not read as it stands, or cannot be written.",
                               "forbidden": "403: the caller is not an administrator.", "forbidden_scope": "403: the token does not carry admin:policy."},
                    "tighten": {"stricter": "lower", "accepts": "A key with write.mode = tighten_only takes a value that is not higher than the value in force: the lower of what server.cfg says and what the server runs with. Raising a limit is done in server.cfg.",
                                "code": "setting_not_stricter", "message": dict(zip(langs, T.TIGHTEN_MESSAGE)),
                                "placeholders": ["{key}", "{current}", "{wanted}"]},
                    "audit": "setting_change: who, the key, the old and the new value; setting_refused: who, the key, the value in force and the value asked, when a limit is not made stricter."},
            "file": {"method": None, "file": "server.cfg",
                     "applies": "After the server restarts. These keys cannot be changed through the API; the contract lists them so that a client shows them and says where they are set."},
        },
        "groups": [{"id": group, "label": dict(zip(langs, labels))} for group, labels in T.GROUPS.items() if any(v[0] == group for v in texts.values())],
        "settings": settings,
        "objects": build_objects(problems, langs),
        "bambu_write": build_bambu_write(problems, langs),
        "machine_settings": build_machine_settings(problems, langs),
    }
    return doc, problems


def render(doc: dict) -> str:
    return json.dumps(doc, ensure_ascii=False, indent=2) + "\n"


def main(argv: list[str]) -> int:
    if "--help" in argv or "-h" in argv:
        print(__doc__)
        return 0
    doc, problems = build()
    if "--summary" in argv:
        counts: dict[str, int] = {}
        for item in doc["settings"]:
            counts[item["group"]] = counts.get(item["group"], 0) + 1
        for group, n in counts.items():
            print(f"{group}: {n}")
        policy = sum(1 for i in doc["settings"] if i["write"]["via"] == "policy")
        print(f"total: {len(doc['settings'])} (policy {policy}, file {len(doc['settings']) - policy})")
        return 0
    if problems:
        print("SETTINGS_CONTRACT=FAIL")
        for line in problems:
            print("  " + line)
        return 1
    text = render(doc)
    if "--check" in argv:
        have = OUT.read_text(encoding="utf-8").replace("\r\n", "\n") if OUT.exists() else ""
        if have != text:
            print("SETTINGS_CONTRACT=FAIL")
            print("  docs/settings-contract.json is not what the code and tools/settings_contract_texts.py give: run python tools/gen_settings_contract.py")
            return 1
        print(f"SETTINGS_CONTRACT=PASS ({len(doc['settings'])} settings, {len(doc['languages'])} languages)")
        return 0
    OUT.write_text(text, encoding="utf-8", newline="\n")
    print(f"wrote {OUT.relative_to(ROOT)} ({len(doc['settings'])} settings)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
