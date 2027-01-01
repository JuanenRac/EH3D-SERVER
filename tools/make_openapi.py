#!/usr/bin/env python3
# =============================================================================
# EH3D-SERVER - tools/make_openapi.py
# Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
# GPL-3.0-or-later - see LICENSE
# =============================================================================
"""Writes the contract of the REST interface from the table below (no third-party package needed).

    python tools/make_openapi.py            # writes docs/openapi.json, docs/openapi.yaml and docs/ROUTES.md
    python tools/make_openapi.py --check    # exit 1 when one of the three files is not what the table gives

The table (OPERATIONS) is the one place where a route is described: its tag, who may call it (role and scope), what it takes and gives, and the
error codes it can answer with. The codes come from docs/error-codes.json (their status too), so a code that is not in the catalog stops the
build. `docs/openapi.json` is the document the tests read; `docs/openapi.yaml` is the same document in YAML for people and for the tools that
want YAML; `docs/ROUTES.md` is the table route / method / auth / description. `tools/check_openapi.py` and `tests/openapi.rs` compare the
document with the routes the router registers in `src/`.
"""
from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PREFIX = "/api/v1"

# ---------------------------------------------------------------------------------------------------------------------------------------
# Reusable pieces

def ref(name: str) -> dict:
    return {"$ref": f"#/components/schemas/{name}"}


def obj(props: dict, required: list[str] | None = None, extra: bool = False, description: str = "") -> dict:
    out: dict = {"type": "object", "properties": props}
    if required:
        out["required"] = required
    if not extra:
        out["additionalProperties"] = False
    if description:
        out["description"] = description
    return out


S = {"type": "string"}
I = {"type": "integer"}
N = {"type": "number"}
B = {"type": "boolean"}


def s(description: str = "", **more) -> dict:
    return {"type": "string", **({"description": description} if description else {}), **more}


def arr(item: dict, **more) -> dict:
    return {"type": "array", "items": item, **more}


def nullable(schema: dict) -> dict:
    return {"oneOf": [schema, {"type": "null"}]}


NUMBER_PAIR = arr(N, minItems=2, maxItems=2)

# who does an action on an account types the password of the login again (and the code of the second step)
PROOF = {"account_password": {"type": "string", "writeOnly": True, "description": "The password of the login, typed again (a person)."},
         "code": {"type": "string", "description": "The code of the second step or a recovery code, for a person who has it on."}}
PROOF_ERRORS = ("account_password_required", "account_code_required", "wrong_password", "totp_invalid", "totp_used", "throttled", "forbidden")
PROOF_DESC = ("A person types the password of the login again (`account_password`, and `code` with the second step on). A token of a program is refused "
              "(`403 forbidden`) unless the switch `tokens_manage_accounts` is on.")

SCHEMAS: dict[str, dict] = {
    "ErrorBody": obj({"error": s("A code of the catalog (docs/error-codes.json)."), "detail": s("Words for a person; may be empty."),
                      "certificate_shown": s("Only with `node_certificate_unconfirmed` and `node_certificate_changed`: the SHA-256 fingerprint the node shows.")}, ["error", "detail"],
                     description="Every refusal has this shape, with the status that fits the code."),
    "Ok": obj({"ok": {"type": "boolean", "const": True}}, ["ok"]),
    "OpenApiDocument": {"type": "object", "additionalProperties": True, "description": "The OpenAPI 3.1 document of the interface, the same as `docs/openapi.json` of the repository."},
    "Role": {"type": "string", "enum": ["viewer", "operator", "admin"]},
    "Health": obj({
        "name": s(), "version": s("The version of the server."), "api_revision": I, "status": {"type": "string", "enum": ["ok", "degraded"]},
        "uptime_s": I, "storage": obj({"writable": B}), "recovered_locks": I,
        "features": obj({k: B for k in ["serial", "studio", "updates", "url_token", "local_until_setup", "trust_forwarded_for", "exit_on_panic", "persist_sessions"]}),
    }, ["name", "version", "api_revision", "status"], description="`uptime_s`, `storage`, `recovered_locks` and `features` come only with a valid token."),
    "SetupState": obj({"needed": B}, ["needed"]),
    "SetupRequest": obj({"code": s("The set-up code the server prints on its console."), "name": s(), "password": s(minLength=8, maxLength=128)}, ["code", "name", "password"]),
    "LoginRequest": obj({"name": s(), "password": s(), "code": s("The code of the authenticator app or a recovery code, for a person with the second step on.")}, ["name", "password"]),
    "LoginResponse": obj({"token": s(), "name": s(), "role": ref("Role"), "expires_s": I}, ["token", "name", "role", "expires_s"]),
    "Session": obj({"name": s(), "role": ref("Role"), "is_token": B}, ["name", "role", "is_token"]),
    "PasswordChange": obj({"old": s(), "new": s(minLength=8, maxLength=128), "code": s("The code of the second step or a recovery code, for a person who has it on.")}, ["old", "new"]),
    "User": obj({"name": s(), "role": ref("Role"), "disabled": B, "totp": {"type": "boolean", "description": "True when the person signs in with a second step."}}, ["name", "role", "disabled"]),
    "NewUser": obj({"name": s("Letters, digits, `.`, `_` and `-`, up to 32.", maxLength=32), "role": ref("Role"), "password": s(minLength=8, maxLength=128), **PROOF},
                   ["name", "role", "password"]),
    "UserChange": obj({"role": ref("Role"), "password": s(minLength=8, maxLength=128), "disabled": B, **PROOF}),
    "AccountProof": obj(dict(PROOF)),
    "Token": obj({
        "id": s(), "name": s(), "role": ref("Role"), "created": I, "last_used": nullable(I), "expires": nullable(I),
        "template": nullable(s()), "scopes": nullable(arr(S)),
    }, ["id", "name", "role", "created"], extra=True, description="Seconds since 1970 for `created`, `last_used` and `expires`; the secret is never listed."),
    "NewToken": obj({
        "name": s(), "role": ref("Role"), "days": {"type": "integer", "minimum": 1, "maximum": 3650},
        "template": {"type": "string", "enum": ["phoenix", "cam", "client", "custom"]},
        "scopes": arr(S, description="Scopes that narrow the role, see the scopes table of docs/API.md."),
        **PROOF,
    }, ["name", "role"]),
    "TokenSecret": obj({"id": s(), "token": s("Shown this once.")}, ["id", "token"]),
    "Connection": obj({
        "kind": {"type": "string", "enum": ["node", "demo", "grbl"]}, "address": s("host:port of the node."),
        "token": s("The node's access token; never shown by the API (`token_set` instead), and empty on an update keeps the stored one."),
        "token_set": B, "port": s("Serial port of a GRBL controller."), "baud": {"type": "integer", "minimum": 1200, "maximum": 2000000},
    }, ["kind"]),
    "Machine": obj({
        "id": s("Lowercase letters, digits and hyphens, up to 32."), "name": s(), "model": s(), "station": s("The bench, room or workshop; empty when none."),
        "connection": ref("Connection"), "dcf": s("The text of DRILLPRO.DCF."), "rcf": s("The text of ROUTEPRO.RCF."),
        "cfg": s("The tuning text of the machine; keys that hold secrets are shown empty."),
        "spindle": s(), "spindle_guard": s(), "spindle_original": {"type": "object"}, "spindle_vfd": {"type": "object"}, "allow_dollar": B, "tool_head": s(),
        "keepouts": arr(s("`name x0 y0 z0 x1 y1 z1`, in mm of the machine.")), "keepout_margin_mm": {"type": "number", "minimum": 0, "maximum": 100},
    }, ["id", "name", "connection"], extra=True),
    "FleetJob": obj({"id": s(), "percent": N, "items_done": I, "items_total": I, "pause": nullable({"type": "object"}), "tool": nullable(I)}, extra=True),
    "Fleet": obj({
        "stations": arr(obj({"id": s(), "machines": arr(S)}, ["id", "machines"])),
        "machines": arr(obj({
            "id": s(), "name": s(), "model": s(), "station": s(), "connection": ref("Connection"),
            "state": {"type": "string", "enum": ["idle", "busy", "waiting"]}, "job": nullable(ref("FleetJob")), "ready": I,
        }, ["id", "state"], extra=True)),
        "summary": {"type": "object", "additionalProperties": True},
        "pnp_nodes": {"type": "object", "additionalProperties": True,
                      "description": "Present only while the switch `pnp_nodes_enabled` is on: how many nodes of the pick-and-place machines there are (`registered`), how many are ready (`ready`, `not_ready`) and the count of each health (`by_health`)."},
    }, ["stations", "machines", "summary"]),
    "DrillTool": obj({"number": I, "extra_stroke_mm": N, "feed_mm_min": N, "spindle_rpm": N}, ["number"], extra=True),
    "RouteTool": obj({"number": I, "depth_mm": N, "iterations": I, "feed_xy_mm_min": N, "feed_z_mm_min": N, "spindle_rpm": N}, ["number"], extra=True),
    "RackSlot": obj({"tool": {"type": "integer", "minimum": 0, "maximum": 255}, "place": {"type": "integer", "minimum": 1}}, ["tool", "place"],
                    description="The place of the rack one tool of the job is in."),
    "JobRackV2": obj({
        "first": {"type": "integer", "minimum": 0, "default": 0, "description": "How many places of the rack the tools of the jobs before this one take (0 for the first job of the load)."},
        "carry_in": {"type": "boolean", "default": False, "description": "The chuck comes holding the last tool of the job before: the first change takes it to its place and picks the first tool of this job."},
        "carry_out": {"type": "boolean", "default": False, "description": "This job leaves its last tool in the chuck for the next one."},
        "slots": arr(ref("RackSlot"), description="The place of each tool of this job; a tool that is not listed is taken from the place the order of the job gives it."),
        "carry_slot": {"type": "integer", "minimum": 1, "description": "With `carry_in`, the place of the tool the chuck comes holding."},
    }, extra=True, description="The chaining of the tool changer of a request of the second version. Every field is optional; a field this server does not know is left out and named in a warning. See docs/ATC_CHAIN.md."),
    "DrillRequest": obj({
        "kind": {"type": "string", "const": "drill"}, "name": s(), "board_mm": {"type": "number", "minimum": 0, "maximum": 50},
        "tools": arr(ref("DrillTool")), "holes": arr(obj({"tool": I, "x_mm": N, "y_mm": N}, ["tool", "x_mm", "y_mm"])),
        "files": obj({"ncd": s(), "dtd": s()}), "sorting": {"type": "string", "enum": ["none", "x", "y", "special"]},
        "skip": I, "skip_tools": arr(I),
        "request_version": {"type": "integer", "minimum": 1, "description": "`2` when `rack` is present; absent in the requests of the first version."},
        "rack": ref("JobRackV2"),
    }, ["kind"], description="The holes or the files, not both (`both_sources`)."),
    "RouteRequest": obj({
        "kind": {"type": "string", "const": "route"}, "name": s(), "tools": arr(ref("RouteTool")),
        "paths": arr(obj({"pen": I, "points_mm": arr(NUMBER_PAIR)}, ["pen", "points_mm"])),
        "files": obj({"plt": s(), "rtd": s()}), "skip": I, "skip_tools": arr(I),
        "compensate_paths": {"type": "boolean", "description": "The `paths` are the lines drawn, so a machine that declares its cutter (`cutter_mm`) moves them by its radius as it does with a plot file. Off by default: `paths` are the way of the centre of the cutter."},
        "request_version": {"type": "integer", "minimum": 1, "description": "`2` when `rack` is present; absent in the requests of the first version."},
        "rack": ref("JobRackV2"),
    }, ["kind"], description="The paths or the files, not both (`both_sources`)."),
    "GcodeRequest": obj({
        "kind": {"type": "string", "const": "gcode"}, "name": s(), "gcode": s("The text of the program; at most a million lines."),
        "skip": I, "restore_outputs": B,
        "keepouts": {"type": "array", "maxItems": 100, "items": s("`name x0 y0 z0 x1 y1 z1`, in mm of the machine."),
                     "description": "Places where the tool must not go, besides the ones of the machine; they never replace them."},
        "keepout_margin_mm": {"type": "number", "minimum": 0, "maximum": 100, "description": "How much bigger the boxes of the job are tested; 1 when left out."},
    }, ["kind", "gcode"]),
    "JobRequest": {"oneOf": [ref("DrillRequest"), ref("RouteRequest"), ref("GcodeRequest")], "discriminator": {"propertyName": "kind"}},
    "Pause": obj({"kind": {"type": "string", "enum": ["tool_change", "spindle_start", "hold", "resume"]}, "tool": I,
                  "question": s("Identifies this question: a new one every time the job stops to ask. Send it back with `confirm` or `resume`."),
                  "power_on": {"type": "boolean", "description": "Confirming switches the spindle or the laser on again (a job that goes on after a stop, or the pause of a laser job whose resume was asked for)."},
                  "plunge": {"type": "boolean", "description": "Confirming takes the tool down into the work."}}, ["kind"]),
    "JobView": obj({
        "kind": s(), "name": s(), "tools": arr({"type": "object"}), "holes": arr({"type": "object"}), "paths": arr({"type": "object"}),
        "bounds_mm": arr(N), "items": I, "hole_ends": arr(I), "estimate_s": N, "travel_mm": N, "skipped_tools": arr(I), "skipped": I,
        "dry_run": {"type": "object"}, "warnings": arr({"type": "object"}), "spindle_warnings": arr({"type": "object"}),
        "modes_set_first": {"type": "string", "description": "Only for a new G-code job of a GRBL controller: the units and modes set on it before the first line of the program."},
        "rack_applied": {"type": "boolean", "description": "Only when the request had a `rack`: `true` when the plan used it, `false` when it was left out (a `rack_*` warning says why)."},
        "cutter_applied": {"type": "boolean", "description": "Only for a routing job on a machine that declares its cutter: `true` when `paths` is the way of the centre of the cutter worked out by the server, `false` when the paths of the request were taken as sent (warning `cutter_paths_as_sent`)."},
    }, extra=True, description="What a client draws and follows; see `The view` in docs/API.md."),
    "JobSummary": obj({
        "id": s(), "machine": s(), "name": s(), "kind": s(),
        "state": {"type": "string", "enum": ["ready", "connecting", "running", "waiting_operator", "done", "cancelled", "failed"]},
        "created": I, "started": nullable(I), "finished": nullable(I), "by": s(), "started_by": s(), "stopped_by": s(),
        "items_total": I, "items_done": I, "holes_total": I, "holes_done": I, "line": I, "resumed_from": s(), "message": s(),
        "pause": nullable(ref("Pause")), "estimate_s": N,
    }, ["id", "machine", "state"], extra=True),
    "Job": {"allOf": [ref("JobSummary"), obj({"view": ref("JobView"), "rack_applied": {"type": "boolean", "description": "As in the view: present only when the request had a `rack`."},
                                              "cutter_applied": {"type": "boolean", "description": "As in the view: present only for a routing job on a machine that declares its cutter."}}, extra=True)]},
    "JobResponse": {"allOf": [ref("Job")], "description": "The answer to a request for a job. With a `rack` in the request, `rack_applied` is `true` when the server planned with it, and `view.warnings` lists what was left out (`rack_needs_v2`, `rack_no_changer`, `rack_unknown_field`, `request_version_newer`)."},
    "JobRequestRecord": obj({
        "id": s(), "machine": s(), "kind": s(), "name": s(), "state": s(), "resumed_from": s(), "next_skip": nullable(I), "request": ref("JobRequest"),
    }, ["id", "request"], extra=True),
    "Answer": obj({"question": s("The `pause.question` of the job being answered. Optional unless the setting `answer_needs_question` is on.")}),
    "ResumeFrom": obj({"skip": I, "skip_tools": arr(I), "restore_outputs": B, "name": s()}),
    "StopResult": obj({
        "ok": {**B, "description": "A stop order left for the machine: `outcome` is `stopped` or `asked`. False means that nothing was sent or delivered."},
        "stopped": {**B, "description": "`outcome` is `stopped`: something read back says that the machine stands."},
        "asked": {"type": "string", "enum": ["none", "emergency_stop", "stop_job"]},
        "outcome": {"type": "string", "enum": ["stopped", "idle", "asked", "not_reached", "refused", "error", "no_answer"]},
        "evidence": {"type": "string", "enum": ["none", "controller", "printer", "simulator"]},
        "job": nullable(S), "latched": nullable(B), "detail": s("What is wrong or not known, in English."),
    }, ["ok", "stopped", "asked", "outcome", "evidence", "job", "latched", "detail"], extra=True, description="The answer of the stop of one machine, with the words of a machine of `StopAllReport`. A laser adds `stopped_job`, `estop_latched` and `controller`, a 3D printer `printer_reached`."),
    "StopAllReport": obj({
        "at_unix": I, "hardware_emergency_stop": {**B, "description": "Always false: this is a stop by software."},
        "needs_attention": {**B, "description": "Some machine is neither `stopped` nor `idle`: look at it."},
        "counts": {"type": "object", "additionalProperties": I, "description": "How many machines ended with each outcome."},
        "machines": arr(obj({
            "id": S, "name": S, "kind": s("The plugin of the machine, or `watched_printer` or `pnp_node` for what the server only reads."),
            "asked": {"type": "string", "enum": ["none", "emergency_stop", "stop_job"]},
            "outcome": {"type": "string", "enum": ["stopped", "idle", "asked", "not_reached", "refused", "error", "no_answer"]},
            "evidence": {"type": "string", "enum": ["none", "controller", "printer", "simulator"]},
            "job": nullable(S), "latched": nullable(B), "detail": s("What is wrong or not known, in English."),
        }, ["id", "name", "kind", "asked", "outcome", "evidence", "detail"])),
    }, ["at_unix", "hardware_emergency_stop", "needs_attention", "counts", "machines"]),
    "Spindle": obj({
        "spindle": s(), "guard": {"type": "string", "enum": ["reject", "warn"]}, "limits": obj({"original": {"type": "object"}, "vfd": {"type": "object"}}),
        "active": nullable({"type": "object"}), "node_max_rpm": nullable(I),
    }, extra=True),
    "SpindleChange": obj({"spindle": s(), "guard": {"type": "string", "enum": ["reject", "warn"]}, "original": {"type": "object"}, "vfd": {"type": "object"}}),
    "Updates": obj({
        "enabled": B, "pending": {}, "state": {"type": "string", "enum": ["idle", "checking", "updating", "done", "error"]}, "message": s(), "log": {},
        "percent": N, "steps": arr(obj({"id": s(), "state": s(), "percent": N}, extra=True)),
        "history": arr({"type": "object"}), "components": arr(obj({"id": s(), "name": s(), "installed": s(), "can_undo": B, "newer": B}, extra=True)),
    }, ["enabled"], extra=True),
    "UpdateComponents": obj({"components": arr(S)}, ["components"]),
    "UpdateRestart": obj({"id": s("`restart.id` of `GET /updates`."), "jobs": arr(s("The ids of `restart.discards.jobs` that were shown.")), "confirm": B}, ["id", "confirm"]),
    "BackupRequest": obj({"password": s("The password of the backup: 12 characters or more. It is written nowhere.", writeOnly=True), "confirm": s("The word `backup`."), "account_password": s("The password of the login, typed again.", writeOnly=True), "code": s("The code of the second step or a recovery code, for a person who has it on.")}, ["password", "confirm", "account_password"]),
    "RestoreRequest": obj({"password": s("The password the backup was made with.", writeOnly=True), "confirm": s("The word `restore`."), "account_password": s("The password of the login, typed again.", writeOnly=True), "code": s("The code of the second step or a recovery code, for a person who has it on.")}, ["password", "confirm", "account_password"]),
    "SystemHealth": obj({}, extra=True, description="`cpu` (`cores`, `usage_pct`, `load_1m`), `memory` (`total_mb`, `available_mb`, `used_pct`), `disk` of the data folder (`total_mb`, `free_mb`, `used_pct`), `temperature_c`, `process` (`memory_mb`), `os`, `arch`, `uptime_s`, `at`, `clock_synchronized`, `backup_age_hours`, `certificate_expires_at`, `warnings` (`disk_high`, `temperature_high`, `memory_high`, `clock_not_synced`, `certificate_expiring`, `backup_old`) and `thresholds`. A figure the system does not offer is null."),
    "SupportBundle": obj({}, extra=True, description="`server`, `health`, `recovered_locks`, `settings` (only numbers and switches), `counts` and `recent_events` (moment, event, and of a refusal the method and the status). No name, address, path, password, token or key."),
    "RestoreState": obj({"enabled": B, "max_mb": I, "uploaded_bytes": {"type": ["integer", "null"]}, "pending": {"type": ["object", "null"]}}, ["enabled", "max_mb", "uploaded_bytes", "pending"]),
    "RestoreStaged": obj({"ok": B, "restart_required": B, "server_version": S, "created": I}, ["ok", "restart_required", "server_version", "created"]),
    "BackupUploaded": obj({"ok": B, "uploaded_bytes": I}, ["ok", "uploaded_bytes"]),
    "UpdateUploaded": obj({"ok": B, "file": s(), "size": I, "sha256": s()}, ["ok", "file", "size", "sha256"]),
    "AppOffer": obj({"offered": B, "available": B, "version": s(), "version_code": I, "size": I, "sha256": s()}, ["offered", "available"]),
    "HeadStatus": {"type": "object", "additionalProperties": True, "description": "As the node answers: `node`, `camera`, `camera_model`, `laser`, `rpm`, `temp_c`, `heat`, `protect_open`, `uptime_s`."},
    "NodeAnswer": {"type": "object", "additionalProperties": True, "description": "The node's own answer, with its own status code."},
    "Ticket": obj({"ticket": s(), "expires_s": I}, ["ticket", "expires_s"]),
    "InspectRequest": obj({
        "holes": arr(obj({"x_mm": N, "y_mm": N, "dia_mm": N}, ["x_mm", "y_mm", "dia_mm"]), maxItems=500), "light": {"type": "integer", "minimum": 0, "maximum": 100},
        "auto_light": B, "cue": B, "restore_light": B, "profile": {"type": "object"},
    }),
    "InspectReport": obj({
        "verdict": {"type": "string", "enum": ["ok", "not_ok", "unknown"]}, "quality": N, "holes": arr({"type": "object"}), "milling": {"type": "object"},
        "findings": arr(obj({"code": s(), "hole": {}, "fails": B}, extra=True)),
    }, ["verdict"], extra=True),
    "InspectProfile": {"type": "object", "additionalProperties": True, "description": "`px_per_mm`, which checks are on and every tolerance; `preset` (`standard`, `fine_pitch` or `prototype`) starts from a preset."},
    "InspectCalibration": {"type": "object", "additionalProperties": True},
    "TaskKinds": obj({"kinds": arr(obj({"kind": s(), "available": B, "version": s()}, ["kind", "available"]))}, ["kinds"]),
    "NewTask": obj({"kind": s(), "name": s(minLength=1, maxLength=80), "params": {"type": "object"}, "project": s("The id of the artifact the task works on."),
                    "idempotency_key": s(minLength=1, maxLength=128)}, ["kind"]),
    "Task": obj({
        "id": s("t-<uuid v7>"), "kind": s(), "name": s(), "owner": s(), "state": {"type": "string", "enum": ["queued", "running", "done", "failed", "cancelled"]},
        "created": I, "started": nullable(I), "finished": nullable(I), "progress": obj({"done": I, "total": I, "unit": s()}, extra=True),
        "message": s(), "result": nullable({"type": "object"}), "engine": obj({"version": s()}, extra=True),
    }, ["id", "kind", "state"], extra=True),
    "TaskCancel": obj({"accepted": B, "task": ref("Task")}, ["accepted", "task"]),
    "NewArtifact": obj({
        "name": s("1 to 120 characters, no control characters or slashes."), "format": s("A media type in lower case."), "data_base64": s(),
        "schema_version": s(), "origin": {"type": "object"}, "producer": {"type": "object"}, "inputs": arr(obj({"artifact_id": s(), "blob_sha256": s()}, ["artifact_id", "blob_sha256"])),
        "params": {"type": "object"}, "result_type": {"type": "string", "pattern": "^T[1-7]$"},
    }, ["name", "format", "data_base64"]),
    "ArtifactCreated": obj({"artifact_id": s("a-<uuid v7>"), "blob_sha256": s(), "size": I}, ["artifact_id", "blob_sha256", "size"]),
    "ArtifactMeta": obj({
        "artifact_id": s(), "blob_sha256": s(), "size": I, "owner": s(), "name": s(), "format": s(), "schema_version": s(), "origin": {"type": "object"},
        "producer": {"type": "object"}, "inputs": arr({"type": "object"}), "params": {"type": "object"}, "result_type": nullable(S),
        "diagnostics": arr({"type": "object"}), "validation": {"type": "object"}, "audit": {"type": "object"}, "retention": s(), "keep_until": nullable(I),
    }, ["artifact_id", "blob_sha256"], extra=True),
    "RetentionChange": {
        "oneOf": [
            obj({"retention": {"const": "keep_while_referenced"}}, ["retention"]),
            obj({"retention": {"const": "pinned"}}, ["retention"]),
            obj({"retention": {"const": "keep_until"}, "until": {"type": "integer", "description": "Seconds since 1970."}}, ["retention", "until"]),
        ],
    },
    "VerifyResult": obj({"ok": B, "problems": arr(obj({"blob_sha256": s(), "problem": {"type": "string", "enum": ["missing", "damaged"]}}, ["blob_sha256", "problem"]))},
                        ["ok", "problems"]),
    "NewUpload": obj({"size": I, "sha256": s("64 lower-case hexadecimal digits.", pattern="^[0-9a-f]{64}$")}, ["size", "sha256"]),
    "UploadCreated": obj({"id": s("up-<uuid v7>")}, ["id"]),
    "UploadProgress": obj({"id": s(), "size": I, "received": I, "ranges": arr(arr(I))}, ["id", "size", "received"], extra=True),
    "UploadComplete": obj({
        "name": s(), "format": s(), "schema_version": s(), "origin": {"type": "object"}, "producer": {"type": "object"}, "inputs": arr({"type": "object"}),
        "params": {"type": "object"}, "result_type": s(),
    }, ["name", "format"], description="The description of an artifact, as in `POST /artifacts` without the bytes."),
    "Revision": obj({"number": I, "artifact_id": s(), "by": s(), "at": I,
                     "withdrawn": obj({"by": s(), "at": I}, ["by", "at"], description="Present while the revision is withdrawn: who did it and when.")},
                    ["number", "artifact_id"], extra=True),
    "Project": obj({
        "id": s(), "name": s(), "owner": s(), "created": I, "head": I, "revisions": arr(ref("Revision")), "withdrawn_count": I, "deleted": B,
        "shares": arr(ref("Share")),
    }, ["id", "name", "owner"], extra=True, description="`shares` only for the owner and the administrators."),
    "NewProject": obj({"name": s(minLength=1, maxLength=80)}, ["name"]),
    "NewRevision": obj({"artifact_id": s(), "parent": {"type": "integer", "minimum": 0, "description": "The revision this one follows; 0 for the first."}}, ["artifact_id", "parent"]),
    "Share": obj({"who": s("A user name, or `token:<id>`."), "access": {"type": "string", "enum": ["read", "write"]}}, extra=True),
    "NewShare": obj({"user": s(), "token": s("The id of a token."), "access": {"type": "string", "enum": ["read", "write"]}}, description="A user or a token, not both."),
}

# ---------------------------------------------------------------------------------------------------------------------------------------
# The table of operations

PATH_PARAMS = {
    "number": "The number of a revision of the project.",
    "id": "The id of the item in the path (a machine, job, token, task, artifact, upload or project, as the route says).",
    "name": "The name of the user.",
    "sha": "The SHA-256 of the bytes, 64 lower-case hexadecimal digits.",
    "component": "What is uploaded or updated: `server`, `studio` or (only to upload it) `android`.",
    "file": "The name of one file of a release.",
    "printer_file": "The name of a `.3mf` file on the storage of a printer, as the list gives it.",
    "who": "The name of a user, or `token:<id>`.",
    "catalog": "The name of a catalog (`materials`, `tools`, `machine-profiles`, `footprints`, `symbols` or `components`).",
    "item": "The name of an item of the catalog (the value of its `id`, or of its `name` for footprints and symbols).",
    "app": "The application that owns the projects (`studio`, `android`, `pcb`...; see docs/AUTH.md).",
    "hold": "The id of a hold-to-run button, as `POST /work/machines/{id}/hold` gave it.",
    "branch": "A branch of manufacture: `code`, `firmware`, `assembly`, `test`, `production` or `product`.",
}
TAGS = [
    ("system", "Health, first set-up and the live session."),
    ("auth", "Login, the own account and tickets."),
    ("admin", "Users, tokens of programs and updates of the services."),
    ("machines", "The machines, their spindle and the fleet."),
    ("jobs", "Jobs that move a machine: planned, started and confirmed by a person."),
    ("head", "The node of the drill head: status, camera, light ring and quality check."),
    ("tasks", "Work for the computer that never moves a machine."),
    ("printers", "The 3D printers the server watches: their state is read with GET and nothing is ever asked of them (off until the switch printers_enabled is on). The other methods change the list of the server only."),
    ("pnp", "The feeder and head nodes of the pick-and-place machines: registered, asked with their token and shown with their health (off until the switch pnp_nodes_enabled is on)."),
    ("node-update", "The firmware of the drilling nodes sent from the server, each node with its own key (off until the switch node_update_enabled is on; docs/NODE_UPDATE.md)."),
    ("artifacts", "Files kept by identity: artifacts, blobs and uploads."),
    ("projects", "Projects with revisions and explicit sharing."),
    ("folder-projects", "The .eh3d project files of one folder of the server and their branches, read only (off until the setting project_folder is set)."),
    ("store", "The project store of every application: projects, files with versions, editing locks and the .eh3dproj container."),
    ("catalogs", "Shared catalogs the applications read: materials, tools, machine profiles, footprints, symbols and components."),
    ("slice", "Slicing a mesh into G-code inside the limits of a printer profile (off until the switch slice_enabled is on)."),    ("maintenance", "The health of the computer, the support bundle and the encrypted backup of the data folder (administrators)."),
    ("work", "Plugins and their machines, the generic queue of jobs with its history, the stream of events and the notifications."),
    ("records", "What the pick-and-place and the laser programs keep on the server: the process of a board and the results of material tests. Records only."),
]
SECURITY_BEARER = [{"bearerAuth": []}]
SECURITY_OPEN = [{"bearerAuth": []}, {"ticketAuth": []}]

OPERATIONS: list[dict] = []


def op(method: str, path: str, tag: str, role: str, summary: str, *, scope: str | None = None, desc: str = "", body=None, body_media: str = "application/json",
       body_required: bool = True, query=(), ok: tuple = (200, "Ok", "application/json"), ok_desc: str = "Done.", errors=(), example=None,
       responses: dict | None = None, security=None) -> None:
    """One operation. `role` is none (open), any (any login or token), person (a logged-in person), viewer, operator or admin."""
    OPERATIONS.append(dict(method=method, path=path, tag=tag, role=role, summary=summary, scope=scope, desc=desc, body=body, body_media=body_media,
                           body_required=body_required, query=list(query), ok=ok, ok_desc=ok_desc, errors=list(errors), example=example,
                           responses=responses, security=security))


def q(name: str, schema: dict, description: str, required: bool = False) -> dict:
    return {"name": name, "in": "query", "required": required, "description": description, "schema": schema}


MACHINE_ERR = ["unknown_machine"]
JOB_ERR = ["unknown_job"]

# -- system and auth
op("GET", "/health", "system", "none", "Health check", ok=(200, "Health", "application/json"), ok_desc="The name, the version and whether the server is well.",
   desc="Open to anyone, so it says little. With a valid token it also gives the uptime, the state of the storage and the features of this build.",
   example={"name": "eh3d-server", "version": "0.1.1", "api_revision": 1, "status": "ok"}, security=[{}, {"bearerAuth": []}])
op("GET", "/openapi.json", "system", "viewer", "The contract of the interface this server has",
   ok=(200, "OpenApiDocument", "application/json"), ok_desc="The document, with an `ETag` (the SHA-256 of the document in quotes) and `Cache-Control: private, max-age=300`.",
   desc="Lets a client ask which routes the server it talks to has, and notice the ones that were withdrawn. It is the document the server was built with (`docs/openapi.json`). "
        "A request with `If-None-Match` that names the tag (or `*`) is answered `304` with no body.",
   responses={"304": {"description": "The document is the one the `If-None-Match` header names; no body."}})
op("GET", "/setup", "system", "none", "Ask whether the first administrator is still needed", ok=(200, "SetupState", "application/json"), example={"needed": True})
op("POST", "/setup", "system", "none", "Make the first administrator", body="SetupRequest", errors=["bad_setup", "bad_name", "weak_password", "local_only"],
   desc="Needs the set-up code the server prints on its console. With `local_until_setup` on, only the computer the server runs on may call it while there is no user.",
   example={"code": "123456", "name": "juan", "password": "a long password"})
op("POST", "/login", "auth", "none", "Log in", body="LoginRequest", ok=(200, "LoginResponse", "application/json"), errors=["bad_credentials", "throttled", "totp_required", "totp_invalid", "totp_used"],
   desc="Five wrong passwords block the name for a while. The login survives a restart only with `persist_sessions`. A person with two-step sign-in sends `code` too.",
   example={"name": "juan", "password": "a long password"})
op("POST", "/logout", "auth", "any", "End the login")
op("GET", "/session", "auth", "any", "Say who is logged in", ok=(200, "Session", "application/json"), example={"name": "juan", "role": "admin", "is_token": False})
op("PUT", "/account", "auth", "person", "Change the own password", body="PasswordChange", errors=["bad_credentials", "weak_password", "forbidden", "throttled", "account_code_required", "totp_invalid", "totp_used"],
   desc="A token of a program has no password and is refused with `403 forbidden`. Wrong old passwords count like wrong passwords of a login. A person with the second step on sends `code` too.")
op("POST", "/tickets", "auth", "any", "Make a ticket for the camera or the websocket", ok=(200, "Ticket", "application/json"), errors=["throttled"],
   desc="Good for one use within 30 seconds and made for the session that asked, so the address of the camera or of the websocket never carries the token.")
op("GET", "/events", "system", "viewer", "Open the websocket of the events", security=SECURITY_OPEN, ok=(101, None, None), ok_desc="Switching protocols: a websocket.", errors=["too_many_clients"],
   query=[q("ticket", S, "A ticket from `POST /tickets` (a browser cannot set a header on a websocket)."),
          q("token", S, "The token itself; accepted only when `url_token` is on in `server.cfg`.")],
   desc="The first text is `hello` with the summaries of the jobs; then `job`, `job_removed`, `machine`, `task`, `task_removed`, `project`, `revision` and `project_removed`, "
        "the last four only for who may see them; `resync` tells a client that fell behind to ask again. The server pings every `events_ping_s` and closes idle connections. "
        "At most `events_clients_max` clients are on the websocket at once (`429 too_many_clients`).")

# -- maintenance
op("GET", "/system/health", "maintenance", "admin", "The health of the computer of the server", scope="admin:policy", ok=(200, "SystemHealth", "application/json"),
   desc="Processor, memory, disk of the data folder and temperature, with the thresholds of `server.cfg` that are passed.")
op("GET", "/system/support-bundle", "maintenance", "admin", "Download the support bundle", scope="admin:policy", ok=(200, "SupportBundle", "application/json"),
   desc="A JSON file to find a fault with. It is built from a list of what may go in: it carries no name, address, path, password, token or key.")
op("POST", "/system/backup", "maintenance", "admin", "Make an encrypted backup of the data folder", scope="admin:policy", body="BackupRequest",
   ok=(200, {"type": "string", "format": "binary"}, "application/octet-stream"), ok_desc="The backup, sealed with the password (Argon2id and XChaCha20-Poly1305).",
   errors=["backup_off", "forbidden", "confirm_required", "bad_backup_password", "machines_busy", "backup_busy", "storage", "account_password_required", "account_code_required", "wrong_password", "totp_invalid", "totp_used", "throttled"],
   desc="A person only (never a token of a program), with the switch `backup_enabled` on (`PUT /auth/policy`) and no job running, who types the password of the login again (and a code, with the second step on). The password is kept nowhere: without it the file cannot be opened.")
op("GET", "/system/restore", "maintenance", "admin", "See the restore that waits", scope="admin:policy", ok=(200, "RestoreState", "application/json"))
op("PUT", "/system/restore/upload", "maintenance", "admin", "Upload a backup to restore", scope="admin:policy", body={"type": "string", "format": "binary"}, body_media="application/octet-stream",
   ok=(200, "BackupUploaded", "application/json"), errors=["backup_off", "forbidden", "backup_busy", "too_big", "bad_request", "storage"])
op("POST", "/system/restore", "maintenance", "admin", "Verify the uploaded backup and put it in place at the next start", scope="admin:policy", body="RestoreRequest",
   ok=(200, "RestoreStaged", "application/json"), errors=["backup_off", "forbidden", "confirm_required", "bad_backup", "no_backup_upload", "machines_busy", "backup_busy", "storage", "account_password_required", "account_code_required", "wrong_password", "totp_invalid", "totp_used", "throttled"],
   desc="The person types the password of the login again (and a code, with the second step on). The whole file is opened and verified first; a wrong password or a damaged file changes nothing. The server has to be restarted: it then moves what it replaces to `restore-previous-<time>` in the data folder. What is changed between this call and the restart is in that folder, not in the restored data.")
op("DELETE", "/system/restore", "maintenance", "admin", "Throw away the uploaded backup and the restore that waits", scope="admin:policy", errors=["backup_off", "forbidden", "backup_busy", "storage"])

# -- admin
op("GET", "/users", "admin", "admin", "List the users", scope="admin:users", ok=(200, arr(ref("User")), "application/json"))
op("POST", "/users", "admin", "admin", "Create a user", scope="admin:users", body="NewUser", errors=["bad_name", "weak_password", "user_exists", *PROOF_ERRORS], desc=PROOF_DESC,
   example={"name": "ana", "role": "operator", "password": "a long password", "account_password": "the password of the login"})
op("PUT", "/users/{name}", "admin", "admin", "Change a user", scope="admin:users", body="UserChange", errors=["unknown_user", "weak_password", "last_admin", *PROOF_ERRORS],
   desc="The last administrator cannot be disabled or demoted. A change that sets a password, enables a disabled user or raises a role asks who does it to prove it again: " + PROOF_DESC + " Lowering a role or disabling asks nothing.")
op("DELETE", "/users/{name}", "admin", "admin", "Delete a user", scope="admin:users", errors=["unknown_user", "last_admin"])
op("GET", "/tokens", "admin", "admin", "List the tokens of programs", scope="admin:tokens", ok=(200, arr(ref("Token")), "application/json"))
op("POST", "/tokens", "admin", "admin", "Make a token for a program", scope="admin:tokens", body="NewToken", ok=(200, "TokenSecret", "application/json"),
   errors=["bad_name", "bad_days", "bad_template", "bad_scope", "forbidden_scope", *PROOF_ERRORS],
   desc="The token is shown this once. Without `days` the token lasts `token_default_days` of `server.cfg` (0: it does not expire). With scopes its power is the intersection of the role and the scopes. " + PROOF_DESC,
   example={"name": "design-program", "role": "operator", "days": 90, "template": "phoenix", "account_password": "the password of the login"})
op("DELETE", "/tokens/{id}", "admin", "admin", "Revoke a token", scope="admin:tokens", errors=["unknown_token"])
op("POST", "/tokens/{id}/rotate", "admin", "admin", "Give a token a new secret", scope="admin:tokens", ok=(200, "TokenSecret", "application/json"), errors=["unknown_token", *PROOF_ERRORS], body="AccountProof", body_required=False,
   desc=PROOF_DESC + " The new secret is shown this once and the old one stops working at once; the id, the scopes and the expiry stay. A token limited to some scopes may only rotate one limited to some of the same scopes.")
op("GET", "/updates", "admin", "admin", "See the updates of the services", scope="admin:updates", ok=(200, "Updates", "application/json"),
   desc="Without `updates_dir` in `server.cfg` the answer is `{\"enabled\": false}`.")
op("POST", "/updates/check", "admin", "admin", "Ask the helper to look for the latest releases", scope="admin:updates", errors=["updates_off", "update_refused"])
op("POST", "/updates/apply", "admin", "admin", "Ask the helper to update components", scope="admin:updates", body="UpdateComponents", errors=["updates_off", "update_refused", "machines_busy"],
   desc="The helper installs a release only when it is signed by one of the allowed signers of the machine. The request it finds carries `allow_unsigned`, the value of the switch "
        "`update_allow_unsigned` of the security page (false by default); when it is true a release that publishes no signature may be installed by its hash alone.",
   example={"components": ["server", "studio"]})
op("POST", "/updates/undo", "admin", "admin", "Ask the helper to put back the previous version", scope="admin:updates", body="UpdateComponents", errors=["updates_off", "update_refused", "machines_busy"],
   example={"components": ["studio"]})
op("POST", "/updates/restart", "admin", "admin", "Confirm a restart the update helper left waiting", scope="admin:updates", body="UpdateRestart", errors=["forbidden", "updates_off", "confirm_required", "no_restart_waiting", "restart_changed", "update_refused"],
   desc="When the mark of the open jobs is damaged or old the helper installs but does not restart, and `GET /updates` has `restart` with what is lost (`discards`). Only a person who logged in "
        "sends this, with the `restart.id` and the ids of `restart.discards.jobs` shown; `409 restart_changed` when a job not shown is active now or the restart is another one.",
   example={"id": "1700000000-server", "jobs": [], "confirm": True})
op("POST", "/updates/clear-history", "admin", "admin", "Ask the helper to empty its history", scope="admin:updates", errors=["updates_off", "update_refused"])
op("PUT", "/updates/upload/{component}/{file}", "admin", "admin", "Upload one file of a release", scope="admin:updates", body={"type": "string", "format": "binary"}, body_media="application/octet-stream",
   ok=(200, "UpdateUploaded", "application/json"), errors=["updates_off", "update_upload_off", "bad_update_file", "too_big", "update_refused", "storage"],
   desc="`component` is `server`, `studio` or `android`; `file` is `eh3d-release.json`, `eh3d-release.json.sig`, or the package of the release for this machine with its `.sha256` or `.sig` (for `android`: `EH3D-ANDROID-CONTROL-release.apk` and its `.sha256`). The file is kept in the folder of the updates; "
        "nothing is installed. A file over its limit is answered 413 `too_big` (`update_upload_max_mb` for the package). Off until the switch `update_allow_upload` is on.")
op("DELETE", "/updates/upload/{component}", "admin", "admin", "Throw away what was uploaded for a component", scope="admin:updates", errors=["updates_off", "bad_update_file", "update_refused", "storage"])
op("POST", "/updates/upload/apply", "admin", "admin", "Ask the helper to install what was uploaded", scope="admin:updates", body="UpdateComponents",
   errors=["updates_off", "update_upload_off", "update_refused", "machines_busy"], example={"components": ["studio"]},
   desc="The helper copies the files, checks the record, the hash, the architecture and the version as with a download, and ALWAYS asks for the signature: `update_allow_unsigned` does not apply.")

op("GET", "/app/android", "admin", "viewer", "Ask whether the server offers a version of the Android app", ok=(200, "AppOffer", "application/json"),
   desc="`offered` is the switch `app_update_offer`; `available` says there is an app to take, with its version, version code, size and SHA-256.")
op("GET", "/app/android/apk", "admin", "viewer", "Download the Android app the server offers", ok=(200, {"type": "string", "format": "binary"}, "application/vnd.android.package-archive"),
   errors=["no_app_release", "storage"])

# -- machines
op("GET", "/machines", "machines", "viewer", "List the machines", scope="machines:view", ok=(200, arr(ref("Machine")), "application/json"))
op("POST", "/machines", "machines", "admin", "Create a machine", scope="machines:manage", body="Machine", errors=["bad_id", "bad_station", "bad_address", "bad_name", "bad_dcf", "bad_cfg", "bad_keepout", "machine_exists"],
   desc="`connection.kind` is `node`, `demo` (the simulator) or `grbl` (a serial port of the computer the server runs on).",
   example={"id": "bungard", "name": "Bungard CCD", "model": "ccd-mtc", "connection": {"kind": "demo"}})
op("GET", "/machines/{id}", "machines", "viewer", "Read a machine", scope="machines:view", ok=(200, "Machine", "application/json"), errors=MACHINE_ERR,
   desc="With the tag of this version in the `ETag` header: `PUT /machines/{id}` asks for it in `If-Match`.")
op("PUT", "/machines/{id}", "machines", "admin", "Change a machine", scope="machines:manage", body="Machine", ok=(200, "Machine", "application/json"),
   errors=MACHINE_ERR + ["bad_station", "bad_address", "token_needed", "bad_dcf", "bad_cfg", "bad_spindle", "bad_keepout", "machine_busy", "precondition_required", "precondition_failed"],
   desc="Not while a job runs on it. Secrets sent empty keep the stored value. Needs `If-Match` with the `ETag` of `GET /machines/{id}` (unless `machine_require_if_match` is off): `428 precondition_required` without it, `412 precondition_failed` when the machine changed since it was read. The answer carries the new `ETag`.")
op("DELETE", "/machines/{id}", "machines", "admin", "Remove a machine", scope="machines:manage", errors=MACHINE_ERR + ["machine_busy"])
op("GET", "/machines/{id}/spindle", "machines", "viewer", "Read the spindle and its limits", scope="machines:view", ok=(200, "Spindle", "application/json"), errors=MACHINE_ERR)
op("PUT", "/machines/{id}/spindle", "machines", "admin", "Set the spindle, its switch and its limits", scope="machines:manage", body="SpindleChange", ok=(200, "Spindle", "application/json"),
   errors=MACHINE_ERR + ["bad_spindle"], desc="`guard` is `reject` (the default) or `warn`. Nothing changes when a value cannot be used.")
op("POST", "/machines/{id}/stop", "machines", "any", "Stop the machine now", ok=(200, "StopResult", "application/json"), errors=MACHINE_ERR,
   desc="The stop button: ends the job that is active on the machine without naming it. Every login may stop, a viewer or a phone included, with no scope. The order leaves at once and the answer waits a moment for the machine to confirm it: only `outcome: stopped` says that it stands; `asked` means that the order went out without a confirmation (the job, `GET /jobs/{id}`, tells later what is known); `idle` means that this server has no job on the machine and sent nothing.")
op("POST", "/stop-all", "machines", "any", "Stop every machine now, by software", ok=(200, "StopAllReport", "application/json"),
   desc="Every machine of every plugin that can move or heat is asked to stop, each on its own, so one that fails does not hold the others back: the emergency stop for `cnc`, `laser` and `printer3d` (which latch as their own route does), the stop of the active job for the rest, the stop order of a Bambu printer only when its switches allow it. The answer says for each machine what was asked and how it ended. `stopped` is only said with something read back (`evidence`); an order that went out without a confirmation is `asked`. What the server only reads is listed as `refused`. Every login may ask it, a viewer or a phone included, with no scope. **This is not a hardware emergency stop**: use the button of the machine when there is danger.")
op("GET", "/fleet", "machines", "viewer", "Every machine at once, grouped by station", scope="machines:view", ok=(200, "Fleet", "application/json"))

# -- jobs
PLAN_ERR = ["bad_request", "no_work", "both_sources", "spindle_limit", "unknown_tool", "bad_tool", "bad_board", "out_of_table", "outside_course", "bad_ncd", "bad_dcf",
            "bad_gcode", "bad_hole", "bad_path", "bad_rack", "bad_sorting", "cutter_does_not_fit", "too_big", "wrong_machine", "bad_keepout", "course_unknown", "keepout_crossed", "keepout_unchecked"]
op("POST", "/machines/{id}/preview", "jobs", "operator", "Plan a job and show its view, creating nothing", scope="jobs:prepare", body="JobRequest",
   ok=(200, "JobView", "application/json"), errors=MACHINE_ERR + PLAN_ERR,
   example={"kind": "drill", "name": "board 1", "board_mm": 1.6, "tools": [{"number": 1, "feed_mm_min": 1000, "spindle_rpm": 24000}],
            "holes": [{"tool": 1, "x_mm": 10.0, "y_mm": 10.0}]})
op("POST", "/machines/{id}/jobs", "jobs", "operator", "Plan a job and keep it ready", scope="jobs:prepare", body="JobRequest", ok=(200, "JobResponse", "application/json"),
   errors=MACHINE_ERR + PLAN_ERR + ["update_pending"], desc="A job is not prepared while an update of the server waits or runs (`409 update_pending`: the restart would stop it). A job never starts by itself: a person starts it with `POST /jobs/{id}/start`. A request of the second version (`request_version: 2`) may carry a `rack` that chains the changes of the tools (docs/ATC_CHAIN.md).")
op("GET", "/jobs", "jobs", "viewer", "List the jobs, newest first", scope="machines:view", ok=(200, arr(ref("JobSummary")), "application/json"),
   query=[q("machine", S, "Only the jobs of this machine."), q("state", S, "Only the jobs in this state.")])
op("GET", "/jobs/{id}", "jobs", "viewer", "Read a job with its view", scope="machines:view", ok=(200, "Job", "application/json"), errors=JOB_ERR)
op("DELETE", "/jobs/{id}", "jobs", "operator", "Remove a job that is not running", scope="jobs:cancel", errors=JOB_ERR + ["job_active"])
op("POST", "/jobs/{id}/start", "jobs", "operator", "Plan again and run the job", scope="jobs:start", ok=(200, "Job", "application/json"),
   errors=JOB_ERR + ["not_ready", "machine_busy", "paths_changed", "update_pending"] + PLAN_ERR[1:],
   desc="One job at a time on a machine, and none while an update of the server waits or runs (`409 update_pending`). A person starts it; the machine's constants of this moment are used. A routing job whose paths would now be other ones than it shows is not started (`paths_changed`): it shows the new ones.")
op("POST", "/jobs/{id}/confirm", "jobs", "operator", "Answer the dialog the job waits at", scope="jobs:confirm", body="Answer", body_required=False,
   errors=JOB_ERR + ["not_running", "question_changed", "question_required"])
op("POST", "/jobs/{id}/cancel", "jobs", "operator", "Stop a running job or cancel a ready one", scope="jobs:cancel", errors=JOB_ERR + ["not_cancellable"])
op("POST", "/jobs/{id}/pause", "jobs", "operator", "Hold a running job", scope="jobs:start", errors=JOB_ERR + ["not_pausable", "not_in_state"],
   desc="A G-code job holds where it is. A drilling or routing job stays `running` until the end of the hole or path it is on and then waits with `pause.kind` `hold`, or `resume` with `pause.power_on` when the machine's `pause_spindle = stop` stopped the spindle.")
op("POST", "/jobs/{id}/resume", "jobs", "operator", "Let a held job go on", scope="jobs:start", body="Answer", body_required=False,
   errors=JOB_ERR + ["not_in_state", "question_changed", "question_required"],
   desc="On a machine with `tool_head: laser` and `grbl_laser_pause_confirm` on, the first answer to a pause sends nothing to the machine: the job waits again with `pause.power_on` and a new question, and only an answer that names it switches the beam on again. A drilling or routing job whose pause stopped the spindle takes two answers that name their questions: one starts the spindle (`pause.power_on`), the next lets the head go on (`pause.plunge`).")
op("GET", "/jobs/{id}/request", "jobs", "operator", "Read what was asked of the job, as it came", scope="machines:view", ok=(200, "JobRequestRecord", "application/json"), errors=JOB_ERR)
op("POST", "/jobs/{id}/resume-from", "jobs", "operator", "Make a new ready job from a cancelled or failed one", scope="jobs:prepare", body="ResumeFrom", body_required=False,
   ok=(200, "Job", "application/json"), errors=JOB_ERR + ["not_stopped", "no_work", "update_pending"],
   desc="The new job goes on from what the old one had done. It never moves the machine; a person starts it.")

# -- the node of the drill head
HEAD_ERR = MACHINE_ERR + ["no_head", "bad_address", "head_unreachable", "head_refused"]
op("GET", "/machines/{id}/head/status", "head", "viewer", "Status of the node of the drill head", scope="machines:view", ok=(200, "HeadStatus", "application/json"), errors=HEAD_ERR)
op("POST", "/machines/{id}/head/measure", "head", "operator", "One measure of the table under the head", scope="jobs:prepare", ok=(200, "NodeAnswer", "application/json"),
   query=[q("samples", {"type": "integer", "minimum": 1, "maximum": 31}, "How many samples (1 to 31).")], errors=HEAD_ERR + ["bad_samples"])
op("GET", "/machines/{id}/head/stream", "head", "viewer", "The camera of the node as MJPEG", scope="machines:view", security=SECURITY_OPEN,
   ok=(200, {"type": "string", "format": "binary"}, "multipart/x-mixed-replace"), ok_desc="The pictures, handed on while they come.", errors=HEAD_ERR,
   query=[q("ticket", S, "A ticket from `POST /tickets`; a browser cannot set a header on a picture."), q("token", S, "Only with `url_token` on in `server.cfg`.")])
op("GET", "/machines/{id}/head/light", "head", "viewer", "The ring of LEDs as the node says it", scope="machines:view", ok=(200, "NodeAnswer", "application/json"), errors=HEAD_ERR)
op("POST", "/machines/{id}/head/light", "head", "operator", "Turn the ring on or off and change how it shines", scope="jobs:prepare", ok=(200, "NodeAnswer", "application/json"),
   errors=HEAD_ERR + ["bad_light"],
   query=[q("on", {"type": "integer", "enum": [0, 1]}, "0 or 1."), q("level", {"type": "integer", "minimum": 0, "maximum": 100}, "Kept under the ceiling of the node."),
          q("tone", {"type": "string", "enum": ["white", "cool", "warm", "red", "green", "blue"]}, "The tone."), q("color", S, "Six hexadecimal digits."),
          q("sectors", S, "`all`, `front`, `right`, `back`, `left`, `front_back`, `left_right` or `0x` and two digits."),
          q("cue", {"type": "string", "enum": ["ok", "nok", "busy", "warn", "alarm", "none"]}, "A cue the ring shows."), q("cue_ms", I, "How long the cue lasts.")])
op("GET", "/machines/{id}/head/snapshot", "head", "viewer", "One picture of the camera", scope="machines:view", ok=(200, {"type": "string", "format": "binary"}, "image/jpeg"), errors=HEAD_ERR)
op("POST", "/machines/{id}/head/inspect", "head", "operator", "Check the quality of the work with the camera", scope="jobs:prepare", body="InspectRequest", body_required=False,
   ok=(200, "InspectReport", "application/json"), errors=HEAD_ERR + ["too_many_holes", "bad_profile", "bad_picture"],
   desc="Lights the ring when `light` is given, takes a picture, judges it with the profile of the machine and makes the ring say how it went.")
op("GET", "/machines/{id}/head/inspect", "head", "viewer", "The last check of the machine", scope="machines:view", ok=(200, "InspectReport", "application/json"), errors=MACHINE_ERR + ["no_inspection"])
op("GET", "/machines/{id}/head/inspect/profile", "head", "viewer", "The profile of the analyser", scope="machines:view", ok=(200, "InspectProfile", "application/json"), errors=MACHINE_ERR)
op("PUT", "/machines/{id}/head/inspect/profile", "head", "operator", "Change the profile of the analyser", scope="jobs:prepare", body="InspectProfile", ok=(200, "InspectProfile", "application/json"),
   errors=MACHINE_ERR + ["bad_profile", "storage", "store"], desc="What cannot be used is listed in `rejected` and changes nothing.")
op("POST", "/machines/{id}/head/inspect/calibrate", "head", "operator", "Set the scale of the picture from the first hole found", scope="jobs:prepare", ok=(200, "InspectCalibration", "application/json"),
   errors=MACHINE_ERR + ["no_inspection", "no_hole", "store"])

# -- the nodes of the pick-and-place machines (docs/MACHINE_PLUGINS.md)
SCHEMAS.update({
    "PnpNode": obj({
        "id": s(), "kind": {"type": "string", "enum": ["feeder", "head"]}, "name": s(), "address": s("`host:port` of the node."),
        "token": s("`********` when the node has a token, empty when it has none; the token itself is never shown."),
        "machine": s("The machine of the plugin `pnp` the node belongs to; empty when it is not linked."), "enabled": B,
        "health": {"type": "string", "enum": ["unknown", "disabled", "ok", "warn", "fail", "safe", "unreachable", "refused", "silent"],
                   "description": "`ok` and `warn` are ready; every other health is not ready (the safe way)."},
        "ready": B, "silent_for_s": nullable(I), "polls": obj({"ok": I, "failed": I}, ["ok", "failed"]),
        "last_error": s("`unreachable`, `bad_answer`, `too_big`, `token_rejected` or `http_<status>`; empty when the last poll was good."),
        "status": nullable({"type": "object", "additionalProperties": True, "description": "What the node said last, with only the keys of its contract (`safe`, `selfcheck`, the feeders or the nozzles, `low`, `empty`, `faulted`; `parked` of a head, false after a start until a person confirms the parked nozzles)."}),
        "evidence": s("Always `simulator`: nothing has run on a real feeder or head."), "simulator_only": B,
        "link_lost_ms": s("Milliseconds without being asked after which the node goes to its safe state: what it says, else the default of its contract.") | {"type": "integer"},
        "link_lost_declared": B, "poll_too_slow": B,
        "last_selftest": nullable({"type": "object", "additionalProperties": True, "description": "The last check of a head on itself that a person asked for (`PnpSelftest` with `at_unix`); null when there is none. Kept in memory only."}),
    }, ["id", "kind", "name", "address", "token", "machine", "enabled", "health", "ready", "polls", "last_error", "status", "evidence", "link_lost_ms", "link_lost_declared", "poll_too_slow"]),
    "PnpNodeList": obj({
        "nodes": arr(ref("PnpNode")), "summary": {"type": "object", "additionalProperties": True},
        "limits": obj({"max": I, "poll_s": I, "silence_s": I, "timeout_s": I, "kinds": arr(S)}, ["max", "poll_s", "silence_s", "timeout_s", "kinds"]),
        "warnings": arr(obj({"code": {"type": "string", "enum": ["poll_too_slow"]}, "node": S, "poll_s": I, "link_lost_ms": I, "link_lost_declared": B},
                            ["code", "node", "poll_s", "link_lost_ms", "link_lost_declared"])),
    }, ["nodes", "summary", "limits", "warnings"]),
    "NewPnpNode": obj({
        "id": s("Lowercase letters, digits and hyphens (up to 32); empty: the server gives `<kind>-<n>`."), "kind": {"type": "string", "enum": ["feeder", "head"]},
        "name": s(), "address": s("`host:port` of the node."), "token": s("The token of the node (no spaces); it is kept and never shown."),
        "machine": s("A machine of the plugin `pnp`."), "enabled": B, **PROOF,
    }, ["kind", "name", "address", "account_password"]),
    "PnpNodeChange": obj({"name": s(), "address": s(), "token": s("`********` keeps the token."), "machine": s(), "enabled": B, **PROOF}),
    "PnpActuator": obj({"id": I, "configured": B, "mode": {"type": "string", "enum": ["onoff", "pwm"]}, "percent": I, "timed_out": B}, ["id", "configured", "mode", "percent", "timed_out"]),
    "PnpDispenser": obj({"configured": B, "phase": {"type": "string", "enum": ["idle", "pulsing", "retracting", "priming"]}, "busy": B, "pulses": I}, ["configured", "phase", "busy", "pulses"]),
    "PnpHeadOutputs": obj({"actuators": arr(ref("PnpActuator")), "dispenser": ref("PnpDispenser"), "evidence": S, "simulator_only": B}, ["actuators", "dispenser", "evidence", "simulator_only"]),
    "PnpActuatorOrder": obj({"actuator": s("1 to 4.") | {"type": "integer"}, "percent": s("0 to 100; 0 or 100 for an on-off actuator.") | {"type": "integer"}}, ["actuator", "percent"]),
    "PnpActuatorAnswer": obj({"ok": B, "actuator": ref("PnpActuator")}, ["ok", "actuator"]),
    "PnpDispenserOrder": obj({"action": {"type": "string", "enum": ["pulse", "prime", "stop"]}}, ["action"]),
    "PnpDispenserAnswer": obj({"ok": B, "dispenser": ref("PnpDispenser")}, ["ok", "dispenser"]),
    "PnpSelftest": obj({"ok": B, "ran": B, "why": S, "lights_ok": B, "lights_code": S,
                        "checks": arr(obj({"n": I, "ok": B, "code": S, "result": S}, ["n", "ok", "code", "result"]))}, ["ok", "ran", "why", "lights_ok", "lights_code", "checks"]),
    "PnpSelftestAnswer": obj({"selftest": ref("PnpSelftest"), "evidence": S, "simulator_only": B}, ["selftest", "evidence", "simulator_only"]),
    "PnpParkedOrder": obj({"confirm": s("true: a person has looked at the head, every nozzle is at the top and every rotation at zero.") | {"type": "boolean"}}, ["confirm"]),
    "PnpParkedAnswer": obj({"ok": B, "parked": B, "evidence": S, "simulator_only": B}, ["ok", "parked", "evidence", "simulator_only"]),
    "PnpAckOrder": obj({"confirm": s("true: a person has looked at the head and the cause is gone.") | {"type": "boolean"},
                        "nozzle": {"type": "integer", "minimum": 1, "maximum": 16, "description": "The nozzle whose fault is cleared; without it the safe state of the head."}}, ["confirm"]),
    "PnpAckAnswer": obj({"ok": B, "acknowledged": B, "evidence": S, "simulator_only": B}, ["ok", "acknowledged", "evidence", "simulator_only"]),
})
op("GET", "/nodes/versions", "pnp", "viewer", "Read the firmware versions of the nodes and which need a look", scope="machines:view", ok=(200, "NodeVersions", "application/json"),
   errors=["node_versions_off"], desc="Read only (off until the switch node_versions_enabled is on). The registered feeder and head nodes show what the poller last heard; the node of each machine's drill head is asked for its open status. `state` is `unchecked`, `unknown`, `behind`, `current` or `ahead`; `notice` is true for a node in use that is `behind` or `unknown`. The server never updates a node.")
NV_STATE = {"type": "string", "enum": ["unchecked", "unknown", "behind", "current", "ahead"]}
SCHEMAS.update({
    "NodeVersion": obj({
        "kind": {"type": "string", "enum": ["feeder", "head", "drill_head"]}, "id": S, "name": S, "machine": S,
        "version": {"type": ["string", "null"], "description": "What the node said; null when it said none."},
        "expected": {"type": ["string", "null"], "description": "The version of server.cfg for its kind; null when none is set."},
        "state": NV_STATE, "enabled": B, "notice": {"type": "boolean", "description": "In use and `behind` or `unknown`."},
    }, ["kind", "id", "name", "machine", "version", "expected", "state", "enabled", "notice"]),
    "NodeVersions": obj({
        "nodes": {"type": "array", "items": {"$ref": "#/components/schemas/NodeVersion"}},
        "summary": obj({"total": I, "notices": I, "behind": I, "current": I, "ahead": I, "unknown": I, "unchecked": I}, ["total", "notices"]),
        "update": {"type": "string", "enum": ["at_the_node"], "description": "The server never updates a node."},
        "evidence": {"type": "string", "enum": ["simulator"]},
    }, ["nodes", "summary", "update", "evidence"]),
})

PNP_OFF = ["pnp_nodes_off"]
op("GET", "/pnp/nodes", "pnp", "viewer", "List the nodes of the pick-and-place machines", scope="machines:view", ok=(200, "PnpNodeList", "application/json"), errors=PNP_OFF,
   desc="What the poller found last; no connection is opened by this request.")
op("POST", "/pnp/nodes", "pnp", "admin", "Register a feeder or head node", scope="machines:manage", body="NewPnpNode", ok=(201, "PnpNode", "application/json"),
   errors=PNP_OFF + ["bad_pnp_node", "pnp_node_exists", "pnp_nodes_full", *PROOF_ERRORS], desc="Only a person who logged in, with `account_password` (and `code` with the second step on).",
   example={"kind": "feeder", "name": "Feeders left", "address": "192.168.0.60:80", "token": "the-token-of-the-node", "machine": "pnp-1", "account_password": "the password of the login"})
op("GET", "/pnp/nodes/{id}", "pnp", "viewer", "Read a node with what it said last", scope="machines:view", ok=(200, "PnpNode", "application/json"), errors=PNP_OFF + ["unknown_pnp_node"])
op("PUT", "/pnp/nodes/{id}", "pnp", "admin", "Change a node", scope="machines:manage", body="PnpNodeChange", ok=(200, "PnpNode", "application/json"),
   errors=PNP_OFF + ["unknown_pnp_node", "bad_pnp_node", "pnp_node_exists", *PROOF_ERRORS], desc="What is left out stays. A node whose address, token or switch changes starts again from `unknown`. A change of the address, the token or the machine is for a person who logged in, with `account_password` (and `code` with the second step on).")
op("DELETE", "/pnp/nodes/{id}", "pnp", "admin", "Remove a node", scope="machines:manage", errors=PNP_OFF + ["unknown_pnp_node"])
op("POST", "/pnp/nodes/{id}/poll", "pnp", "operator", "Ask a node now", scope="jobs:prepare", ok=(200, "PnpNode", "application/json"), errors=PNP_OFF + ["unknown_pnp_node", "pnp_node_disabled"],
   desc="Asks the node for its status and then for a read that needs its token, and gives the node as the server sees it (the poller does the same on a timer).")
HEAD_ERR = ["pnp_nodes_off", "unknown_pnp_node", "bad_pnp_node", "pnp_node_disabled", "pnp_node_refused", "pnp_node_unreachable"]
HEAD_ON_ERR = HEAD_ERR + ["pnp_head_outputs_off", "forbidden", "phone_start_refused", "motion_locked", "pnp_node_busy", "pnp_node_not_ready"]
HEAD_ON = " Switching something on is off until `pnp_head_outputs_enabled`, is for a person (never a token of a program), from Studio with the password typed again, from a phone only with `pnp_head_phone_outputs` on and the password typed again, on a ready head node with no job on its machine. Simulator only."
op("GET", "/pnp/nodes/{id}/outputs", "pnp", "viewer", "Read the actuators and the paste dispenser of a head node", scope="machines:view", ok=(200, "PnpHeadOutputs", "application/json"),
   errors=HEAD_ERR + ["pnp_head_outputs_off"], desc="Read from the node at the moment. Off until `pnp_head_outputs_enabled`. Simulator only.")
op("POST", "/pnp/nodes/{id}/actuator", "pnp", "operator", "Set one actuator of a head node", scope="jobs:start", body="PnpActuatorOrder", ok=(200, "PnpActuatorAnswer", "application/json"),
   errors=HEAD_ON_ERR + ["bad_request"], desc="`percent` 0 switches it off and is open to any valid login or token." + HEAD_ON, example={"actuator": 1, "percent": 100})
op("POST", "/pnp/nodes/{id}/dispenser", "pnp", "operator", "Pulse, prime or stop the paste dispenser of a head node", scope="jobs:start", body="PnpDispenserOrder", ok=(200, "PnpDispenserAnswer", "application/json"),
   errors=HEAD_ON_ERR + ["bad_request"], desc="`stop` is open to any valid login or token." + HEAD_ON, example={"action": "pulse"})
op("POST", "/pnp/nodes/{id}/selftest", "pnp", "operator", "Run the check of a head node on itself", scope="jobs:start", ok=(200, "PnpSelftestAnswer", "application/json"),
   errors=HEAD_ON_ERR, desc="It opens each valve; the server never runs it by itself." + HEAD_ON)
op("POST", "/pnp/nodes/{id}/parked", "pnp", "operator", "Confirm the parked nozzles of a head node", scope="jobs:start", body="PnpParkedOrder", ok=(200, "PnpParkedAnswer", "application/json"),
   errors=HEAD_ERR + ["forbidden", "phone_start_refused", "motion_locked", "pnp_node_busy", "bad_request"], example={"confirm": True},
   desc="Needed after every start of a head with motors (`status.parked` is false). For a person, a phone included, never a token of a program, with the password typed again from every application, with no job on the machine of the node. It does not depend on `pnp_head_outputs_enabled`. The node refuses it after a physical stop (`pnp_node_refused`, `safe_state`). Simulator only.")
op("POST", "/pnp/nodes/{id}/ack", "pnp", "operator", "Acknowledge a fault or the safe state of a head node", scope="jobs:start", body="PnpAckOrder", ok=(200, "PnpAckAnswer", "application/json"),
   errors=HEAD_ERR + ["forbidden", "phone_start_refused", "motion_locked", "pnp_node_busy", "bad_request"], example={"confirm": True},
   desc="Sends `/api/ack` to the node: with `nozzle` the fault of that nozzle, without it the safe state, a latched physical stop included. For a person, a phone included, never a token of a program, with the password typed again from every application, with no job on the machine of the node. It does not depend on `pnp_head_outputs_enabled`. The node refuses while the cause is still there (`pnp_node_refused`, for example `stop_pressed` or `still_active`). The server never sends it by itself and no stop changes. Simulator only.")

# -- the update of the firmware of the nodes (docs/NODE_UPDATE.md)
SCHEMAS.update({
    "UpdateNode": obj({"id": s(), "name": s(), "kind": {"type": "string", "enum": ["bungard", "aux"]}, "board": {"type": "string", "enum": ["s3-eth", "s3-wifi", "p4-eth"]},
                       "address": s("`host:port` of the panel of the node."), "machine": s(), "added_by": s(), "added_at": I,
                       "scheme": {"type": "string", "enum": ["http", "https"]}, "certificate_sha256": nullable(s("The confirmed fingerprint of the certificate.")),
                       "certificate_confirmed": B, "certificate_changed": nullable(s("Another certificate that was shown since the confirmation: warn the person."))},
                      ["id", "name", "kind", "board", "address", "machine", "added_by", "added_at", "scheme", "certificate_sha256", "certificate_confirmed", "certificate_changed"]),
    "UpdateNodeList": obj({"enabled": B, "nodes": arr(ref("UpdateNode")), "kinds": arr(S), "boards": arr(S), "max_image_bytes": I, "evidence": s("Always `simulator`: nothing has run on a real node.")},
                          ["enabled", "nodes", "kinds", "boards", "max_image_bytes", "evidence"]),
    "NewUpdateNode": obj({"id": s("Lowercase letters, digits and hyphens (up to 32); empty: the server gives `<kind>-<n>`."), "name": s(), "kind": {"type": "string", "enum": ["bungard", "aux"]},
                          "board": {"type": "string", "enum": ["s3-eth", "s3-wifi", "p4-eth"]}, "address": s("`host:port` of the panel of the node."), "machine": s("The machine of the node."),
                          "scheme": {"type": "string", "enum": ["http", "https"], "default": "http"}, **PROOF},
                         ["name", "kind", "board", "address", "machine", "account_password"]),
    "UpdateNodeCreated": obj({"node": ref("UpdateNode"), "key": s("The key of the node, 64 hex digits. It is in this answer and in no other: paste it at the panel of the node."),
                              "certificate_shown": nullable(s("Over HTTPS, the fingerprint the node showed; null for HTTP or a node that did not answer."))}, ["node", "key", "certificate_shown"]),
    "NodeCertificate": obj({"node": s(), "shown_sha256": s("The fingerprint the node shows now."), "certificate_sha256": nullable(s()), "certificate_confirmed": B, "matches": nullable(B)},
                           ["node", "shown_sha256", "certificate_sha256", "certificate_confirmed", "matches"]),
    "NodeCertificateConfirm": obj({"sha256": s("The fingerprint the person looked at."), "confirm": B, **PROOF}, ["sha256", "confirm", "account_password"]),
    "NodeCertificateConfirmed": obj({"node": ref("UpdateNode")}, ["node"]),
    "UpdateNodeInfo": obj({"node": ref("UpdateNode"), "version": s(), "board": s(), "product": s(), "enabled": B}, ["node", "version", "board", "product", "enabled"]),
    "NewNodeImage": obj({"image": s("The application image (`-app.bin`) in base64."), "signature": s("The text of its `.sig` file.")}, ["image", "signature"]),
    "NodeImageChecked": obj({"node": s(), "sha256": s(), "version": s(), "from_version": s(), "board": s(), "bytes": I, "expires_in_s": I},
                            ["node", "sha256", "version", "from_version", "board", "bytes", "expires_in_s"]),
    "NodeUpdateConfirm": obj({"sha256": s("The hash of the checked image."), "confirm": B, **PROOF}, ["sha256", "confirm", "account_password"]),
    "NodeUpdateSent": obj({"ok": B, "node": s(), "from_version": s(), "version": s(), "state": {"type": "string", "enum": ["restarting"]}}, ["ok", "node", "from_version", "version", "state"]),
})
NU_OFF = ["node_update_off"]
NU_NODE = NU_OFF + ["unknown_update_node", "node_unreachable", "node_update_disabled", "node_certificate_unconfirmed", "node_certificate_changed"]
NU_CERT = NU_OFF + ["unknown_update_node", "node_unreachable", "bad_update_node"]
NU_FIT = NU_NODE + ["firmware_wrong_node", "firmware_not_newer", "machine_busy", "bad_update_node", "forbidden"]
op("GET", "/node-updates", "node-update", "admin", "List the nodes that may be updated", scope="machines:manage", ok=(200, "UpdateNodeList", "application/json"),
   desc="Never shows a key. `enabled` is the switch node_update_enabled.")
op("POST", "/node-updates", "node-update", "admin", "Register a node and make its key", scope="machines:manage", body="NewUpdateNode", ok=(201, "UpdateNodeCreated", "application/json"),
   errors=NU_OFF + ["bad_update_node", "update_node_exists", *PROOF_ERRORS], desc="Only a person who logged in, with `account_password` (and `code` with the second step on). The key is shown in this answer only.",
   example={"name": "Drill node", "kind": "bungard", "board": "s3-eth", "address": "192.168.0.70:80", "machine": "bungard-1", "account_password": "the password of the login"})
op("DELETE", "/node-updates/{id}", "node-update", "admin", "Revoke the key of a node and forget it", scope="machines:manage", errors=["unknown_update_node"])
op("GET", "/node-updates/{id}/info", "node-update", "admin", "Ask a node what it runs", scope="machines:manage", ok=(200, "UpdateNodeInfo", "application/json"), errors=NU_NODE)
op("GET", "/node-updates/{id}/certificate", "node-update", "admin", "The certificate a node shows over HTTPS", scope="machines:manage", ok=(200, "NodeCertificate", "application/json"), errors=NU_CERT,
   desc="Only the TLS handshake is made; nothing is sent to the node.")
op("POST", "/node-updates/{id}/certificate", "node-update", "admin", "Confirm the certificate of a node", scope="machines:manage", body="NodeCertificateConfirm", ok=(200, "NodeCertificateConfirmed", "application/json"),
   errors=NU_CERT + ["confirm_required", "node_certificate_changed"] + list(PROOF_ERRORS),
   desc="Only a person, with `account_password` (and `code` with the second step on). The fingerprint has to be the one the node shows now. A confirmed certificate is never replaced: revoke the node and register it again.")
op("POST", "/node-updates/{id}/image", "node-update", "admin", "Check a signed image for a node", scope="machines:manage", body="NewNodeImage", ok=(200, "NodeImageChecked", "application/json"),
   errors=NU_FIT + ["bad_firmware_image", "firmware_unsigned", "too_big"],
   desc="Only a person. Checks the signature of the releases, the project and board of the image, that the node is the registered one and runs an older version, and that its machine is still. Nothing is written on the node; the image waits ten minutes for the confirmation.")
op("POST", "/node-updates/{id}/send", "node-update", "admin", "Confirm and send the checked image to the node", scope="machines:manage", body="NodeUpdateConfirm", ok=(200, "NodeUpdateSent", "application/json"),
   errors=NU_FIT + ["confirm_required", "nothing_staged", "node_update_refused"] + [e for e in PROOF_ERRORS if e != "forbidden"],
   desc="Only the person who sent the image, once, with `confirm: true`, `account_password` and, with the second step on, `code`. The machine is checked again and no job starts on it while the image is sent. On any failure the node keeps the firmware it runs.")

SCHEMAS.update({
    "PrinterStatus": obj({
        "state": {"type": "string", "enum": ["unknown", "idle", "preparing", "printing", "paused", "finished", "failed", "cancelled", "error", "emergency"]},
        "raw": s("The word the printer used."),
        "temperatures": arr(obj({"name": {"type": "string", "enum": ["nozzle", "bed", "chamber"]}, "current_c": nullable(N), "target_c": nullable(N)}, ["name", "current_c", "target_c"])),
        "progress_pct": nullable(N), "remaining_s": nullable(I), "remaining_estimated": B, "layer": nullable(I), "layers": nullable(I), "job_name": S,
        "alerts": arr(obj({"source": {"type": "string", "enum": ["hms", "print", "firmware"]}, "severity": {"type": "string", "enum": ["error", "warning", "info"]}, "code": S, "message": S}, ["source", "severity", "code", "message"])),
        "camera": nullable(obj({"present": B}, ["present"])),
    }, ["state", "raw", "temperatures", "progress_pct", "remaining_s", "remaining_estimated", "layer", "layers", "job_name", "alerts", "camera"],
        description="What a printer said last. A value the printer did not say, or one that cannot be right, is null: never zero."),
    "Printer": obj({
        "id": S, "name": S, "family": {"type": "string", "enum": ["bambu_lan", "moonraker"]}, "link": {"type": "string", "enum": ["sim", "lan"]}, "address": S,
        "serial": s("Shortened to its last four characters."), "fingerprint": S, "secret": s("`***` when the printer has an access code or key, empty when it has none; it is never shown."),
        "enabled": B, "health": {"type": "string", "enum": ["disabled", "off", "unknown", "online", "stale", "offline", "refused", "untrusted", "bad_report"]},
        "current": B, "status": nullable(ref("PrinterStatus")), "capabilities": arr(S), "control": {"type": "boolean", "description": "Always false: the server cannot ask a printer to do anything."},
        "age_s": nullable(I), "polls": obj({"ok": I, "failed": I}, ["ok", "failed"]), "last_error": S,
        "certificate_seen": s("The fingerprint of the certificate a printer showed, when it was refused for it."),
        "evidence": {"type": "string", "enum": ["simulator", "unvalidated"]}, "simulator_only": B,
        "origin": {"type": "string", "enum": ["list", "machine"], "description": "Only while the switch `printers_machines_view` is on: where the entry is from."},
        "machine": s("The id of the machine of a plugin, for an entry whose origin is machine."),
    }, ["id", "name", "family", "link", "address", "serial", "secret", "enabled", "health", "current", "status", "capabilities", "control", "polls", "last_error", "evidence"]),
    "PrinterList": obj({
        "schema": s("`eh3d.printers.status/1`."), "read_only": B, "printers": arr(ref("Printer")), "summary": {"type": "object", "additionalProperties": True},
        "limits": obj({"max": I, "poll_s": I, "stale_s": I, "timeout_s": I, "families": arr(S), "links": arr(S)}, ["max", "poll_s", "stale_s", "timeout_s", "families", "links"]),
    }, ["schema", "read_only", "printers", "summary", "limits"]),
    "NewPrinter": obj({
        "id": s("Lowercase letters, digits and hyphens (up to 32); empty: the server gives `printer-<n>`."), "name": s(),
        "family": {"type": "string", "enum": ["bambu_lan", "moonraker"]}, "link": {"type": "string", "enum": ["sim", "lan"]},
        "address": s("`host` or `host:port`; empty for a simulated printer."), "serial": s("The serial of a Bambu printer."),
        "fingerprint": s("The SHA-256 of the certificate of a Bambu printer; empty until a person pins it."),
        "secret": s("The access code (Bambu) or API key (Moonraker); it is kept apart and never shown."), "enabled": B,
    }, ["name", "family", "link"]),
    "PrinterChange": obj({"name": s(), "address": s(), "serial": s("A value that starts with `***` keeps the serial."), "fingerprint": s(), "secret": s("`***` keeps the secret."), "enabled": B}),
})
PRINTERS_OFF = ["printers_off"]
op("GET", "/printers", "printers", "viewer", "List the printers and their state", scope="machines:view", ok=(200, "PrinterList", "application/json"), errors=PRINTERS_OFF,
   desc="What the poller read last; no connection is opened by this request.")
op("POST", "/printers", "printers", "admin", "Register a printer in the list of the server", scope="machines:manage", body="NewPrinter", ok=(201, "Printer", "application/json"),
   errors=PRINTERS_OFF + ["bad_request", "bad_printer", "printer_exists", "printers_full"],
   example={"name": "Printer by the window", "family": "bambu_lan", "link": "sim"})
op("GET", "/printers/{id}", "printers", "viewer", "Read the state of a printer", scope="machines:view", ok=(200, "Printer", "application/json"), errors=PRINTERS_OFF + ["unknown_printer"])
SCHEMAS.update({
    "PrinterAccess": obj({
        "schema": s("`eh3d.printers.access/1`."), "read_only": B, "printer": S, "name": S,
        "lang": {"type": "string", "enum": ["en", "es", "de", "fr", "it", "ja", "zh", "pt-PT"]},
        "state": S, "summary": s("One sentence: the state, the progress and the time left, in the language asked for."),
        "urgency": {"type": "string", "enum": ["none", "info", "attention", "urgent"]},
        "sound": {"type": "string", "enum": ["none", "soft", "alarm"], "description": "The sound a client may play. The server plays nothing."},
        "speak": s("What a voice may read; empty while nothing needs attention."), "large_text": {"type": "boolean", "description": "A hint to show the text large."},
        "voice": obj({"offered": {"type": "boolean", "description": "True while the switch `voice_engine` is on and `voice_program` is set: `GET /printers/{id}/access/voice` then gives `speak` as speech."}}, ["offered"]),
        "alerts": arr(obj({
            "source": S, "code": S, "severity": {"type": "string", "enum": ["error", "warning", "info"]},
            "urgency": {"type": "string", "enum": ["none", "info", "attention", "urgent"]}, "sound": {"type": "string", "enum": ["none", "soft", "alarm"]},
            "plain": s("The alert in plain words, general for the part of the printer and how serious it is."), "detail": s("What the printer said in words, when it did."),
        }, ["source", "code", "severity", "urgency", "sound", "plain", "detail"])),
        "translations_reviewed": {"type": "boolean", "description": "Always false: no native speaker has reviewed the texts."},
    }, ["schema", "read_only", "printer", "lang", "state", "summary", "urgency", "sound", "speak", "large_text", "alerts", "translations_reviewed"]),
    "PrinterHistory": obj({
        "schema": s("`eh3d.printers.history/1`."), "read_only": B, "printer": S, "kept": {"type": "integer", "description": "The most events the server keeps in all."},
        "events": arr(obj({
            "at_unix": I, "printer": S, "kind": {"type": "string", "enum": ["started", "paused", "resumed", "finished", "failed", "cancelled", "error", "emergency"]},
            "job_name": S, "alerts": arr(S),
        }, ["at_unix", "printer", "kind", "job_name", "alerts"])),
    }, ["schema", "read_only", "printer", "kept", "events"]),
})
op("GET", "/printers/{id}/access", "printers", "viewer", "Read the state of a printer in plain words", scope="machines:view", ok=(200, "PrinterAccess", "application/json"),
   errors=PRINTERS_OFF + ["bad_request", "unknown_printer"], query=[q("lang", S, "One of `en`, `es`, `de`, `fr`, `it`, `ja`, `zh`, `pt-PT` (English when left out).")],
   desc="The state, the progress and each alert in plain words, how urgent it is, and the sound and the voice a client may use. Nothing is asked of the printer.")
op("GET", "/printers/{id}/access/voice", "printers", "viewer", "Hear the notice of a printer", scope="machines:view", ok=(200, {"type": "string", "format": "binary"}, "audio/wav"),
   errors=PRINTERS_OFF + ["bad_request", "unknown_printer", "voice_off", "voice_failed", "queue_full"], query=[q("lang", S, "One of `en`, `es`, `de`, `fr`, `it`, `ja`, `zh`, `pt-PT` (English when left out).")],
   desc="The `speak` text of `GET /printers/{id}/access`, read aloud by the voice program of the server (`voice_program`) and given as a WAV; `204` with no body while nothing urgent needs saying. Off until the switch `voice_engine` of the security page is on and a program is set (`409 voice_off`); the server speaks nothing by itself. A client may also use the sound and the text, or its own voice.")
op("GET", "/printers/{id}/history", "printers", "viewer", "Read how the prints of a printer went", scope="machines:view", ok=(200, "PrinterHistory", "application/json"),
   errors=PRINTERS_OFF + ["unknown_printer"], query=[q("limit", I, "1 to 200; 50 when left out.")],
   desc="When each print started, paused, went on and how it ended, the newest first, written by the server from what the printer said. Only the printers of the list have one.")
op("PUT", "/printers/{id}", "printers", "admin", "Change a printer of the list", scope="machines:manage", body="PrinterChange", ok=(200, "Printer", "application/json"),
   errors=PRINTERS_OFF + ["bad_request", "printer_is_machine", "unknown_printer", "bad_printer", "printer_exists"], desc="Changes what the server keeps; nothing is sent to the printer. What is left out stays.")
op("DELETE", "/printers/{id}", "printers", "admin", "Remove a printer from the list", scope="machines:manage", errors=PRINTERS_OFF + ["printer_is_machine", "unknown_printer"])

# -- the project files of a folder (eh3d_project::projectlist)
FOLDER_NOTE = {"type": "string", "enum": ["unknown", "sealed", "encrypted", "signed", "out_of_date"]}
SCHEMAS.update({
    "FolderBranch": obj({
        "id": s("The name of the branch."), "app": s("The program that wrote it (`-` without a record)."), "format": S, "app_version": S,
        "files": {"type": "integer", "description": "The number of files of the branch."}, "hash": s("The content hash."),
        "codes": {"type": "array", "items": FOLDER_NOTE, "description": "What is worth saying about the branch, as codes: a client says them in its own language and shows a code it does not know as it is."},
    }, ["id", "app", "format", "app_version", "files", "hash", "codes"]),
    "FolderProject": obj({
        "file": s("The name of the file, without any folder."), "name": s("The name of the project, from the file."), "id": s("The identifier of the project, from the file."),
        "branches": arr(ref("FolderBranch")), "warnings": arr(S),
        "error": obj({"code": s("`EH3D-PKG-0NN`, or `EH3D-PKG-000` when the refusal carries none."), "message": s("In English, for a log.")}, ["code", "message"],
                     description="Present, with `file` only, for a file that could not be read."),
    }, ["file"]),
    "FolderProjectList": obj({
        "schema": s("`eh3d.project-list/1`."), "truncated": {"type": "boolean", "description": "True when the folder holds more than 500 projects: the first 500 by name are listed."},
        "projects": arr(ref("FolderProject")),
    }, ["schema", "truncated", "projects"]),
    "FolderBranches": obj({
        "schema": s("`eh3d.project-list/1`."), "id": S, "name": S, "branches": arr(ref("FolderBranch")), "warnings": arr(S),
    }, ["schema", "id", "name", "branches", "warnings"]),
})
FOLDER_ERR = ["project_folder_off", "project_folder_unreadable", "queue_full"]
op("GET", "/folder-projects", "folder-projects", "viewer", "List the project files of the folder of the server", scope="projects:read", ok=(200, "FolderProjectList", "application/json"),
   errors=FOLDER_ERR,
   desc="The `.eh3d` files directly in the folder named by `project_folder` of `server.cfg` (no sub-folder, no link), by file name, at most 500, each with its name, identifier, branches and warnings, or with the error code when the file cannot be read. "
        "No path of the disk and no content of any file is given, and a branch that is encrypted is listed without being opened. Off while `project_folder` is empty (`409 project_folder_off`). Every login that reads projects sees the same list. These files are not the projects of the store of the applications (`/apps/{app}/projects`).")
op("GET", "/folder-projects/{id}/branches", "folder-projects", "viewer", "List the branches of one project file of the folder", scope="projects:read", ok=(200, "FolderBranches", "application/json"),
   errors=FOLDER_ERR + ["bad_request", "unknown_project"],
   desc="The branches of the project whose identifier (the one inside the file, never a file name or a path) is `{id}`: up to 200 characters with no control characters. The first file by name when two files carry the same identifier.")

# -- tasks
TASK_OFF = ["tasks_off"]
op("GET", "/tasks/kinds", "tasks", "viewer", "The kinds of task and whether this build has an engine for each", scope="tasks:read", ok=(200, "TaskKinds", "application/json"), errors=TASK_OFF)
op("POST", "/tasks", "tasks", "operator", "Make a task", scope="tasks:run", body="NewTask", ok=(201, "Task", "application/json"), ok_desc="The task (also for a repeated idempotency key).",
   errors=TASK_OFF + ["bad_name", "bad_params", "unknown_kind", "engine_missing", "no_project", "too_big", "queue_full", "quota", "idempotency_conflict"],
   desc="A task has no effect on any machine, ever.", example={"kind": "server.selftest", "name": "check", "params": {"steps": 3}})
op("GET", "/tasks", "tasks", "viewer", "List the tasks the caller may see, newest first", scope="tasks:read", ok=(200, arr(ref("Task")), "application/json"), errors=TASK_OFF,
   query=[q("state", S, "Only the tasks in this state."), q("kind", S, "Only the tasks of this kind.")])
op("GET", "/tasks/{id}", "tasks", "viewer", "Read a task with its result", scope="tasks:read", ok=(200, "Task", "application/json"), errors=TASK_OFF + ["unknown_task"])
op("POST", "/tasks/{id}/cancel", "tasks", "operator", "Cancel a task", scope="tasks:run", ok=(200, "TaskCancel", "application/json"), errors=TASK_OFF + ["unknown_task"],
   desc="Allowed to the owner and the administrators. `accepted` is false for a task that had already finished.")
op("DELETE", "/tasks/{id}", "tasks", "operator", "Remove a finished task", scope="tasks:run", errors=TASK_OFF + ["unknown_task", "task_active"], desc="Allowed to the owner and the administrators.")

# -- artifacts, blobs, uploads
ART_ERR = ["unknown_artifact"]
op("GET", "/artifacts", "artifacts", "viewer", "List the artifacts the caller can see, newest first", scope="artifacts:read", ok=(200, arr(ref("ArtifactMeta")), "application/json"),
   query=[q("format", S, "Only this media type."), q("result_type", S, "Only this result type (T1 to T7).")])
op("POST", "/artifacts", "artifacts", "operator", "Keep a file as an artifact", scope="artifacts:write", body="NewArtifact", ok=(201, "ArtifactCreated", "application/json"),
   errors=["bad_artifact", "too_big", "store_full", "blob_damaged"], desc="The bytes are limited by `max_body_mb` (the request) and `max_upload_mb`; larger files go by an upload.",
   example={"name": "board.phoenixproj", "format": "application/x-phoenixproj", "data_base64": "aGVsbG8="})
op("POST", "/artifacts/verify", "artifacts", "admin", "Read every blob again against its hash", scope="artifacts:read", ok=(200, "VerifyResult", "application/json"))
op("GET", "/artifacts/{id}", "artifacts", "viewer", "The bytes of an artifact, streamed", scope="artifacts:read",
   ok=(200, {"type": "string", "format": "binary"}, "application/octet-stream"), ok_desc="The bytes; `x-eh3d-blob-sha256` and `x-eh3d-format` say the hash and the format.",
   errors=ART_ERR + ["blob_damaged"])
op("DELETE", "/artifacts/{id}", "artifacts", "admin", "Remove an artifact", scope="artifacts:write", errors=ART_ERR + ["artifact_in_use"],
   desc="The blob goes too when no record points to it any more.")
op("GET", "/artifacts/{id}/meta", "artifacts", "viewer", "The record of an artifact", scope="artifacts:read", ok=(200, "ArtifactMeta", "application/json"), errors=ART_ERR)
op("PUT", "/artifacts/{id}/retention", "artifacts", "admin", "Set how long an artifact is kept", scope="artifacts:write", body="RetentionChange", errors=ART_ERR + ["bad_request"],
   example={"retention": "pinned"})
op("HEAD", "/blobs/{sha}", "artifacts", "viewer", "Ask whether the caller can see bytes with this hash", scope="artifacts:read",
   ok=(200, None, None), ok_desc="An artifact the caller can see points to bytes with this hash.",
   responses={"404": {"description": "No such bytes for this caller (the same as for a hash nobody holds). No body."}})
op("POST", "/uploads", "artifacts", "operator", "Begin an upload in parts", scope="artifacts:write", body="NewUpload", ok=(201, "UploadCreated", "application/json"),
   errors=["too_big", "bad_upload", "quota", "store_full"])
op("PUT", "/uploads/{id}", "artifacts", "operator", "Send a part of an upload", scope="artifacts:write", body={"type": "string", "format": "binary"},
   body_media="application/octet-stream", ok=(200, "UploadProgress", "application/json"), errors=["unknown_upload", "upload_conflict", "bad_upload"],
   query=[q("offset", {"type": "integer", "minimum": 0}, "Where the part starts, in bytes.", True)],
   desc="Parts may come at any place and in any order. Allowed to the owner of the upload.")
op("DELETE", "/uploads/{id}", "artifacts", "operator", "Throw an upload away", scope="artifacts:write", errors=["unknown_upload"], desc="Allowed to the owner of the upload.")
op("POST", "/uploads/{id}/complete", "artifacts", "operator", "Finish an upload and make its artifact", scope="artifacts:write", body="UploadComplete",
   ok=(201, "ArtifactCreated", "application/json"), errors=["unknown_upload", "upload_incomplete", "hash_mismatch", "bad_artifact", "store_full"],
   desc="Allowed to the owner of the upload. A hash that is not the declared one discards the upload.")

# -- projects and sharing
PRJ_ERR = ["unknown_project"]
op("GET", "/projects", "projects", "viewer", "List the projects the caller sees", scope="projects:read", ok=(200, arr(ref("Project")), "application/json"),
   desc="Newest first. Without `limit` the whole list is given.",
   query=[q("limit", {"type": "integer", "minimum": 1, "maximum": 500}, "Projects per page."), q("offset", {"type": "integer", "minimum": 0}, "Projects to skip."),
          q("withdrawn", {"type": "boolean"}, "Show the withdrawn revisions too.")])
op("POST", "/projects", "projects", "operator", "Make a project", scope="projects:write", body="NewProject", ok=(201, "Project", "application/json"), errors=["bad_name"],
   example={"name": "front panel"})
op("GET", "/projects/{id}", "projects", "viewer", "Read a project with its revisions", scope="projects:read", ok=(200, "Project", "application/json"), errors=PRJ_ERR,
   query=[q("withdrawn", {"type": "boolean"}, "Show the withdrawn revisions too.")])
op("DELETE", "/projects/{id}", "projects", "operator", "Hide a project", scope="projects:write", errors=PRJ_ERR, desc="Allowed to the owner and the administrators; the revisions stay until a purge.")
op("POST", "/projects/{id}/purge", "projects", "admin", "Remove a hidden project for good", scope="projects:write", errors=PRJ_ERR)
op("POST", "/projects/{id}/revisions", "projects", "operator", "Add a revision", scope="projects:write", body="NewRevision", ok=(201, "Revision", "application/json"),
   errors=PRJ_ERR + ["stale_parent", "unknown_artifact", "revision_withdrawn"], desc="Needs write access to the project. `parent` must still be the last revision in force.",
   example={"artifact_id": "a-0190", "parent": 0})
op("POST", "/projects/{id}/revisions/{number}/withdraw", "projects", "operator", "Withdraw a revision", scope="projects:write", ok=(200, "Revision", "application/json"),
   errors=PRJ_ERR + ["unknown_revision"], desc="Allowed to the owner and the administrators. The file is kept; the revision is hidden and nothing new may be made from it.")
op("POST", "/projects/{id}/revisions/{number}/restore", "projects", "operator", "Restore a withdrawn revision", scope="projects:write", ok=(200, "Revision", "application/json"),
   errors=PRJ_ERR + ["unknown_revision"], desc="Allowed to the owner and the administrators.")
op("POST", "/projects/{id}/shares", "projects", "operator", "Share a project with one person or token", scope="projects:write", body="NewShare",
   errors=PRJ_ERR + ["unknown_user", "unknown_token", "bad_share", "shares_off"], desc="Allowed to the owner and the administrators.", example={"user": "ana", "access": "read"})
op("DELETE", "/projects/{id}/shares/{who}", "projects", "operator", "Take a sharing back", scope="projects:write", errors=PRJ_ERR + ["shares_off"],
   desc="Allowed to the owner and the administrators.")
op("GET", "/artifacts/{id}/shares", "projects", "viewer", "Who an artifact is shared with", scope="artifacts:read", ok=(200, arr(ref("Share")), "application/json"), errors=ART_ERR,
   desc="Only for the owner and the administrators.")
op("POST", "/artifacts/{id}/shares", "projects", "operator", "Share an artifact for reading", scope="artifacts:write", body="NewShare",
   errors=ART_ERR + ["unknown_user", "unknown_token", "bad_share", "shares_off"], desc="Allowed to the owner and the administrators; the access is `read`.")
op("DELETE", "/artifacts/{id}/shares/{who}", "projects", "operator", "Take the sharing of an artifact back", scope="artifacts:write", errors=ART_ERR + ["shares_off"],
   desc="Allowed to the owner and the administrators.")

# -- the project store of every application (docs/PROJECT_STORE.md)
SCHEMAS.update({
    "StoreFile": obj({"name": s(), "version": I, "sha256": s(), "size": I, "at": I, "by": s()}, ["name", "version", "sha256", "size"],
                     description="The current version of a file of a project."),
    "StoreLock": obj({"holder": s(), "since": I, "expires": I}, ["holder", "expires"], description="Who is editing the project and until when (seconds since 1970)."),
    "StoreProject": obj({
        "id": s(), "app": s(), "name": s(), "owner": s(), "created": I, "updated": I, "etag": s("Also the `ETag` header."), "deleted": B, "bytes": I,
        "lock": nullable(ref("StoreLock")), "files": arr(ref("StoreFile")),
    }, ["id", "app", "name", "owner", "etag", "files"]),
    "StoreProjectSummary": obj({
        "id": s(), "app": s(), "name": s(), "owner": s(), "created": I, "updated": I, "etag": s(), "deleted": B, "files": I, "locked": B,
    }, ["id", "app", "name", "owner", "etag"]),
    "StoreProjectPage": obj({"total": I, "offset": I, "limit": I, "items": arr(ref("StoreProjectSummary"))}, ["total", "offset", "limit", "items"]),
    "StoreFiles": obj({"files": arr(ref("StoreFile"))}, ["files"]),
    "StoreVersion": obj({"version": I, "sha256": s(), "size": I, "at": I, "by": s(), "comment": s()}, ["version", "sha256", "size"],
                        description="One version of a file: its number, the SHA-256 of its bytes (also its tag) and who wrote it."),
    "StoreVersionList": obj({"name": s(), "versions": arr(ref("StoreVersion"))}, ["name", "versions"], description="The newest version first."),
    "StoreWriteResult": {"allOf": [ref("StoreVersion"), obj({"name": s(), "unchanged": B}, ["name", "unchanged"], extra=True)],
                         "description": "The version written; `unchanged` is true when the bytes were those of the current version and no version was made."},
    "StoreLockState": obj({"lock": nullable(ref("StoreLock"))}, ["lock"]),
    "StoreImportResult": obj({
        "imported": I, "unchanged": I,
        "files": arr(obj({"name": s(), "version": I, "unchanged": B}, ["name", "version", "unchanged"])),
    }, ["imported", "unchanged", "files"]),
})

BINARY = {"type": "string", "format": "binary"}
STORE_ERR = ["bad_app", "unknown_project"]
FILE_Q = q("name", S, "The name of the file in the project, with its folders (`layers/top.gbr`).", True)
STORE = "/apps/{app}/projects"
op("GET", STORE, "store", "viewer", "List the projects of an application", scope="projects:read", ok=(200, "StoreProjectPage", "application/json"), errors=["bad_app"],
   query=[q("q", S, "Keep the projects whose name has this text, in any letter case."), q("limit", {"type": "integer", "minimum": 1, "maximum": 500}, "Projects per page (50)."),
          q("offset", {"type": "integer", "minimum": 0}, "Projects to skip.")],
   desc="The projects the caller sees (its own and, for an administrator, all; with `project_shared` every project of the application), the last changed first.")
op("POST", STORE, "store", "operator", "Make a project of an application", scope="projects:write", body="NewProject", ok=(201, "StoreProject", "application/json"),
   errors=["bad_app", "bad_name", "project_quota"], desc="The caller is the owner. The answer carries the `ETag` of the project.", example={"name": "front panel"})
op("GET", STORE + "/{id}", "store", "viewer", "Read a project with its files", scope="projects:read", ok=(200, "StoreProject", "application/json"), errors=STORE_ERR,
   desc="With the `ETag` of the project in the header.")
op("PUT", STORE + "/{id}", "store", "operator", "Rename a project", scope="projects:write", body="NewProject", ok=(200, "StoreProject", "application/json"),
   errors=STORE_ERR + ["bad_name", "locked", "precondition_required", "precondition_failed"],
   desc="Needs `If-Match` with the `ETag` of the project (unless `project_require_if_match` is off). Refused while somebody else holds the lock.", example={"name": "front panel v2"})
op("DELETE", STORE + "/{id}", "store", "operator", "Hide a project", scope="projects:write", errors=STORE_ERR + ["forbidden", "locked"],
   desc="Allowed to the owner and the administrators; the files stay until an administrator purges it.")
op("POST", STORE + "/{id}/purge", "store", "admin", "Remove a hidden project for good", scope="projects:write", errors=STORE_ERR,
   desc="Only a project that was hidden; its files go with it. Audited.")
op("GET", STORE + "/{id}/files", "store", "viewer", "List the files of a project", scope="projects:read", ok=(200, "StoreFiles", "application/json"), errors=STORE_ERR,
   desc="The current version of each file, by name. With the `ETag` of the project in the header.")
op("GET", STORE + "/{id}/files/content", "store", "viewer", "Read a file", scope="projects:read", ok=(200, BINARY, "application/octet-stream"),
   errors=STORE_ERR + ["unknown_file", "unknown_version", "blob_damaged", "sources_admin_only"],
   query=[FILE_Q, q("version", {"type": "integer", "minimum": 1}, "An older version (the current one without it).")],
   desc="The bytes are read and checked against their SHA-256 every time (`500 blob_damaged` if they changed on the disk). The header `ETag` is the SHA-256 of the version and `X-Eh3d-Version` its number.")
op("PUT", STORE + "/{id}/files/content", "store", "operator", "Write a file as a new version", scope="projects:write", body=BINARY, body_media="application/octet-stream",
   ok=(200, "StoreWriteResult", "application/json"), ok_desc="The bytes were those of the current version: nothing was written. A new version answers 201.",
   errors=STORE_ERR + ["bad_filename", "file_too_big", "project_quota", "locked", "precondition_required", "precondition_failed", "too_big", "storage"],
   query=[FILE_Q, q("comment", S, "A note kept with the version (up to 200 characters).")],
   desc="Never overwrites: every change of the bytes is a new version. A file that exists needs `If-Match` with the SHA-256 of the version the new bytes were made from "
        "(`428 precondition_required` without it, `412 precondition_failed` if it is not the current one); a new file takes none. Answers `201` for a new version and `200` when nothing changed.")
op("DELETE", STORE + "/{id}/files/content", "store", "operator", "Remove a file from the list", scope="projects:write", errors=STORE_ERR + ["unknown_file", "locked", "precondition_required", "precondition_failed"],
   query=[FILE_Q], desc="Needs `If-Match` like a write. The versions stay and a later write brings the file back.")
op("GET", STORE + "/{id}/files/versions", "store", "viewer", "List the versions of a file", scope="projects:read", ok=(200, "StoreVersionList", "application/json"),
   errors=STORE_ERR + ["unknown_file"], query=[FILE_Q])
op("GET", STORE + "/{id}/lock", "store", "viewer", "See who is editing a project", scope="projects:read", ok=(200, "StoreLockState", "application/json"), errors=STORE_ERR)
op("PUT", STORE + "/{id}/lock", "store", "operator", "Take or renew the editing lock of a project", scope="projects:write", ok=(200, "StoreLockState", "application/json"),
   errors=STORE_ERR + ["locked"], query=[q("ttl_s", {"type": "integer", "minimum": 1}, "How long, in seconds; at most `project_lock_ttl_s`.")],
   desc="Refused with `423 locked` while somebody else holds a lock that has not expired. The holder renews it by calling again. While it lasts the others cannot write.")
op("DELETE", STORE + "/{id}/lock", "store", "operator", "Let the editing lock go", scope="projects:write", errors=STORE_ERR + ["locked", "not_locked"],
   query=[q("force", B, "An administrator takes the lock away from somebody else.")])
op("POST", STORE + "/{id}/import", "store", "operator", "Import an .eh3dproj container into a project", scope="projects:write", body=BINARY, body_media="application/octet-stream",
   ok=(200, "StoreImportResult", "application/json"),
   errors=STORE_ERR + ["bad_container", "bad_filename", "file_too_big", "project_quota", "locked", "too_big", "precondition_required", "precondition_failed"],
   desc="A project that has or had files needs `If-Match` with the `ETag` of the project (unless `project_require_if_match` is off): `428 precondition_required` without it, `412 precondition_failed` when the project changed since it was read. "
        "The answer carries the new `ETag`. The container is opened with the bounds of the container library of EH3D-COMMON (names, sizes, integrity record) as 1.0 or 1.1, and every entry becomes a new version of the file of that name; "
        "the entries that did not change make none. Everything or nothing.")
op("GET", STORE + "/{id}/export", "store", "viewer", "Export a project as an .eh3dproj container", scope="projects:read", ok=(200, BINARY, "application/zip"),
   errors=STORE_ERR + ["bad_container", "blob_damaged", "sources_admin_only"], query=[q("spec", {"type": "string", "enum": ["1.0", "1.1"]}, "The version of the container (1.0 first, then 1.1, without it).")],
   desc="The current files, each checked against its hash, in a container with its integrity record. The project has to hold the `project.json` of the format.")

# -- fabrication (docs/FABRICATION.md)
SCHEMAS.update({
    "FabricationBranchSummary": obj({
        "id": S, "manufacture": B, "files": I, "bytes": I, "encrypted": B, "sealed": B, "record": B, "inventory": B, "lots": arr(S),
    }, ["id", "manufacture", "files", "bytes", "encrypted", "sealed", "record", "inventory", "lots"]),
    "FabricationFinding": obj({"level": {"type": "string", "enum": ["error", "warning"]}, "code": s("`EH3D-PKG-0NN`."), "detail": S, "branch": nullable(S)}, ["level", "code", "detail"]),
    "FabricationProfile": obj({"profile": S, "branches": arr(S, description="`*`: every branch.")}, ["profile", "branches"]),
    "FabricationOverview": obj({
        "file": S, "tag": s("The SHA-256 of the version read; also the `ETag`."), "project_id": S, "name": S, "units": S, "signed": B,
        "branches": arr(ref("FabricationBranchSummary")), "findings": arr(ref("FabricationFinding")), "profiles": arr(ref("FabricationProfile"), description="The five profiles of the suite."),
    }, ["file", "tag", "project_id", "name", "branches", "findings", "profiles"]),
    "FabricationNew": obj({"name": s(maxLength=200), "units": s("`millimetres` when left out.")}, ["name"]),
    "FabricationBranch": obj({
        "branch": S, "tag": S, "exists": B, "encrypted": B,
        "files": arr(obj({"name": S, "size": I, "sha256": S}, ["name", "size", "sha256"])),
        "record": {"description": "The record of the branch (`<branch>.json`) as the specification defines it; `null` when there is none or the branch is encrypted."},
        "lots": {"type": "object", "additionalProperties": True, "description": "`production` only: by lot, `record`, `units` and `issues`."},
        "warnings": arr(S, description="The warnings of the inventory of licences."),
        "signature_removed": {"type": "boolean", "description": "After a write: the signature of the project was dropped."},
    }, ["branch", "tag", "exists", "encrypted", "files", "record", "warnings"]),
    "FabricationBranchWrite": obj({
        "record": {"type": "object", "additionalProperties": True, "description": "Replaces the record of the branch; left out keeps the one there is."},
        "files": {"type": "object", "additionalProperties": S, "description": "Files to add or replace, by their name inside the branch, in base64."},
        "remove": arr(S, description="Files to take out."),
    }),
    "FabricationExport": obj({
        "profile": {"oneOf": [s("`pcb-fab`, `assembly`, `ems`, `developer` or `return`."), ref("FabricationProfile")]},
        "include": arr(S), "exclude": arr(S), "mark": arr({"type": "string", "enum": ["code", "cad", "origin"]}, description="Sources marked by hand; an administrator only."),
        "revision": s(maxLength=200), "created": s(maxLength=200),
    }, ["profile"]),
    "FabricationPrepare": obj({
        "profile": {"oneOf": [S, ref("FabricationProfile")]}, "include": arr(S), "exclude": arr(S), "mark": arr(S), "revision": S, "created": S,
        "public_key": s("The Ed25519 public key of the owner, 64 hexadecimal digits."),
        "encrypt": {"type": "object", "additionalProperties": S, "description": "Passwords (12 characters or more) of branches of the package to encrypt; not common, firmware or production."},
    }, ["profile", "public_key"]),
    "FabricationPlan": obj({"tag": S, "files": arr(obj({"name": S, "size": I}, ["name", "size"])), "left_out": arr(S), "warnings": arr(S)}, ["files", "left_out", "warnings"]),
    "FabricationPrepared": obj({
        "export_id": S, "algorithm": S, "key_id": S, "to_sign": s("Base64 of the bytes to sign with Ed25519."), "expires_s": I,
        "files": arr(obj({"name": S, "size": I}, ["name", "size"])), "left_out": arr(S), "warnings": arr(S),
    }, ["export_id", "algorithm", "key_id", "to_sign", "expires_s", "files", "left_out", "warnings"]),
    "FabricationSign": obj({"export_id": S, "signature": s("The signature, 128 hexadecimal digits.")}, ["export_id", "signature"]),
    "FabricationLot": obj({"lot": S, "units": I, "failed": I, "notes": arr(S), "signature": nullable(S), "present": B, "conflict": B},
                          ["lot", "units", "failed", "notes", "present", "conflict"]),
    "FabricationReturn": obj({
        "tag": S, "lots": arr(ref("FabricationLot")), "note_warning": nullable(S), "imported": I, "signature_removed": B,
        "verified": {"type": "boolean", "description": "A signature of the results verifies against the given key."},
    }, ["tag", "lots"]),
})
FAB = "/apps/{app}/projects/{id}/fabrication"
FAB_ERR = STORE_ERR + ["fabrication_off", "bad_fabrication_file", "unknown_file", "fabrication_refused", "blob_damaged", "storage", "queue_full"]
FAB_WRITE = ["locked", "file_too_big", "project_quota", "precondition_required", "precondition_failed"]
FAB_Q = q("file", S, "The name of the `.eh3d` file of the project (`product.eh3d`).", True)
PUBKEY_Q = q("pubkey", S, "The Ed25519 public key that checks the signature of a lot, 64 hexadecimal digits.")
op("GET", FAB, "store", "viewer", "Read the branches of an .eh3d file of a project", scope="projects:read", ok=(200, "FabricationOverview", "application/json"), errors=FAB_ERR, query=[FAB_Q])
op("POST", FAB, "store", "operator", "Make an empty .eh3d file in a project", scope="projects:write", body="FabricationNew", ok=(201, "FabricationOverview", "application/json"),
   errors=FAB_ERR + ["fabrication_file_exists", "bad_name"] + FAB_WRITE, query=[FAB_Q], example={"name": "panel"})
op("GET", FAB + "/branches/{branch}", "store", "viewer", "Read a branch of manufacture", scope="projects:read", ok=(200, "FabricationBranch", "application/json"),
   errors=FAB_ERR + ["unknown_fabrication_branch"], query=[FAB_Q])
op("PUT", FAB + "/branches/{branch}", "store", "operator", "Write a branch of manufacture", scope="projects:write", body="FabricationBranchWrite", ok=(200, "FabricationBranch", "application/json"),
   errors=FAB_ERR + FAB_WRITE + ["unknown_fabrication_branch", "production_by_import", "bad_filename", "too_big"], query=[FAB_Q],
   desc="`If-Match` names the version of the file read. `production` is written by importing results only. Private keys are refused.")
op("GET", FAB + "/branches/{branch}/content", "store", "viewer", "Download one file of a branch", scope="projects:read", ok=(200, BINARY, "application/octet-stream"),
   errors=FAB_ERR + ["unknown_fabrication_branch", "sources_admin_only"], query=[FAB_Q, q("name", S, "The name of the file inside the branch.", True)])
op("POST", FAB + "/export/plan", "store", "viewer", "See what a package for a factory would hold", scope="projects:read", body="FabricationExport", ok=(200, "FabricationPlan", "application/json"),
   errors=FAB_ERR + ["forbidden"], query=[FAB_Q], desc="Writes nothing. The developer profile and the marked sources are for an administrator.", example={"profile": "ems"})
op("POST", FAB + "/export/prepare", "store", "operator", "Make a package and give the bytes to sign", scope="projects:write", body="FabricationPrepare", ok=(200, "FabricationPrepared", "application/json"),
   errors=FAB_ERR + ["forbidden", "https_required_for_passwords"], query=[FAB_Q], desc="The passwords of `encrypt` are taken only through HTTPS or from the computer of the server. The private key is never sent. The package waits for its signature for ten minutes; at most four wait at once.")
op("POST", FAB + "/export/sign", "store", "operator", "Sign a prepared package and download it", scope="projects:write", body="FabricationSign", ok=(200, BINARY, "application/zip"),
   errors=STORE_ERR + ["fabrication_off", "unknown_fabrication_export", "bad_fabrication_signature", "fabrication_refused", "storage", "queue_full"],
   desc="Only for who prepared it. A wrong signature keeps the package waiting.")
UNSIGNED_Q = q("accept_unsigned", B, "Take results without a signature that verifies. Administrator only; off unless sent; recorded in the audit.")
op("POST", FAB + "/results/inspect", "store", "operator", "Check the return of a factory without writing", scope="projects:write", body=BINARY, body_media="application/octet-stream",
   ok=(200, "FabricationReturn", "application/json"), errors=FAB_ERR + ["fabrication_other_project", "bad_fabrication_signature", "fabrication_results_unverified", "forbidden", "too_big"], query=[FAB_Q, PUBKEY_Q, UNSIGNED_Q])
op("POST", FAB + "/results", "store", "operator", "Import the lots of the return of a factory", scope="projects:write", body=BINARY, body_media="application/octet-stream",
   ok=(200, "FabricationReturn", "application/json"), errors=FAB_ERR + FAB_WRITE + ["fabrication_other_project", "fabrication_lot_conflict", "bad_fabrication_signature", "fabrication_results_unverified", "forbidden", "too_big"],
   query=[FAB_Q, PUBKEY_Q, UNSIGNED_Q, q("replace", B, "Replace a lot that is there with other content; a person has agreed.")],
   desc="`If-Match` names the version of the file. A lot of another project is always refused.")

# -- the shared catalogs (docs/CATALOGS.md)
SCHEMAS.update({
    "CatalogSummary": obj({
        "name": s(), "title": s(), "builtin": B, "items": I, "version": I, "sha256": s(), "updated": I, "by": s(), "source": s(), "etag": s(),
    }, ["name", "builtin", "items", "version", "etag"], description="`version` is 0 for a catalog nobody uploaded to; `source` is `embedded`, `json` or `csv`."),
    "CatalogList": obj({"catalogs": arr(ref("CatalogSummary"))}, ["catalogs"]),
    "CatalogPage": obj({
        "catalog": s(), "version": I, "etag": s("Also the `ETag` header."), "total": I, "offset": I, "limit": I,
        "items": arr({"type": "object", "additionalProperties": True}),
    }, ["catalog", "version", "etag", "total", "offset", "limit", "items"]),
    "CatalogItem": {"type": "object", "additionalProperties": True, "description": "One item, as the dataset has it; the field that names it is `id` (`name` for footprints and symbols)."},
    "CatalogDataset": {
        "oneOf": [arr({"type": "object", "additionalProperties": True}), {"type": "object", "additionalProperties": True}],
        "description": "A list of items, or an object with the list under `tools`, `profiles`, `footprints`, `symbols` or `parts` (`items` also works); the components base declares "
                       "`\"format\": \"phoenix-parts/1\"`. As CSV (`Content-Type: text/csv`): a header line and a row per item, the values as text.",
    },
})

CAT_ERR = ["unknown_catalog"]
op("GET", "/catalogs", "catalogs", "viewer", "List the catalogs", scope="catalog:read", ok=(200, "CatalogList", "application/json"),
   desc="Every catalog with its version, its number of items and its tag, also the ones nobody uploaded to.")
op("GET", "/catalogs/{catalog}", "catalogs", "viewer", "Search a catalog", scope="catalog:read", ok=(200, "CatalogPage", "application/json"),
   errors=CAT_ERR + ["bad_request"],
   query=[q("q", S, "Keep the items that have this text in any value, in any letter case."),
          q("filter", S, "Conditions `field:value` separated by commas: the field (`a.b` for a nested one) equals the value in any letter case; a value that starts with `~` only has to contain the rest; "
                         "on a list one of the values has to match."),
          q("sort", S, "The field to sort by (numbers as numbers, the rest as text)."), q("desc", B, "Descending."),
          q("limit", {"type": "integer", "minimum": 1}, "Items per page (50, at most `catalog_page_max`)."), q("offset", {"type": "integer", "minimum": 0}, "Items to skip.")],
   responses={"304": {"description": "The `If-None-Match` tag is the one of the catalog: nothing changed. No body."}},
   desc="With the `ETag` of the dataset in the header (its content, so it changes only when the dataset does). A client that keeps a copy sends it back in `If-None-Match`.")
op("GET", "/catalogs/{catalog}/items/{item}", "catalogs", "viewer", "Read one item of a catalog", scope="catalog:read", ok=(200, "CatalogItem", "application/json"),
   errors=CAT_ERR + ["unknown_item"])
op("PUT", "/catalogs/{catalog}", "catalogs", "admin", "Replace the dataset of a catalog", scope="catalog:write", body="CatalogDataset", ok=(200, "CatalogSummary", "application/json"),
   errors=CAT_ERR + ["bad_catalog", "catalog_readonly", "too_big"],
   desc="The whole dataset, as a new version, or nothing: one item that does not fit refuses the upload. The built-in `materials` is not written. Audited and told on the stream as `catalog.changed`.",
   example=[{"id": "d08", "kind": "drill", "dia_mm": 0.8}])
op("DELETE", "/catalogs/{catalog}", "catalogs", "admin", "Empty a catalog", scope="catalog:write", ok=(200, "CatalogSummary", "application/json"), errors=CAT_ERR + ["catalog_readonly"],
   desc="A new version with no items; the file of the previous one stays beside it.")

# -- the plugins, the generic queue, the stream of events and the notifications (docs/MACHINE_PLUGINS.md)
WORK_STATE = {"type": "string", "enum": ["queued", "running", "paused", "stopping", "done", "failed", "cancelled"]}
SCHEMAS.update({
    "PluginInfo": obj({"kind": s(), "title": s(), "capabilities": {"type": "object", "additionalProperties": True}, "manages_machines": B},
                      ["kind", "title", "capabilities", "manages_machines"], description="`manages_machines` is true when the machines of the plugin are made with `POST /work/machines`."),
    "PluginList": obj({"plugins": arr(ref("PluginInfo"))}, ["plugins"]),
    "WorkMachineInfo": obj({
        "id": s(), "name": s(), "plugin": s(), "state": {"type": "string", "enum": ["idle", "busy"]}, "job": nullable(S),
        "capabilities": {"type": "object", "additionalProperties": True},
        "phone_file": {"type": "boolean", "description": "Only when true: the machine takes a program file from a phone now (`POST /work/machines/{id}/phone-file`)."},
        "detail": {"type": "object", "additionalProperties": True, "description": "What the plugin says of the machine besides its state; the plugins that have only run against a simulator (`laser`, `pnp`, `pcb`, `cnc`, `gerber`, `cam`, `printer3d`) always send it with `evidence: \"simulator\"` (the program is not proven on hardware) and with `simulated` and `simulator_only` (true while the machine is only a model; false while it has a link to a real one: `grbl_link = tcp`, a Moonraker, OctoPrint, Marlin or Bambu connection); the rest of what they say is optional: `laser` (`estop_latched`, `position_mm`, `beam_on`, `power`, `bed_mm`...), `pnp` (`feeders`, `head`, `placed_total`, `failed_picks`...) and `pcb` (`jobs_done`, `last_kind`, `last_verdict`, `rules`...), `cnc` (`latched`, `position_mm`, `spindle_rpm`, `travel_mm`...) and `printer3d` (`model`, `online`, `latched`, `limits_c`, `temperatures`...)."},
    }, ["id", "name", "plugin", "state"], description="`job` is the job of the generic queue that has the machine, when there is one."),
    "WorkMachineList": obj({"machines": arr(ref("WorkMachineInfo"))}, ["machines"]),
    "NewWorkMachine": obj({"id": s("Lowercase letters, digits and hyphens, up to 32."), "name": s(minLength=1, maxLength=80), "plugin": s(),
                           "settings": {"type": "object", "additionalProperties": True}}, ["id", "name", "plugin"]),
    "WorkMachineRecord": obj({"id": s(), "name": s(), "plugin": s(), "settings": {"type": "object", "additionalProperties": True}, "created": I},
                             ["id", "name", "plugin", "settings"]),
    "WorkMachineChange": obj({"name": s(minLength=1, maxLength=80), "settings": {"type": "object", "additionalProperties": True}}),
    "NewWorkJob": obj({
        "machine": s("The id of a machine of any plugin."), "request": {"type": "object", "additionalProperties": True, "description": "What the plugin of the machine takes: for `bungard` a drill, route or gcode request (`JobRequest`), for `demo` `{\"kind\": \"demo\", \"steps\": 10}`, for `laser` `gcode`, `vector` or `test_fire`, for `pnp` `place` (with `dry_run`), `load_feeders` or `calibrate`, for `pcb` `rules_check`, `drill_report`, `bom_report` or `inspect`, for `cnc` `gcode` or `file`, for `gerber` `load`, `drc` or `report`, for `cam` `drill`, `outline`, `isolate`, `stencil`, `autolevel`, `inspect` or `verify` (a `cam` request with `output: \"artifact\"` keeps the program it made as an artifact of the caller) and for `printer3d` `print`, `preheat` or `gcode` (`GET /plugins` says what each takes). A request that names an artifact (`artifact`, or `job` in a `place` request) is given the text of that artifact by the server."},
        "name": s(maxLength=80), "app": s("The application that asks; the default is the one of the login."),
        "hold": {"type": "boolean", "description": "The queue never starts the job by itself."},
    }, ["machine", "request"]),
    "NewSchedule": obj({
        "machine": s("The id of a machine of any plugin."), "request": {"type": "object", "additionalProperties": True, "description": "As in a new job of the queue (`NewWorkJob`), at most 1 MiB; a bigger program is named as an artifact. It is checked by the plugin at its time."},
        "at": {"type": "integer", "minimum": 0, "description": "When, in seconds of Unix time (UTC): the client turns the local time of the person into it."},
        "zone": s("The name of the time zone of the client (`Europe/Madrid`), only to show.", maxLength=64),
        "name": s(maxLength=80), "app": s("The application that asks; the default is the one of the login."),
    }, ["machine", "request", "at"]),
    "Schedule": obj({
        "id": s("sc-<uuid v7>"), "machine": s(), "name": s(), "app": s(), "by": s(), "owner": s(), "at": I, "zone": s(), "created": I,
        "state": {"type": "string", "enum": ["pending", "firing", "queued", "missed", "failed"]},
        "job": nullable(s("The job it put in the queue.")), "reason": nullable(s("Why nothing was queued: `late`, `interrupted`, `owner` or the code of the refusal.")), "done_at": nullable(I),
    }, ["id", "machine", "name", "at", "state"], extra=True),
    "ScheduleList": obj({"enabled": B, "grace_min": I, "now": I, "items": arr(ref("Schedule"))}, ["enabled", "grace_min", "now", "items"]),
    "NewPhoneFile": obj({"name": s("The name of the file, with its extension (.nc, .ngc, .gcode, .gc; .tap for CNC).", maxLength=80), "text": s("The program, plain G-code.")}, ["name", "text"]),
    "WorkState": WORK_STATE,
    "WorkJobHash": obj({"toolpath_sha256": s("64 hexadecimal digits: the hash the person was shown.")}, ["toolpath_sha256"],
                       description="Naming a hash makes the request refuse (`409 stale_authorization`) when the job is no longer the one that was shown. A start may leave the body out; while `work_require_authorization` is on a job of `laser`, `pnp` or `cnc` also needs its authorization."),
    "WorkHistoryEntry": obj({"at": I, "state": ref("WorkState"), "by": s("A person, or `machine`/`server` when the change came from them."), "note": s()}, ["at", "state", "by"]),
    "WorkJobSummary": obj({
        "id": s("w-<uuid v7>"), "machine": s(), "plugin": s(), "app": s(), "name": s(), "owner": s(), "by": s(), "state": ref("WorkState"),
        "created": I, "started": nullable(I), "finished": nullable(I), "done": I, "total": I, "percent": {"type": "integer", "minimum": 0, "maximum": 100},
        "message": s(), "position": {"type": "integer", "minimum": 0, "description": "The place among the queued jobs of its machine (1 is the next); 0 when it is not queued."},
        "held": {"type": "boolean", "description": "Only when true: the queue never starts the job by itself."},
        "from_phone": {"type": "boolean", "description": "Only when true: made from a program file of a phone; authorized, started or resumed only at Studio or at a panel."},
        "toolpath_sha256": s("The hash of what the job will do, made when it was prepared: the one a person authorises and a start may name. Empty for a job prepared before the hash existed."),
        "authorization": nullable(obj({"by": s(), "at": I, "toolpath_sha256": s()}, ["by", "at", "toolpath_sha256"])),
    }, ["id", "machine", "plugin", "state"], extra=True),
    "GerberLayers": obj({"job": s(), "kind": {"type": "string", "enum": ["load", "drc", "report"]}, "layers": arr({"type": "object", "additionalProperties": True}),
                         "board": nullable({"type": "object", "additionalProperties": True})}, ["job", "kind", "layers"], description="The layers a gerber job read."),
    "GerberFindings": obj({"job": s(), "findings": arr({"type": "object", "additionalProperties": True}), "matched": I, "offset": I, "limit": I, "more": B,
                           "verdict": {"type": "string", "enum": ["pass", "fail"]}, "findings_total": I, "truncated": B},
                          ["job", "findings", "matched", "offset", "limit", "more"], description="A page of the findings of a check of a board."),
    "WorkJob": {"allOf": [ref("WorkJobSummary"), obj({"native": s("The id the plugin knows the job by."), "view": {}, "history": arr(ref("WorkHistoryEntry"))}, extra=True)],
                "description": "`view` is what the plugin drew when it prepared the job and is kept until the server restarts."},
    "WorkJobPage": obj({"total": I, "offset": I, "limit": I, "items": arr(ref("WorkJobSummary"))}, ["total", "offset", "limit", "items"]),
    "Notification": obj({"id": I, "at": I, "kind": s(), "title": s("In English; a client shows its own text for the `kind`."), "data": {"type": "object", "additionalProperties": True}, "read": B},
                        ["id", "kind", "title", "read"]),
    "NotificationList": obj({"notifications": arr(ref("Notification"))}, ["notifications"]),
    "ReadNotifications": obj({"ids": arr(I), "all": B}, description="The ones named, or all of those the caller sees."),
    "Marked": obj({"marked": I}, ["marked"]),
    "CompatKeyState": obj({"machine": s(), "set": B, "write": B}, ["machine", "set"]),
    "CompatKeyRequest": obj({"write": B}, description="`write: true` makes a key that may also write through the routes of Moonraker and OctoPrint (they still need the switch `compat_write`); the default is a key that only reads."),
    "CompatKey": obj({"machine": s(), "key": s("Shown this once."), "header": s("The header the key is sent in: `X-Api-Key`."), "write": B}, ["machine", "key", "header"]),
    "FarmJobRequest": obj({
        "request": {"type": "object", "additionalProperties": True, "description": "A request of the plugin `printer3d` (`print`, `preheat` or `gcode`)."},
        "name": s(maxLength=80), "app": s("The application that asks; the default is the one of the login."),
        "machines": arr(s(), description="The 3D printers to choose among, in the order to try them; none: all of them, in the order of the list."),
        "copies": {"type": "integer", "minimum": 1, "maximum": 16, "description": "How many copies, each on a printer of its own (1 by default)."},
    }, ["request"]),
    "FarmJobs": obj({
        "jobs": arr(ref("WorkJob")), "unplaced": I, "tried": arr({"type": "object", "additionalProperties": True}), "confirm": s(),
    }, ["jobs", "unplaced", "tried", "confirm"], description="Where each copy went. A printer that refused a copy is in `tried` with the code and the reason."),
    "SliceRequest": obj({
        "mesh": {"type": "object", "additionalProperties": False, "properties": {"artifact": s("The id of an artifact that holds the STL or 3MF."), "base64": s("The bytes of the file, in base64.")},
                 "description": "One of the two."},
        "profile": {"type": "object", "additionalProperties": True, "description": "`{\"machine\": \"<id of a 3D printer>\"}`, or the settings of a printer (`model`, `hotend_max_c`, `bed_x_mm`...) with the keys of slicing: `layer_mm`, `line_mm`, `infill_pct`, `solid_layers`, `hotend_c`, `bed_c`, `print_feed_mm_s`, `travel_feed_mm_s` and, for the engine `phoenix`, `phoenix_printer`."},
        "engine": {"type": "string", "enum": ["builtin", "phoenix"], "description": "`builtin` (the default) is the small slicer of the server; `phoenix` runs the program of the suite that `slice_phoenix_bin` names."},
        "output": {"type": "string", "enum": ["view", "artifact"], "description": "`view` (the default) gives the program in the answer, `artifact` keeps it in the store of the caller."},
        "artifact_name": s(maxLength=120),
        "format": {"type": "string", "enum": ["gcode", "bgcode"], "description": "`gcode` (the default) gives the text of the program; `bgcode` gives a binary G-code file (`.bgcode`: metadata, CRC-32 per block, heatshrink-packed G-code) as `bgcode_base64` or, with `output` `artifact`, as an artifact of the kind `application/x-bgcode`."},
    }, ["mesh", "profile"]),
    "SliceResult": obj({
        "engine": s(), "format": {"type": "string", "enum": ["gcode", "bgcode"]}, "layers": I, "estimate_s": N, "filament_mm": N, "open_layers": I,
        "bgcode_base64": s("The binary G-code file, when `format` is `bgcode` and `output` is `view`."), "bgcode_bytes": I,
        "bounds_mm": {"type": "object", "additionalProperties": True}, "limits": {"type": "object", "additionalProperties": True}, "read": {"type": "object", "additionalProperties": True},
        "gcode": s("The program, when `output` is `view`."), "artifact": {"type": "object", "additionalProperties": True, "description": "The artifact that holds the program, when `output` is `artifact`."},
    }, ["engine", "layers"], description="The program was read again against the limits of the printer before it was given back."),
    "BgcodeReadRequest": obj({
        "bgcode": {"type": "object", "additionalProperties": False, "properties": {"artifact": s("The id of an artifact that holds the binary G-code file."), "base64": s("The bytes of the file, in base64.")},
                   "description": "One of the two."},
        "include_gcode": {"type": "boolean", "description": "Whether the answer carries the G-code (it can be big). False by default."},
    }, ["bgcode"]),
    "BgcodeInfo": obj({
        "version": I, "checksum": {"type": "string", "enum": ["crc32", "none"]},
        "file": {"type": "object", "additionalProperties": {"type": "string"}, "description": "The file metadata (`key=value` pairs)."},
        "printer": {"type": "object", "additionalProperties": {"type": "string"}}, "print": {"type": "object", "additionalProperties": {"type": "string"}},
        "slicer": {"type": "object", "additionalProperties": {"type": "string"}},
        "thumbnails": arr({"type": "object", "additionalProperties": True, "description": "`format` (`png`, `jpg` or `qoi`), `width`, `height` and `bytes`."}),
        "blocks": arr({"type": "object", "additionalProperties": True, "description": "`type` and `compression` of each block, in file order."}),
        "gcode_bytes": I, "layers": I, "gcode": s("The G-code, when `include_gcode` was asked."),
        "evidence": s("`synthetic`: the format has only been tried on files this server wrote."),
    }, ["version", "checksum", "blocks", "gcode_bytes"], description="What a binary G-code file holds. A file packed with MeatPack is refused with `bgcode_unsupported`."),
    "CompatKeyRevoked": obj({"machine": s(), "revoked": B}, ["machine", "revoked"]),
    "MachineOperation": {"type": "object", "additionalProperties": True, "description": "What the operation of the plugin answers; each route says what it has."},
    "JogRequest": obj({"axis": s("`x`, `y` or `z`."), "distance_mm": N, "feed": N, "hold": s("The live hold-to-run of a login that was not made at a station.")}, ["axis", "distance_mm"], description="The distance is signed and at most `jog_max_mm`; the feed at most `jog_max_feed` (mm/min)."),
    "TestFireRequest": obj({"power_pct": N, "seconds": N, "hold": s("The live hold-to-run of a login that was not made at a station.")}, ["power_pct"], description="At most `test_fire_max_pct` of the full power and `test_fire_max_s` seconds."),
    "HoldRequest": obj({"confirm": B}, ["confirm"], description="The person confirmed apart that the machine may move."),
    "HoldTaken": obj({"hold": s(), "beat_ms": I, "max_s": I}, ["hold", "beat_ms", "max_s"]),
    "MotionUnlockRequest": obj({"password": s("The password of the person of this login.")}, ["password"]),
    "MotionStatus": obj({"enabled": B, "required": B, "unlocked": B, "expires_in_s": I, "timeout_s": I}, ["enabled", "required", "unlocked", "expires_in_s", "timeout_s"],
                        description="`enabled` is the switch `hand_motion_enabled` of the server; `required` is true for a login of Studio; `expires_in_s` is what is left of the unlock (0 when locked) and `timeout_s` is `motion_unlock_s`."),
    "LaserInputs": obj({"enclosure_closed": B, "air_assist_on": B, "focused": B}, ["enclosure_closed", "air_assist_on", "focused"]),
    "LaserAdjustRequest": obj({"power_pct": I, "speed_pct": I}, [], description="Whole percents of what the job was planned with, one of them or both; a value that is not asked stays as it is."),
    "ObjectsRequest": obj({"paths": arr({"type": "object", "additionalProperties": True, "description": "`layer`, `points` and `closed` as in a vector job, and optionally `id`, `name` and `part`."}),
                           "operations": arr({"type": "object", "additionalProperties": True, "description": "The operations of the vector job (`layer`, `mode`, `power_pct`, `speed`, `passes`)."}),
                           "artifact_text": s("The JSON of a vector job, instead of `paths` and `operations`.")}, [],
                          description="The drawing of a vector job of a laser, to list its objects."),
    "ObjectOverridesRequest": obj({"paths": arr({"type": "object", "additionalProperties": True}), "operations": arr({"type": "object", "additionalProperties": True}),
                                   "artifact_text": s("The JSON of a vector job, instead of `paths` and `operations`."),
                                   "overrides": arr(obj({"id": s("The identity of the object."), "power": N, "speed": N, "passes": I, "mode": s("`cut`, `engrave` or `skip`."), "layer": s("The layer the object is worked with.")}, ["id"])),
                                   "on_excess": s("`reject` (the default) or `clamp`, which the machine takes only when its `over_limit` is `clamp`."),
                                   "max_overrides": I, "digest": s("The `digest` of the list of objects the overrides were made for.")}, ["overrides"],
                                  description="The overrides to check against the drawing, the layers of the job and the limits of the machine. A key that is missing is not changed; `max_overrides` can only be lowered from 1000."),
    "TemperatureRequest": obj({"heater": s("`hotend`, `bed` or `chamber`."), "target_c": N}, ["heater", "target_c"], description="Refused above the limit of the heater, whoever asks."),
})

W_READ = dict(scope="machines:view")
op("GET", "/plugins", "work", "viewer", "List the machine plugins", ok=(200, "PluginList", "application/json"), **W_READ,
   desc="`bungard` (the machines of DRILLPRO and ROUTEPRO, the same as `/machines`), `demo` (a machine with no hardware) and the simulators `laser`, `pnp`, `pcb`, `cnc`, `gerber`, `cam` and `printer3d`, with what each can do and the settings of its machines. `cnc`, `gerber`, `cam` and `printer3d` are simulators too; `gerber` and `cam` move nothing.")
op("GET", "/work/machines", "work", "viewer", "List the machines of every plugin", ok=(200, "WorkMachineList", "application/json"), **W_READ,
   desc="The machines of `/machines` appear here as machines of the `bungard` plugin, with their state; the ones of the other plugins are made with `POST /work/machines`.")
op("POST", "/work/machines", "work", "admin", "Make a machine of a plugin", scope="machines:manage", body="NewWorkMachine", ok=(201, "WorkMachineRecord", "application/json"),
   errors=["bad_id", "bad_name", "unknown_plugin", "not_supported", "bad_plugin_request", "machine_exists"],
   desc="Only for a plugin that keeps its machines here (`demo`, `laser`, `pnp`, `pcb`, `cnc`, `gerber`, `cam`, `printer3d`); for `bungard` use `POST /machines`. The id cannot be one of any other machine. The settings are checked by the plugin and a key it does not know is refused.",
   example={"id": "demo-1", "name": "Demo machine", "plugin": "demo", "settings": {"step_ms": 20}})
op("GET", "/work/machines/{id}", "work", "viewer", "Read a machine of a plugin", ok=(200, "WorkMachineInfo", "application/json"), errors=MACHINE_ERR, **W_READ)
op("PUT", "/work/machines/{id}", "work", "admin", "Change a machine made through the plugins", scope="machines:manage", body="WorkMachineChange", ok=(200, "WorkMachineRecord", "application/json"),
   errors=MACHINE_ERR + ["bad_name", "bad_plugin_request", "unknown_plugin"], example={"name": "Demo machine 2"})
op("DELETE", "/work/machines/{id}", "work", "admin", "Remove a machine made through the plugins", scope="machines:manage", errors=MACHINE_ERR + ["machine_busy"],
   desc="Refused while a job of the queue is open on it.")
WJOB_ERR = ["unknown_job", "plugin_failed"]
op("GET", "/work/jobs", "work", "viewer", "List the jobs of the generic queue, newest first", ok=(200, "WorkJobPage", "application/json"), **W_READ,
   query=[q("machine", S, "Only this machine."), q("state", WORK_STATE, "Only this state."), q("app", S, "Only the jobs asked by this application."),
          q("mine", B, "Only the caller's."), q("limit", {"type": "integer", "minimum": 1, "maximum": 500}, "Jobs per page (50)."), q("offset", {"type": "integer", "minimum": 0}, "Jobs to skip.")],
   desc="The jobs that are open are read from their plugins first.")
op("POST", "/work/jobs", "work", "operator", "Prepare a job on a machine of any plugin", scope="jobs:prepare", body="NewWorkJob", ok=(201, "WorkJob", "application/json"),
   errors=["unknown_machine", "bad_plugin_request", "bad_app", "queue_full", "plugin_failed", "bad_gcode", "no_work", "too_big", "outside_course",
           "laser_power_limit", "laser_feed_limit", "laser_estop_latched", "laser_position_changed", "pnp_feeder_short", "out_of_travel", "machine_alarm", "spindle_limit",
           "bad_gerber", "bad_rules", "missing_layer", "unit_unknown", "input_too_large", "bad_params", "enclosure_open", "air_assist_off", "focus_not_checked",
           "test_fire_refused", "bad_operation", "bad_placement_list", "temperature_over_limit", "program_over_limit", "printer_latched", "printer_disconnected", "bambu_read_only", "phone_start_refused", "update_pending"],
   desc="The plugin of the machine checks the request and makes the job ready (`queued`); nothing moves until a person starts it, and nothing is prepared while an update of the server waits or runs (`409 update_pending`). At most `work_queue_max` jobs wait. "
        "A laser job is held to the power, the feed and the bed of its machine (`laser_power_limit`, `laser_feed_limit`, `outside_course`) and nothing is prepared on a laser that an emergency stop latched until an administrator releases it (`laser_estop_latched`); a laser on its real controller gets nothing while its head is more than 0.1 mm from where the job was analysed, and the job is prepared again (`laser_position_changed`); "
        "a placement job needs its parts in the feeders of the machine (`pnp_feeder_short`).",
   example={"machine": "demo-1", "request": {"kind": "demo", "steps": 10}, "name": "test run", "app": "studio"})
op("GET", "/work/jobs/{id}", "work", "viewer", "Read a job with its history", ok=(200, "WorkJob", "application/json"), errors=["unknown_job"], **W_READ,
   desc="The state is read from the plugin first.")
op("GET", "/work/jobs/{id}/layers", "work", "viewer", "The layers a gerber job read", ok=(200, "GerberLayers", "application/json"), errors=["unknown_job", "not_supported"], **W_READ,
   desc="Only for a job of a `gerber` machine (`load`, `drc` or `report`): the function, the units, the box and the counts of every file it read, and the size of the board.")
op("GET", "/work/jobs/{id}/findings", "work", "viewer", "The findings a gerber job made", ok=(200, "GerberFindings", "application/json"), errors=["unknown_job", "not_supported", "not_in_state"], **W_READ,
   query=[q("severity", {"type": "string", "enum": ["error", "warning"]}, "Only the findings of this severity."), q("rule", S, "Only the findings of this rule (`track_width`, `clearance`, `track_clearance`...)."),
          q("layer", S, "Only the findings of the layer (the name of the file)."), q("limit", {"type": "integer", "minimum": 1, "maximum": 1000}, "Findings per page (200)."),
          q("offset", {"type": "integer", "minimum": 0}, "Findings to skip.")],
   desc="Only for a job of a `gerber` machine that checked the board (`drc` or `report`); a `load` job is `409 not_in_state`. A page at a time, in the order the checks found them.")
op("DELETE", "/work/jobs/{id}", "work", "operator", "Remove a finished job", scope="jobs:cancel", errors=["unknown_job", "job_active"])
op("POST", "/work/jobs/{id}/authorize", "work", "operator", "Authorize the hash of a queued job", scope="jobs:authorize", body="WorkJobHash", ok=(200, "WorkJob", "application/json"),
   errors=WJOB_ERR + ["not_ready", "stale_authorization", "storage", "bad_request", "phone_start_refused"],
   desc="A person says that what the job will do is what they were shown: the body is the `toolpath_sha256` of the job. The server records who authorised which hash. A hash that is not the job's is `409 stale_authorization`. A token of the `phoenix` or `cam` template can never hold the scope `jobs:authorize`.",
   example={"toolpath_sha256": "3b1f0000000000000000000000000000000000000000000000000000000000aa"})
op("POST", "/work/jobs/{id}/start", "work", "operator", "Start a queued job", scope="jobs:start", body="WorkJobHash", body_required=False, ok=(200, "WorkJob", "application/json"),
   errors=WJOB_ERR + ["not_ready", "stale_authorization", "authorization_required", "pnp_node_not_ready", "pnp_head_check_missing", "bad_request", "machine_busy", "unknown_machine", "bad_plugin_request", "laser_estop_latched", "laser_position_changed", "pnp_feeder_short", "machine_alarm", "printer_latched",
                                                    "printer_disconnected", "printer_untrusted", "bambu_lan_off", "enclosure_open", "air_assist_off", "focus_not_checked", "phone_start_refused", "update_pending"],
   desc="One job at a time on a machine, and none while an update of the server waits or runs (`409 update_pending`). A queue does not start by itself unless the machine is set to (`auto_start_queue` of a `printer3d` machine, off by default).")
op("POST", "/work/jobs/{id}/pause", "work", "operator", "Hold a running job", scope="jobs:start", ok=(200, "WorkJob", "application/json"),
   errors=WJOB_ERR + ["not_in_state", "not_supported"], desc="A drilling or routing job of a `bungard` machine holds at the end of the hole or path it is on: the answer still says `running`, and the job is `paused` once the machine holds.")
op("POST", "/work/jobs/{id}/resume", "work", "operator", "Let a held job go on", scope="jobs:start", ok=(200, "WorkJob", "application/json"),
   errors=WJOB_ERR + ["not_in_state", "not_supported", "phone_start_refused"], desc="For a G-code job of a laser this only asks: the job of the machine then waits with `pause.power_on`, answered by name with `/jobs/{id}/resume` or `/confirm`.")
op("POST", "/work/jobs/{id}/cancel", "work", "operator", "Cancel a queued job or stop a running one", scope="jobs:cancel", ok=(200, "WorkJob", "application/json"),
   errors=WJOB_ERR + ["not_cancellable", "not_in_state"],
   desc="For a `laser` machine the stop of a job that runs or is held is the emergency stop: the job ends at once and, unless the machine's `latch_on_stop` is off, the machine is latched until an administrator releases it (`POST /work/machines/{id}/laser/release`).")
op("GET", "/work/schedules", "work", "viewer", "List the scheduled jobs: the caller's, or all of them for an administrator", ok=(200, "ScheduleList", "application/json"), **W_READ,
   desc="The waiting ones first, by their time; then the finished ones, the newest first.")
op("POST", "/work/schedules", "work", "operator", "Schedule a job for a time", scope="jobs:prepare", body="NewSchedule", ok=(201, "Schedule", "application/json"),
   errors=["schedule_off", "bad_schedule_time", "unknown_machine", "bad_plugin_request", "bad_app", "bad_name", "queue_full", "phone_start_refused", "forbidden", "storage"],
   desc="At its time the job is only put in the queue, `held`, and its owner is told: nothing is started and no machine moves. Off unless `job_schedule_enabled`. A person only: never a token of a program nor a phone. A job late by more than `job_schedule_grace_min` is missed and not queued.",
   example={"machine": "demo-1", "request": {"kind": "demo", "steps": 10}, "at": 1900000000, "zone": "Europe/Madrid", "name": "night run"})
op("DELETE", "/work/schedules/{id}", "work", "operator", "Remove a scheduled job or the record of a finished one", scope="jobs:cancel", errors=["unknown_schedule", "not_in_state", "storage"],
   desc="The job it already put in the queue stays.")
op("POST", "/push/devices", "work", "operator", "Register the phone of the person for notices",
   body=obj({"token": S}, ["token"]), ok=(200, obj({"registered": B, "enabled": B}), None), errors=["bad_request", "forbidden"])
op("DELETE", "/push/devices", "work", "operator", "Take a phone away from the notices",
   body=obj({"token": S}, ["token"]), ok=(200, obj({"removed": B}), None), errors=["bad_request", "forbidden"])
op("GET", "/events/stream", "work", "viewer", "Open the stream of events (server-sent events)", security=SECURITY_OPEN, ok=(200, S, "text/event-stream"),
   errors=["too_many_clients"],
   query=[q("machine", S, "Only the events about this machine."), q("project", S, "Only the events about this project."), q("job", S, "Only the events about this job."),
          q("app", S, "Only the events of this application."), q("kinds", S, "Kinds separated by commas; `job` matches `job.state`, `job.created`..."),
          q("last_event_id", {"type": "integer", "minimum": 0}, "Where to go on from (the header `Last-Event-ID` does the same; a browser sends it by itself when it reconnects)."),
          q("ticket", S, "A ticket from `POST /tickets` (an EventSource cannot set a header)."), q("token", S, "The token itself; only when `url_token` is on.")],
   desc="Every event is `id: <number>`, `event: <kind>` and `data: <JSON>`. First `hello` (`last_id`, `resumed`, `resync`, `clients`), then the events of the kinds `project.*`, `job.created`, `job.state`, `job.progress` "
        "(every tenth of the work), `machine.*`, `catalog.changed` and `notification`, those the caller may see and its token's scopes allow. With `Last-Event-ID` the events kept after that number "
        "(the last `events_queue`) come first; `resync: true` in the `hello` says some were lost and the client has to ask for the state again, as does the event `resync` for a client that falls behind. "
        "A comment line (`: ping`) every `events_ping_s` seconds keeps the connection alive; the stream ends when the login ends. At most `events_clients_max` clients listen at once. "
        "The websocket `GET /events` is not changed.")
op("GET", "/notifications", "work", "viewer", "List the notifications of the caller", ok=(200, "NotificationList", "application/json"), **W_READ,
   query=[q("unread", B, "Only the ones not read."), q("limit", {"type": "integer", "minimum": 1, "maximum": 500}, "Up to this many (50).")],
   desc="A job that ended, failed, is held or waits for the operator makes a notification for the person who asked for it (the administrators see all). Kept in memory, the last `notifications_keep`.")
op("POST", "/notifications/read", "work", "viewer", "Mark notifications as read", body="ReadNotifications", ok=(200, "Marked", "application/json"), **W_READ,
   example={"all": True})

MOP = dict(ok=(200, "MachineOperation", "application/json"))
OP_ERR = MACHINE_ERR + ["not_supported", "machine_alarm"]
op("GET", "/work/machines/{id}/position", "work", "viewer", "Where a CNC machine is", scope="machines:view", errors=MACHINE_ERR + ["not_supported"], **MOP,
   desc="Only for a machine of the `cnc` plugin: the machine and the work position, the state word (`Idle`, `Run`, `Alarm`), the turns of the spindle and the values of the overrides.")
op("POST", "/work/machines/{id}/jog", "work", "operator", "Jog a CNC machine", scope="jobs:start", body="JogRequest", errors=OP_ERR + ["bad_axis", "bad_feed", "jog_while_running", "out_of_travel", "bad_plugin_request", "hold_required", "motion_locked", "hand_motion_off"], **MOP,
   desc="Refused with `409 hand_motion_off` while the switch `hand_motion_enabled` is off (it is off by default). One move along an axis inside the travel of the machine, refused while a job runs or is held and while the machine is latched. A login of Studio, and one that was not made at a registered station, names a live hold-to-run in `hold` (`403 hold_required` otherwise); a login of Studio also needs a fresh `POST /auth/motion-unlock` (`403 motion_locked`).", example={"axis": "x", "distance_mm": 5, "feed": 600})
op("POST", "/work/machines/{id}/hold", "work", "operator", "Take a hold-to-run button of a machine, after a confirmation apart", scope="jobs:start", body="HoldRequest", ok=(200, "HoldTaken", "application/json"),
   errors=MACHINE_ERR + ["not_supported", "bad_request", "queue_full", "forbidden", "motion_locked", "hand_motion_off"],
   desc="Refused with `409 hand_motion_off` while `hand_motion_enabled` is off. Only a person. The hold lives while the client beats it at least every `phone_deadman_ms` and at most `phone_hold_max_s`; a jog or a test fire from a login of Studio, or from one that was not made at a registered station, names it in `hold`. A login of Studio needs a fresh `POST /auth/motion-unlock`. When it ends without a release the server stops the machine.",
   example={"confirm": True})
op("POST", "/work/machines/{id}/hold/{hold}/beat", "work", "any", "Keep a hold-to-run alive while the finger is on the button", ok=(200, "MachineOperation", "application/json"), errors=["hold_required", "motion_locked", "hand_motion_off"],
   desc="The hold lives `phone_deadman_ms` longer. Only the login that took it beats it.")
op("DELETE", "/work/machines/{id}/hold/{hold}", "work", "any", "Let a hold-to-run go", ok=(200, "MachineOperation", "application/json"), errors=["hold_required"],
   desc="The finger left the button: the hold ends and, when a move it allowed may still be going, the machine is stopped (`stopped`).")
op("POST", "/work/machines/{id}/emergency-stop", "work", "any", "Stop a CNC machine, a laser or a 3D printer at once and latch it", errors=MACHINE_ERR + ["not_supported", "printer_disconnected"], ok=(200, "StopResult", "application/json"),
   desc="The job that runs ends at once, the spindle, the beam or the heaters go off and the machine is latched (`machine_alarm`, `laser_estop_latched`, `printer_latched`) until an administrator releases it. It needs no body and does not wait for the queue. Read `outcome`, not the status code: only `stopped` says that the machine stands, `asked` that the order went out unconfirmed, `not_reached` or `error` that it did not arrive or may not have.")
op("POST", "/work/machines/{id}/release", "work", "admin", "Release the latch of an emergency stop of a CNC machine or a 3D printer", scope="machines:manage", errors=MACHINE_ERR + ["not_supported"], **MOP,
   desc="Only an administrator. A 3D printer is told to start again from the emergency stop; if it cannot be reached it is released all the same and the answer says it was not reset.")
op("POST", "/work/machines/{id}/laser/test-fire", "work", "operator", "Fire a laser machine for a moment, to focus", scope="jobs:start", body="TestFireRequest",
   errors=MACHINE_ERR + ["not_supported", "laser_estop_latched", "machine_busy", "enclosure_open", "air_assist_off", "laser_power_limit", "test_fire_refused", "bad_plugin_request", "hold_required", "motion_locked", "hand_motion_off"], **MOP,
   desc="Refused with `409 hand_motion_off` while `hand_motion_enabled` is off (it is off by default). A short pulse with the limits of a job and of `test_fire_max_pct`; refused while a job runs, while the machine is latched and while the enclosure or the air assist input is not in its safe position. A login of Studio, and one that was not made at a registered station, names a live hold-to-run in `hold` (`403 hold_required` otherwise); a login of Studio also needs a fresh `POST /auth/motion-unlock` (`403 motion_locked`).",
   example={"power_pct": 1, "seconds": 0.1})
op("POST", "/work/machines/{id}/phone-file", "work", "operator", "Queue a program file of a phone for a CNC or laser machine, held", scope="jobs:prepare", body="NewPhoneFile", ok=(201, "WorkJob", "application/json"),
   errors=MACHINE_ERR + ["phone_file_off", "phone_file_refused", "queue_full", "bad_gcode", "no_work", "too_big", "outside_course", "out_of_travel", "spindle_limit", "machine_alarm",
                         "laser_power_limit", "laser_feed_limit", "laser_estop_latched", "enclosure_open", "air_assist_off", "focus_not_checked"],
   desc="Off by default (`phone_files_cnc_enabled`, `phone_files_laser_enabled`). The server takes only the G-code words of a short list, then runs the checks of every job. The job is always held and marked `from_phone`: nothing starts it, and `authorize`, `start` and `resume` answer `403 phone_start_refused` to every login but a person of `studio`, `hmi`, `phoenix-cnc` or `phoenix-laser`. Simulator only.",
   example={"name": "part.nc", "text": "G21\nG0 X1\n"})
op("POST", "/work/machines/{id}/laser/inputs", "work", "admin", "Report the inputs of the enclosure, the air assist and the focus of a laser machine", scope="machines:manage", body="LaserInputs",
   errors=MACHINE_ERR + ["not_supported", "bad_plugin_request"], **MOP,
   desc="With `interlock_source = live` (the default) these readings are the inputs of the machine; one older than `interlock_max_age_s`, or none, counts as the enclosure open, the air off and the head not focused.",
   example={"enclosure_closed": True, "air_assist_on": True, "focused": True})
op("POST", "/work/machines/{id}/laser/release", "work", "admin", "Release the latch of an emergency stop of a laser machine", scope="machines:manage", errors=MACHINE_ERR + ["not_supported"], **MOP,
   desc="Only an administrator: the operator who stopped the machine cannot release it.")
op("POST", "/work/machines/{id}/laser/objects", "work", "operator", "List the objects of a vector job of a laser machine", scope="jobs:prepare", body="ObjectsRequest",
   errors=MACHINE_ERR + ["not_supported", "bad_plugin_request"], **MOP,
   desc="Only for a machine of the `laser` plugin. The answer lists each object (`id`, `name`, `layer`, `strokes`, `length_mm`), the layers the operations give (`power_pct` and `speed` that an object of the layer is held to), the `limits` the overrides are checked against and the `digest` of the list. "
        "The identity of an object is the `id` of its path cleaned, or `s` and its place; one that repeats gets `~2`, `~3`. Nothing is written and nothing is sent to a machine.",
   example={"paths": [{"id": "logo", "layer": "cut", "points": [[0, 0], [10, 0], [10, 10]], "closed": True}], "operations": [{"layer": "cut", "mode": "cut", "power_pct": 30, "speed": 600}]})
op("POST", "/work/machines/{id}/laser/objects/check", "work", "operator", "Check the settings of single objects of a vector job of a laser machine", scope="jobs:prepare", body="ObjectOverridesRequest",
   errors=MACHINE_ERR + ["not_supported", "bad_plugin_request", "bad_objects"], **MOP,
   desc="Only for a machine of the `laser` plugin. The rules are those of the contract of the objects: never more power than the layer (or the machine), never less speed than the layer or more than the machine, never more passes than the machine allows, `skip` leaves an object out, and a layer must be one of the job. "
        "A rule that fails is `422 bad_objects` whose detail starts with its code (`PHOENIX-LASER-OBJ-...`) and names the object. The answer says `applied: false` and `forwarded: false`: this route only checks and sends nothing to a machine; a vector job that carries `overrides` applies them when it is prepared.",
   example={"overrides": [{"id": "logo", "power": 20, "passes": 2}], "on_excess": "reject"})
op("POST", "/work/machines/{id}/laser/adjust", "work", "operator", "Change the power and the speed of a laser job that runs or is held, inside the limits", scope="jobs:start", body="LaserAdjustRequest",
   errors=MACHINE_ERR + ["not_supported", "not_in_state", "laser_estop_latched", "laser_adjust_off", "laser_adjust_limit", "bad_plugin_request", "plugin_failed"], **MOP,
   desc="Off unless `laser_live_adjust` is on in `server.cfg` (`409 laser_adjust_off`). `power_pct` and `speed_pct` are whole percents of what the job was planned with (from 10; 100 is as planned). The server decides: the power never goes over "
        "`laser_live_adjust_power_max_pct` (100 by default, so it only lowers) nor over the power limit of the machine, and the speed never goes under `laser_live_adjust_speed_min_pct` (100 by default, so it only raises, because a slower head burns more) "
        "nor over the feed limit of the machine; a value past them is `422 laser_adjust_limit` and the job is left as it was. Nothing is adjusted when no job runs or is held (`409 not_in_state`) and while the machine is latched. The simulated run goes on at the new speed; "
        "on a real controller (`laser_grbl_jobs`) the change goes as the real-time overrides of GRBL, they go back to 100 at the start and at the end of every job, and when they cannot be sent the job stays as it was (`502 plugin_failed`). "
        "The answer has the values in force, the ones before, where it was applied and the bounds. Simulator only; nothing was tried on a laser.",
   example={"power_pct": 80})
op("GET", "/work/machines/{id}/tools", "work", "viewer", "What a CAM worker has built in", scope="machines:view", errors=MACHINE_ERR + ["not_supported"], **MOP,
   desc="Only for a machine of the `cam` plugin: the kinds of job and what makes each one.")
op("GET", "/work/machines/{id}/feeders", "work", "viewer", "The feeders of a pick-and-place machine", scope="machines:view", errors=MACHINE_ERR + ["not_supported"], **MOP,
   desc="Only for a machine of the `pnp` plugin: every slot that holds a part (`slot`, `part`, `count`, `empty`, where it is picked from and the `offset_mm` its calibration found) and the slots that are free.")
op("PUT", "/work/machines/{id}/feeders", "work", "operator", "Declare, refill or empty a feeder at once", scope="jobs:prepare", errors=MACHINE_ERR + ["not_supported", "bad_plugin_request", "machine_busy"], **MOP,
   desc="Only for a machine of the `pnp` plugin: `{\"slot\": 3, \"part\": \"R_0603_10k\", \"count\": 150}` sets the slot, `{\"slot\": 3, \"clear\": true}` empties it; with no job. Refused while a job runs on the machine. The answer is the list of feeders.",
   body="MachineOperation", example={"slot": 3, "part": "R_0603_10k", "count": 150})
op("GET", "/work/machines/{id}/temperatures", "work", "viewer", "The heaters of a 3D printer", scope="machines:view", errors=MACHINE_ERR + ["not_supported", "printer_disconnected"], **MOP,
   desc="Each heater with its reading, its target, how hard it works and the limit in force, and a short history. Asking also runs the checks of the heaters.")
op("PUT", "/work/machines/{id}/temperatures", "work", "operator", "Set the target of a heater of a 3D printer", scope="jobs:start", body="TemperatureRequest",
   errors=MACHINE_ERR + ["not_supported", "bad_heater", "temperature_over_limit", "printer_latched", "printer_disconnected", "bad_plugin_request", "phone_start_refused"], **MOP,
   desc="Refused above the limit of the heater (the profile of the model, or the limit set for the machine). With `auth_start_needs_station` on, a target above 0 is `403 phone_start_refused` to a login made at no registered station.", example={"heater": "bed", "target_c": 60})
op("GET", "/work/machines/{id}/layer", "work", "viewer", "The layer a 3D printer is at", scope="machines:view", errors=MACHINE_ERR + ["not_supported", "printer_disconnected"], **MOP,
   desc="The layer, the layers of the program when the printer says them, the height and an estimate of the time left.")
op("GET", "/work/machines/{id}/state", "work", "viewer", "The state of a Bambu Lab printer", scope="machines:view", errors=MACHINE_ERR + ["not_supported", "bambu_off", "bambu_lan_off", "bambu_source"], **MOP,
   desc="Only for a machine of the `bambu` plugin, which takes no job (`405 bambu_read_only`); this route only reads, and its `writes` is `none` while no order is open and `limited` otherwise. "
        "The answer has the normalized `state` (`eh3d.bambu.state/1`: what the printer is doing, its heaters, the job, the fans, the lights, the AMS and the alerts; what the printer did not say is `null`), "
        "`evidence` (`simulator` for a simulated print, `capture` for a file that was saved; nothing has run against a real printer), `source`, `health` (`ok`, `ended`, `no_report` or `source_error`), `fresh` (false when the interval between two readings is not over and the state is the one the machine already had), "
        "`next_read_in_s`, `age_s` and `read` (messages read, reports, messages that failed with their stable words, fields dropped). It is `409 bambu_off` while the switch `bambu_read_enabled` of the security page or the setting `enabled` of the machine is off, "
        "`409 bambu_lan_off` for the source `network` while the switch `bambu_lan_enabled` is off and `502 bambu_source` when a capture cannot be opened or the private file has no usable entry for the real link, which only reads. The address, the serial number and the access code of a printer are never in an answer.")
BAMBU_ORDER_ERR = MACHINE_ERR + ["not_supported", "bad_plugin_request", "bambu_write_off", "bambu_confirm_required", "bambu_write_no_link", "bambu_network_pending", "bambu_write_failed"]
BAMBU_ORDER_DESC = (" Only for a machine of the `bambu` plugin. Off by default: the switch `bambu_write_enabled`, the switch of the group and the settings `enabled` and `write` of the machine must all be on (`409 bambu_write_off`), "
                    "and the body must say `\"confirm\": true` (`409 bambu_confirm_required`). Only the simulated printer takes orders: a capture is `409 bambu_write_no_link` and the source `network` is `501 bambu_network_pending`. "
                    "The message is written by the server from checked values, an unknown key is `422 bad_plugin_request`, and every order, given or refused, is written in the audit.")
op("POST", "/work/machines/{id}/bambu/light", "work", "operator", "Switch the chamber light of a Bambu Lab printer", scope="jobs:start", errors=BAMBU_ORDER_ERR, **MOP, body="MachineOperation",
   desc="`mode` is `on` or `off`. Switch of the group: `bambu_write_light_fan_enabled`." + BAMBU_ORDER_DESC, example={"mode": "on", "confirm": True})
op("POST", "/work/machines/{id}/bambu/fan", "work", "operator", "Set the part cooling fan of a Bambu Lab printer", scope="jobs:start", errors=BAMBU_ORDER_ERR + ["phone_start_refused"], **MOP, body="MachineOperation",
   desc="`percent` is a whole number from 0 to 100. With `auth_start_needs_station` on, a percent above 0 is `403 phone_start_refused` to a login made at no registered station. Switch of the group: `bambu_write_light_fan_enabled`." + BAMBU_ORDER_DESC, example={"percent": 40, "confirm": True})
op("POST", "/work/machines/{id}/bambu/temperature", "work", "operator", "Set the target of the nozzle or the bed of a Bambu Lab printer for a limited time", scope="jobs:start",
   errors=BAMBU_ORDER_ERR + ["temperature_over_limit", "bambu_heat_too_long", "phone_start_refused"], **MOP, body="MachineOperation",
   desc="`heater` is `nozzle` or `bed`, `target_c` a whole number from 0 and `seconds` how long (the longest allowed when it is not given). Held to the ceilings of the server and of the machine; the server sets the target back to 0 when the time is over. What waits is kept in memory. With `auth_start_needs_station` on, a target above 0 is `403 phone_start_refused` to a login made at no registered station. Switch of the group: `bambu_write_temperature_enabled`." + BAMBU_ORDER_DESC,
   example={"heater": "bed", "target_c": 60, "seconds": 300, "confirm": True})
op("POST", "/work/machines/{id}/bambu/print", "work", "operator", "Hold or stop the print of a Bambu Lab printer", scope="jobs:cancel", errors=BAMBU_ORDER_ERR, **MOP, body="MachineOperation",
   desc="`action` is `pause` or `stop`; there is no start and no resume. Switch of the group: `bambu_write_print_enabled`." + BAMBU_ORDER_DESC, example={"action": "pause", "confirm": True})
op("POST", "/work/machines/{id}/bambu/forget-certificate", "work", "admin", "Forget the certificate remembered for a Bambu Lab printer", scope="machines:manage",
   errors=MACHINE_ERR + ["not_supported", "bad_plugin_request", "bambu_confirm_required", "plugin_failed"], **MOP, body="MachineOperation",
   desc="Only for a machine of the `bambu` plugin. With the switch `bambu_remember_certificate`, the certificate a real printer shows the first time is kept and another one is refused (`502 bambu_certificate_changed` on the state route). When the printer was changed or reset on purpose, this forgets the kept one; the next one it shows is remembered. The body must say `\"confirm\": true`. `forgotten` is false when there was none.",
   example={"confirm": True})
BAMBU_FILES_ERR = MACHINE_ERR + ["not_supported", "bambu_files_off", "bambu_files_busy", "bambu_files_failed", "bambu_lan_off", "bambu_source", "bambu_certificate_changed", "bad_plugin_request"]
BAMBU_FILES_DESC = (" Read only: the server cannot upload, delete or rename a file, or start a print. Off until the switch `bambu_allow_files_read` is on; it also needs `bambu_read_enabled`, "
                    "`bambu_lan_enabled`, a machine that is enabled with the source `network` and a known certificate (the fingerprint of the entry, or the remembered one). "
                    "One list or file at a time in the whole server. Tried only against a printer made by the tests, never against a real one.")
op("GET", "/work/machines/{id}/bambu/files", "work", "operator", "List the .3mf files of a Bambu Lab printer", scope="machines:view", errors=BAMBU_FILES_ERR, **MOP,
   desc="Only for a machine of the `bambu` plugin. The answer has `files` (`name`, `bytes`), `skipped` (lines of the printer that are not offered) and `max_bytes`." + BAMBU_FILES_DESC)
op("GET", "/work/machines/{id}/bambu/files/{printer_file}", "work", "operator", "Download one .3mf file of a Bambu Lab printer", scope="machines:view",
   ok=(200, BINARY, "application/octet-stream"), ok_desc="The bytes of the file.", errors=BAMBU_FILES_ERR + ["bambu_file_not_found", "bambu_file_too_large"],
   desc="Only for a machine of the `bambu` plugin. The name is a plain name, with no folder." + BAMBU_FILES_DESC)
op("POST", "/work/farm/jobs", "work", "operator", "Share a print among the free 3D printers", scope="jobs:prepare", body="FarmJobRequest", ok=(201, "FarmJobs", "application/json"),
   errors=["farm_no_free_printer", "unknown_machine", "bad_plugin_request", "bad_app", "queue_full", "bad_gcode", "no_work", "too_big", "out_of_travel", "temperature_over_limit", "program_over_limit", "not_supported"],
   desc="Each copy goes to the first free 3D printer that accepts it (not running, not latched and with no job waiting) and WAITS in its queue for a person to start it with `POST /work/jobs/{id}/start`; the server starts nothing by itself here (a printer with `auto_start_queue` set starts its own queue, as it always does). A printer that refuses the job because of the limits of its model is skipped and told in `tried`. `409 farm_no_free_printer` when no copy could be placed.",
   example={"request": {"kind": "print", "text": "G28\nM104 S200\nG1 X10 Y10 F3000"}, "copies": 2, "machines": ["p1", "p2"]})
op("POST", "/slice", "slice", "operator", "Slice a mesh into G-code inside the limits of a printer profile", scope="jobs:prepare", body="SliceRequest", ok=(200, "SliceResult", "application/json"),
   errors=["slice_off", "bad_mesh", "slice_limit", "slice_failed", "bad_plugin_request", "unknown_artifact", "unknown_machine", "too_big", "blob_damaged", "storage", "not_supported", "program_over_limit", "temperature_over_limit", "out_of_travel", "bad_gcode", "bad_bgcode"],
   desc="Off until the switch `slice_enabled` of the security page is on. The small slicer of the server cuts a closed mesh (STL, or a 3MF whose model is stored or deflated) into layers with an outline and a rectilinear infill; the engine `phoenix` runs the program of the suite that `slice_phoenix_bin` names, with a time limit and no input. The program that comes out is read again against the limits of the profile: an object that does not fit, a temperature or a feed over the limit is a refusal and nothing is cut down. The mesh, the layers, the work and the program have limits (`slice_*` in `server.cfg`).",
   example={"mesh": {"base64": "<an STL in base64>"}, "profile": {"model": "bambu_a1", "layer_mm": 0.2, "infill_pct": 15}})
op("POST", "/slice/bgcode", "slice", "operator", "Read a binary G-code file", scope="jobs:prepare", body="BgcodeReadRequest", ok=(200, "BgcodeInfo", "application/json"),
   errors=["slice_off", "bad_bgcode", "bgcode_unsupported", "bad_plugin_request", "unknown_artifact", "too_big", "blob_damaged"],
   desc="Off until the switch `slice_enabled` of the security page is on. Reads a `.bgcode` file (the header, every block with its CRC-32, deflate or heatshrink data) and says what it holds: the metadata, the pictures, the blocks and, when asked, the G-code. A file that is cut, damaged, out of order or too big is `bad_bgcode`; one packed with MeatPack, or of another version of the format, is `bgcode_unsupported`. Nothing is guessed. The format was written from its public description and has only been tried on files this server wrote.",
   example={"bgcode": {"base64": "<a .bgcode file in base64>"}, "include_gcode": False})
op("GET", "/work/machines/{id}/compat/key", "work", "admin", "Whether a 3D printer has a key for the compatibility routes", scope="machines:manage", ok=(200, "CompatKeyState", "application/json"),
   errors=MACHINE_ERR + ["not_supported"], desc="Only for a machine of the `printer3d` plugin. The key itself is never shown again.")
op("POST", "/work/machines/{id}/compat/key", "work", "admin", "Make the key of a 3D printer for the compatibility routes", scope="machines:manage", ok=(200, "CompatKey", "application/json"),
   body="CompatKeyRequest", body_required=False, example={"write": False}, errors=MACHINE_ERR + ["not_supported", "storage", "bad_request"],
   desc="Only for a machine of the `printer3d` plugin. The key is shown this once, in the answer; the server keeps only its SHA-256. A key the machine had stops working. Programs written for Moonraker or OctoPrint send it in the header `X-Api-Key` to the routes at the root of the address (`docs/MACHINE_PLUGINS.md`, \"Compatibility routes\"), which answer only while the switch `compat_api` of the security page is on. The body is optional: `{\"write\": true}` makes a key that may also write through those routes (pause, resume and cancel a print, start one that waits, upload a file to the queue), which still need the switch `compat_write`; a new key made without it never writes.")
op("DELETE", "/work/machines/{id}/compat/key", "work", "admin", "Take the compatibility key of a 3D printer away", scope="machines:manage", ok=(200, "CompatKeyRevoked", "application/json"),
   errors=MACHINE_ERR + ["not_supported", "storage"], desc="Only for a machine of the `printer3d` plugin. The key goes too when the machine is removed.")
op("GET", "/work/machines/{id}/compat/moonraker", "work", "viewer", "The state of a 3D printer shaped as Moonraker answers it", scope="machines:view", errors=MACHINE_ERR + ["not_supported", "printer_disconnected"], **MOP,
   desc="Only when the machine has `compat` set to `moonraker` or `both` (off by default). The shape of `GET /printer/objects/query`. The root paths of Moonraker answer too when the switch `compat_api` is on and the machine has a key (`docs/MACHINE_PLUGINS.md`).")
op("GET", "/work/machines/{id}/compat/octoprint", "work", "viewer", "The state of a 3D printer shaped as OctoPrint answers it", scope="machines:view", errors=MACHINE_ERR + ["not_supported", "printer_disconnected"], **MOP,
   desc="Only when the machine has `compat` set to `octoprint` or `both` (off by default). The printer and the job of `GET /api/printer` and `GET /api/job`.")

# -- the single login of every application (docs/AUTH.md)
SCHEMAS.update({
    "AppLoginRequest": obj({"name": s(), "password": s(), "app": s("The application the login is for: one of `GET /auth/apps` (`studio`, `android`, `ios`, `watch`, `hmi`, `pcb`, `cam`...)."),
                            "station_key": s("The key of a registered station: the login is made at it, with the application it was registered as."),
                            "code": s("The code of the authenticator app or a recovery code, for a person with the second step on (not asked at a station with `login_without_code`).")},
                           ["name", "password", "app"]),
    "AppLoginResponse": obj({"token": s(), "name": s(), "role": ref("Role"), "app": s(), "session_id": s("Shown in the list of sessions; the token never is."), "expires_s": I,
                             "station": {"type": "boolean", "description": "True when the login was made at a registered station."},
                             "cookie": {"type": "boolean", "description": "Present and true only when the answer also set the HttpOnly cookie of the login (`auth_remember_cookie`)."}},
                            ["token", "name", "role", "app", "session_id", "expires_s"]),
    "AuthClaims": obj({
        "name": s(), "role": ref("Role"), "is_token": B, "app": nullable(S), "session_id": nullable(S), "created": nullable(I), "last_seen": nullable(I),
        "expires": nullable(I), "token_id": nullable(S), "template": nullable(S), "scopes": nullable(arr(S)), "station": nullable(S),
    }, ["name", "role", "is_token"], description="The claims of the login: who, with which role, for which application, limited to which scopes (a token of a program has no session, so `app` is null)."),
    "AuthSession": obj({
        "id": s(), "name": s(), "role": ref("Role"), "app": s("Empty for a login made with `POST /login`."), "created": I, "last_seen": I, "expires": I, "ip": s(), "current": B, "station": nullable(S),
    }, ["id", "name", "role", "app", "created", "expires", "current"]),
    "Station": obj({"id": s(), "name": s(), "app": s(), "created": I, "login_without_code": B, "key": s("Only in the answer that registers it: shown once, never kept."), "closed": s("Only in the answer of a change: how many logins were closed.", type="integer")}, ["id", "name", "app", "created", "login_without_code"]),
    "StationList": obj({"stations": arr(ref("Station"))}, ["stations"]),
    "NewStation": obj({"name": s(), "app": s("One of `GET /auth/apps`."), "login_without_code": {"type": "boolean", "default": False, "description": "Let a person with the second step on log in at this station with the password alone. Only a person sets it."}, **PROOF}, ["name", "app"]),
    "StationChange": obj({"login_without_code": B, **PROOF}, ["login_without_code"]),
    "AuthSessionList": obj({"sessions": arr(ref("AuthSession"))}, ["sessions"]),
    "Refreshed": obj({"expires_s": I}, ["expires_s"]),
    "LoggedOutAll": obj({"closed": I}, ["closed"]),
    "AuthPolicy": obj({
        "switches": arr(obj({"key": s(), "value": {}, "safe": B}, ["key", "value", "safe"])),
        "attention": arr(S), "extra_apps": arr(S),
        "editable": arr(S, description="The keys `PUT /auth/policy` can change while the server runs."),
        "restart_required": arr(S, description="The `editable` keys whose change is kept at once but is read when the server starts (`network_open`: the address cannot change under a server that is listening)."),
        "changed": obj({
            "key": s(), "from": {"description": "The value before (hidden as `***` for a secret key)."}, "to": {"description": "The value now."},
            "apply": {"type": "string", "enum": ["now", "restart"], "description": "`now`: in force already. `restart`: kept, and read when the server starts."}, "restart_required": B,
        }, ["key", "from", "to", "apply", "restart_required"], description="Only in the answer to `PUT /auth/policy`: what the change was and whether it needs a restart."),
    }, ["switches", "attention", "extra_apps"], description="The switches of security of `server.cfg` with their values (never a secret) and, in `attention`, those that are looser than the recommended value."),
    "SettingsContract": obj({
        "schema": s("`eh3d.settings.contract/1`."), "server_version": s("The version of the server that answers."), "languages": arr(S),
        "read": {"type": "object", "additionalProperties": True}, "write": {"type": "object", "additionalProperties": True, "description": "The ways to write: `policy` (`PUT /auth/policy`), `api` (`PUT /settings/values`, writes `server.cfg`) and `file` (`server.cfg`, no route)."},
        "pending_restart": {"type": "object", "additionalProperties": True, "description": "Only in the answer of the server: the settings of `PUT /settings/values` whose value in `server.cfg` is not the one it runs with."},
        "groups": arr({"type": "object", "additionalProperties": True}),
        "settings": arr(obj({
            "key": s(), "group": s(), "type": {"type": "string", "enum": ["boolean", "integer", "string", "list"]}, "format": s(), "min": I, "max": I, "max_length": I, "unit": s(),
            "default": {}, "apply": {"type": "string", "enum": ["now", "restart"]},
            "write": {"type": "object", "additionalProperties": True, "description": "`via` is `policy` (method and path of the route that writes the key) or `file` (method and path are null)."},
            "role": nullable(S), "scope": nullable(S), "confirm_when_looser": B, "secret": B, "risk": {"type": "string", "enum": ["none", "security", "exposure", "capacity", "machine", "data"]},
            "label": {"type": "object", "additionalProperties": S}, "help": {"type": "object", "additionalProperties": S}, "warning": {"type": "object", "additionalProperties": S},
        }, ["key", "group", "type", "default", "apply", "write", "confirm_when_looser", "secret", "risk", "label", "help", "warning"])),
        "values": {"type": "object", "additionalProperties": True, "description": "The value in force of every key that is not secret; a secret key has none."},
    }, ["schema", "server_version", "languages", "write", "groups", "settings", "values"],
        description="Every key of `server.cfg` with its type, range, default, group, whether a change is read at once, the route that writes it, and its label, help and warning in en, es, de, fr, it, ja, zh and pt; the same document as `docs/settings-contract.json` plus `server_version` and `values`."),
    "AuthApps": obj({"apps": arr(S), "known_only": B}, ["apps", "known_only"]),
    "SettingsValues": obj({
        "schema": s("`eh3d.settings.values/1`."), "server_version": s("The version of the server that answers."),
        "contract_hash": s("The SHA-256 (hex) of the contract document with LF line ends; a client that holds a copy of the contract reads it again only when this changes."),
        "count": I,
        "settings": {"type": "object", "description": "By key of the contract.", "additionalProperties": obj({
            "v": {"description": "The value in force; `***` for a key marked `secret`; absent for a key whose format is `path`."},
            "origin": {"type": "string", "enum": ["file", "override"], "description": "`override` when a change through the security page differs from `server.cfg`; absent for a secret key."},
            "editable": B, "secret": B, "hidden": B, "truncated": B,
        }, ["editable"])},
    }, ["schema", "server_version", "contract_hash", "count", "settings"],
        description="The light, read-only view of the settings: a few kilobytes, no texts, no secret and no path."),
})

op("POST", "/auth/login", "auth", "none", "Log in for an application", body="AppLoginRequest", ok=(200, "AppLoginResponse", "application/json"),
   errors=["bad_credentials", "throttled", "bad_app", "totp_required", "totp_invalid", "totp_used"],
   desc="Like `POST /login`, and the login says which application it is for. Wrong passwords block the name (`auth_max_failures`, `auth_lockout_s`) and the address (`login_ip_limit`); "
        "a person has at most `auth_max_sessions` logins open (the oldest is closed). Every login, failure and refusal is in the audit, never the password or the token. "
        "With `auth_remember_cookie` on, a login that sends the headers `X-EH3D-Remember: 1` and `X-EH3D-Client` (and, when it sends an `Origin`, the one of the server) also gets the token in an HttpOnly, "
        "SameSite=Strict cookie (`Secure` when the server has its own certificate) under `/api/`, and the answer says `cookie: true`; a request that has no `Authorization` header is then judged by that cookie "
        "when it carries `X-EH3D-Client` and an `Origin` that, if present, is the server's. The token in `Authorization` keeps working and wins. Logging out takes the cookie away.",
   example={"name": "juan", "password": "a long password", "app": "studio"})
op("POST", "/auth/logout", "auth", "any", "End the login")
op("POST", "/auth/logout-all", "auth", "person", "End every login of the caller", ok=(200, "LoggedOutAll", "application/json"))
op("POST", "/auth/refresh", "auth", "person", "Renew the login", ok=(200, "Refreshed", "application/json"), errors=["unknown_session"],
   desc="The login lasts again as long as a login does, but never past `auth_refresh_max_hours` from the moment it was made. The token stays the same.")
op("GET", "/auth/session", "auth", "any", "The claims of the login", ok=(200, "AuthClaims", "application/json"),
   example={"name": "juan", "role": "admin", "is_token": False, "app": "studio"})
op("GET", "/auth/sessions", "auth", "any", "List the open logins of the caller", ok=(200, "AuthSessionList", "application/json"), errors=["forbidden"],
   query=[q("all", B, "Every login of every person; only for an administrator.")],
   desc="The newest first, with the application, the address and when each was last seen; `current` marks the one that asks. A token of a program has none.")
op("DELETE", "/auth/sessions/{id}", "auth", "person", "Close one login", errors=["unknown_session"],
   desc="A person closes their own logins; an administrator closes anybody's. The id is the one the list shows. The token of that login stops working at once.")
op("GET", "/auth/policy", "auth", "admin", "See the switches of security", scope="admin:policy", ok=(200, "AuthPolicy", "application/json"),
   desc="What Studio shows in its security page: the values of the switches in `server.cfg` and which of them deserve attention. No secret is ever in it.")
op("GET", "/auth/motion-unlock", "auth", "any", "Whether this login has to type its password to move a machine by hand", ok=(200, "MotionStatus", "application/json"), errors=["forbidden"],
   desc="Asking does not make an unlock last longer. A token of a program has no login.")
op("POST", "/auth/motion-unlock", "auth", "operator", "Type the password again to move a machine by hand", scope="jobs:start", body="MotionUnlockRequest", ok=(200, "MotionStatus", "application/json"), errors=["wrong_password", "throttled"],
   desc="Only a person. The unlock lasts `motion_unlock_s` seconds without use; each hold, beat, jog or test fire of this login starts the time again. Wrong passwords count like the wrong passwords of a login. A login of Studio needs it; other logins are not asked.",
   example={"password": "a long password"})
op("DELETE", "/auth/motion-unlock", "auth", "any", "Lock this login again and let its holds go", ok=(200, "MotionStatus", "application/json"), errors=["forbidden"],
   desc="What the page does when the person leaves it. A move a hold allowed that may still be going is stopped.")
op("GET", "/auth/stations", "auth", "admin", "List the registered stations", scope="admin:tokens", ok=(200, "StationList", "application/json"),
   desc="Never their keys.")
op("POST", "/auth/stations", "auth", "admin", "Register a station", scope="admin:tokens", body="NewStation", ok=(201, "Station", "application/json"), errors=["bad_app", "bad_name", "station_limit", "forbidden", *PROOF_ERRORS],
   desc="With `login_without_code` the person types the password of the login again (`account_password`, and `code` with the second step on). A station is a computer or a panel of the workshop. The answer has its key, shown this once; a login made with it gets the application given here. With `auth_start_needs_station` on, only a login at a station sets a machine that moves going.",
   example={"name": "bench-1", "app": "studio"})
op("PUT", "/auth/stations/{id}", "auth", "admin", "Let a station log in without the code, or not", scope="admin:tokens", body="StationChange", ok=(200, "Station", "application/json"), errors=["unknown_station", "forbidden", *PROOF_ERRORS],
   desc="Off for every station until an administrator switches it on; only a person switches it on, typing the password of the login again (`account_password`, and `code` with the second step on). Switching it off closes the logins made at the station (`closed`).")
op("DELETE", "/auth/stations/{id}", "auth", "admin", "Remove a station", scope="admin:tokens", ok=(200, "MachineOperation", "application/json"), errors=["unknown_station"],
   desc="Its key no longer logs in and the logins made with it are closed (`closed`).")
# -- two-step sign-in (docs/AUTH.md)
SCHEMAS.update({
    "TotpStatus": obj({"enabled": B, "recovery_left": I}, ["enabled", "recovery_left"]),
    "TotpPassword": obj({"password": s()}, ["password"]),
    "TotpCode": obj({"code": s("The 6 digits of the authenticator app.")}, ["code"]),
    "TotpProof": obj({"password": s(), "code": s("A code of the app or a recovery code.")}, ["password", "code"]),
    "TotpSetup": obj({"secret": s("Base32, shown this once."), "uri": s("The `otpauth://` address a QR code carries."), "digits": I, "period_s": I, "expires_in_s": I}, ["secret", "uri", "digits", "period_s", "expires_in_s"]),
    "TotpCodes": obj({"recovery_codes": arr(S, description="Shown this once; each works one time.")}, ["recovery_codes"]),
})
op("GET", "/auth/totp", "auth", "person", "Whether the own account signs in with a second step", ok=(200, "TotpStatus", "application/json"), errors=["forbidden"])
op("POST", "/auth/totp/setup", "auth", "person", "Make the secret of an authenticator app", body="TotpPassword", ok=(200, "TotpSetup", "application/json"),
   errors=["wrong_password", "throttled", "totp_already_enabled", "forbidden", "storage"], desc="It waits 10 minutes for its first code; nothing changes until then.")
op("POST", "/auth/totp/enable", "auth", "person", "Turn two-step sign-in on with the first code", body="TotpCode", ok=(200, "TotpCodes", "application/json"),
   errors=["totp_invalid", "totp_no_setup", "totp_already_enabled", "throttled", "forbidden", "storage"], desc="Closes the other logins of the person.")
op("POST", "/auth/totp/disable", "auth", "person", "Turn two-step sign-in off", body="TotpProof", errors=["wrong_password", "totp_invalid", "totp_used", "totp_not_enabled", "throttled", "forbidden", "storage"])
op("POST", "/auth/totp/recovery-codes", "auth", "person", "Make new recovery codes", body="TotpProof", ok=(200, "TotpCodes", "application/json"),
   errors=["wrong_password", "totp_invalid", "totp_used", "totp_not_enabled", "throttled", "forbidden", "storage"])
op("DELETE", "/users/{name}/totp", "admin", "admin", "Take two-step sign-in off another person", scope="admin:users", body="AccountProof", body_required=False,
   errors=["unknown_user", "totp_not_enabled", "forbidden", "storage", "account_password_required", "account_code_required", "wrong_password", "totp_invalid", "totp_used", "throttled"],
   desc="A person who is an administrator only, and not their own account, who types the password of the login again (`account_password`, and `code` with the second step on). Their logins are closed.")
op("GET", "/auth/apps", "auth", "any", "The applications the server accepts", ok=(200, "AuthApps", "application/json"))
op("GET", "/settings/contract", "admin", "admin", "The contract of the settings and their values", scope="admin:policy", ok=(200, "SettingsContract", "application/json"),
   desc="Every key of `server.cfg` with its type, range, default, group, label, short help and warning in eight languages, whether a change is read at once or when the server starts, "
        "and the route that writes it (`PUT /auth/policy` for the keys in `editable`, `PUT /settings/values` for those whose `write.via` is `api`; the others are set in `server.cfg`). `values` has the value in force of each key; a key marked `secret` has none. "
        "The same document is `docs/settings-contract.json`, which the clients copy and check against the server.")
op("GET", "/settings/values", "admin", "viewer", "The values in force of the settings, light and read only", ok=(200, "SettingsValues", "application/json"),
   ok_desc="The values, with an `ETag` (the SHA-256 of the answer in quotes) and `Cache-Control: private, no-cache`.",
   query=[q("keys", S, "Comma separated keys of the contract; the answer lists only these."), q("group", S, "The id of a group of the contract; the answer lists only its keys.")],
   errors=["bad_request"],
   desc="For the screens of the machines and any client that logs in as an operator or a viewer: for each key of `server.cfg`, the value in force (`v`), where it comes from (`origin`) and whether "
        "`PUT /auth/policy` changes it (`editable`). A secret key shows `***` and a key that is a path of the computer is `hidden`; there are no texts, so the answer is a few kilobytes "
        "(never more than 16 KiB). `contract_hash` says whether the copy of the contract that the client holds is still the one of this server. `If-None-Match` with the tag is answered `304` with no body. "
        "A refusal is in the audit like the others.",
   responses={"304": {"description": "The answer is the one the `If-None-Match` header names; no body."}})

# -- policy changes, keys and audit (docs/AUTH.md), the quota of the store and the design run (docs/DESIGN_RUN.md)
SCHEMAS.update({
    "SettingChange": obj({
        "key": s("A setting whose `write.via` is `api` in `GET /settings/contract`."), "value": {"description": "A boolean or a whole number, as the key takes."},
    }, ["key", "value"], description="Writes one setting in `server.cfg`; the server reads it when it starts again."),
    "SettingWritten": obj({
        "key": s(), "from": {"description": "The value the file gave before."}, "to": {"description": "The value the file gives now."},
        "changed": {"type": "boolean", "description": "False when the file already said so."}, "apply": s("`restart`."),
        "restart_required": {"type": "boolean", "description": "True while the running server has another value than the file."},
    }, ["key", "from", "to", "changed", "apply", "restart_required"]),
    "PolicyChange": obj({
        "key": s("One of `editable` in `GET /auth/policy`."), "value": {"description": "A boolean or a whole number, as the key takes."},
        "confirm_weak": {"type": "boolean", "default": False, "description": "Needed when the new value is looser than the recommended one."},
        "account_password": s("The password of the login, typed again: needed by a change that lowers the security, and to switch `backup_enabled` on.", writeOnly=True),
        "code": s("With `account_password`, the code of the second step or a recovery code, for a person who has it on."),
    }, ["key", "value"], description="Changes one switch of security while the server runs. The change is kept in `policy.json` of the data folder and wins over `server.cfg` for that key."),
    "AuthKeys": obj({
        "tokens": arr(obj({
            "id": s(), "name": s(), "role": ref("Role"), "created": I, "last_used": nullable(I), "expires": nullable(I), "age_s": I, "template": nullable(S),
        }, ["id", "name", "role", "created", "age_s"])),
        "tls": obj({"configured": B, "sha256": nullable(s("SHA-256 of the certificate, in hexadecimal."))}, ["configured", "sha256"],
                   description="The certificate that `tls_cert_file` names, the one the proxy in front of the server shows; the server does not terminate TLS itself."),
    }, ["tokens", "tls"], description="Identifiers, ages and the fingerprint of the certificate; never a secret."),
    "AuditLine": obj({"at": I, "event": s(), "who": s()}, ["at", "event"], extra=True, description="The fields the event was written with (`who`, `role`, `ip`, ...); never a password or a token."),
    "AuditLines": obj({"enabled": B, "lines": arr(ref("AuditLine"))}, ["enabled", "lines"], description="The newest first. `enabled` is false when `audit_file` is off and there is nothing to read."),
    "AppQuota": obj({
        "app": s(),
        "limits": obj({"project_max_mb": I, "project_max_file_mb": I, "project_max_files": I, "project_max_projects": I},
                      ["project_max_mb", "project_max_file_mb", "project_max_files", "project_max_projects"]),
        "usage": obj({"projects_in_app": I, "projects_left": I, "visible_projects": I, "bytes": I, "files": I},
                     ["projects_in_app", "projects_left", "visible_projects", "bytes", "files"]),
        "projects": arr(obj({"id": s(), "name": s(), "bytes": I, "files": I, "bytes_left": I, "files_left": I}, ["id", "name", "bytes", "files", "bytes_left", "files_left"])),
    }, ["app", "limits", "usage", "projects"], description="The limits of the store and what the application uses of them, for the projects the caller sees (at most 200 listed, the last changed first)."),
    "DesignJobRequest": obj({
        "kind": {"type": "string", "enum": ["check", "bom", "fabpack", "panel"]},
        "project": s("The id of a project of the `pcb` application."),
        "file": s("The board file of the project (`options.file` also works)."),
        "options": obj({
            "profile": s(), "lang": s(), "panel_boards": {"type": "integer", "minimum": 1, "maximum": 1000}, "dnp": arr(S),
        }, description="Only `fabpack` takes options (`profile`, `lang`, `panel_boards`, `dnp`); the other kinds take none."),
    }, ["kind", "project"], extra=True),
})
op("PUT", "/settings/values", "admin", "admin", "Write a setting of server.cfg", scope="admin:policy", body="SettingChange", ok=(200, "SettingWritten", "application/json"),
   errors=["bad_setting", "setting_not_stricter", "setting_not_writable", "settings_file", "settings_write_off"],
   desc="One setting at a time, only those whose `write.via` is `api` in `GET /settings/contract` (a list of what is allowed: nothing that can loosen a protection is in it; a limit, whose `write.mode` is `tighten_only`, "
        "is accepted only when it is not higher than the value in force, else `setting_not_stricter`). The line of `server.cfg` is "
        "changed with its comments kept, the new file is read as at the start before it replaces the old one all at once, and the change is in the audit. The server takes it when it starts again. "
        "The switch `settings_write` of `server.cfg` (on by default) turns the route off.")
op("PUT", "/auth/policy", "auth", "admin", "Change a switch of security while the server runs", scope="admin:policy", body="PolicyChange", ok=(200, "AuthPolicy", "application/json"),
   errors=["bad_policy", "weak_confirm_required", "forbidden", "storage", "account_password_required", "account_code_required", "wrong_password", "totp_invalid", "totp_used", "throttled"],
   desc="One switch at a time, answering the new policy and, in `changed`, whether the change is in force (`now`) or read when the server starts (`restart`). Only the keys in `editable` can change "
        "(`GET /settings/contract` says which key is written here and which one only in `server.cfg`; a key of the file is refused with `bad_policy` and its name). A value looser than recommended "
        "(`safe: false`) changes nothing unless the body says `confirm_weak: true`. A change that lowers the security (also within the recommended values) is for a person, who sends `account_password` and, with the second step on, `code`; a token of a program is `403 forbidden` there. Hardening asks nothing. Every change is in the audit with the old and the new value, never a secret.",
   example={"key": "password_min_len", "value": 12})
op("GET", "/auth/keys", "auth", "admin", "The identifiers of the keys and the fingerprint of the certificate", scope="admin:tokens", ok=(200, "AuthKeys", "application/json"),
   desc="The tokens of programs by id, name, role and age, and the SHA-256 fingerprint of the certificate named by `tls_cert_file`. No secret is ever in it.")
op("GET", "/audit", "admin", "admin", "Read the audit", scope="admin:policy", ok=(200, "AuditLines", "application/json"),
   query=[q("since", I, "Only the lines from this moment (seconds since 1970)."), q("until", I, "Only the lines up to this moment."),
          q("who", S, "Only the lines of this person or token."), q("event", S, "Only this event."),
          q("limit", {"type": "integer", "minimum": 1, "maximum": 1000}, "Up to this many lines (100).")],
   desc="Reads `audit.jsonl` and the older copies it was set aside as, the newest first. `chain_broken` says where the chain of its lines stops.")
op("GET", "/apps/{app}/quota", "store", "viewer", "The limits of the store and what the application uses", scope="projects:read", ok=(200, "AppQuota", "application/json"),
   errors=["bad_app"], desc="`project_max_mb`, `project_max_file_mb`, `project_max_files` and `project_max_projects` with the use, so that a client shows the limit and not only the use.")
op("POST", "/apps/pcb/jobs", "work", "operator", "Run the design program on a board of a project", scope="jobs:prepare", body="DesignJobRequest", ok=(201, "WorkJob", "application/json"),
   errors=["design_run_unavailable", "bad_design_request", "unknown_project", "unknown_file", "bad_filename", "queue_full", "forbidden_scope"],
   desc="Runs the installed program (`design_program`) with `design_run` on, no shell and an empty environment, in a folder of its own, with a time and an output limit. The job is in the queue "
        "(plugin `phoenix`) and ends `done` or `failed`; the report is written to the project as `reports/<kind>.json`. The token also needs `projects:write`. Without the setting: `501 design_run_unavailable`.",
   example={"kind": "check", "project": "p-0190", "file": "board.json", "options": {}})

# -- the records of the pick-and-place processes and of the material tests of a laser (src/records.rs); records only, nothing moves a machine
PHASE = obj({"name": s(maxLength=48), "tasks": arr(S, minItems=1, maxItems=16), "state": {"type": "string", "enum": ["pending", "going", "done"]},
             "loadout": arr(S, maxItems=64)}, ["name", "tasks", "state"])
PROCESS_PROPS = {"name": s(maxLength=80), "job": nullable(s(maxLength=80)), "phases": arr(PHASE, minItems=1, maxItems=16)}
MATERIAL_PROPS = {"material": s(maxLength=80), "thickness_mm": nullable(N), "kind": {"type": "string", "enum": ["power_speed", "interval", "kerf", "cut"]},
                  "power_pct": N, "speed_mm_min": N, "passes": {"type": "integer", "minimum": 1, "maximum": 100}, "interval_mm": nullable(N), "kerf_mm": nullable(N),
                  "machine": nullable(s(maxLength=80)), "note": nullable(s(maxLength=500))}
SCHEMAS.update({
    "ProcessInput": obj({**PROCESS_PROPS, "revision": nullable(I)}, ["name", "phases"], description="`revision` is the one that was read: needed to change a process."),
    "Process": obj({"id": S, **PROCESS_PROPS, "revision": I, "by": S, "created": I, "updated": I}, ["id", "name", "revision", "phases", "by", "created", "updated"]),
    "ProcessList": obj({"processes": arr(ref("Process"))}, ["processes"]),
    "MaterialInput": obj(MATERIAL_PROPS, ["material", "kind", "power_pct", "speed_mm_min", "passes"]),
    "MaterialTest": obj({"id": S, **MATERIAL_PROPS, "by": S, "created": I}, ["id", "material", "kind", "power_pct", "speed_mm_min", "passes", "by", "created"]),
    "MaterialTestList": obj({"tests": arr(ref("MaterialTest"))}, ["tests"]),
})
RECORD_READ = dict(scope="machines:view")
RECORD_WRITE = dict(scope="jobs:prepare")
op("GET", "/pnp/processes", "records", "viewer", "List the processes of the pick-and-place boards", ok=(200, "ProcessList", "application/json"), **RECORD_READ)
op("POST", "/pnp/processes", "records", "operator", "Keep the process of a board", body="ProcessInput", ok=(201, "Process", "application/json"),
   errors=["bad_record", "too_big", "storage"], **RECORD_WRITE,
   desc="The phases done come first, at most one is going and the rest are pending. 500 processes at the most. A record only: nothing moves.")
op("GET", "/pnp/processes/{id}", "records", "viewer", "Read the process of a board", ok=(200, "Process", "application/json"), errors=["unknown_record"], **RECORD_READ)
op("PUT", "/pnp/processes/{id}", "records", "operator", "Change the process of a board", body="ProcessInput", ok=(200, "Process", "application/json"),
   errors=["bad_record", "unknown_record", "record_conflict", "storage"], **RECORD_WRITE,
   desc="`revision` is the one that was read, else `409 record_conflict`. A phase that has begun keeps its name, its tasks and its load-out, and its state never goes back.")
op("DELETE", "/pnp/processes/{id}", "records", "operator", "Remove the process of a board", errors=["unknown_record", "storage"], **RECORD_WRITE)
op("GET", "/laser/material-tests", "records", "viewer", "List the results of the material tests of a laser, the newest first", ok=(200, "MaterialTestList", "application/json"),
   query=[q("material", S, "Only the results of this material, in any letter case.")], **RECORD_READ)
op("POST", "/laser/material-tests", "records", "operator", "Keep the result of a material test", body="MaterialInput", ok=(201, "MaterialTest", "application/json"),
   errors=["bad_record", "too_big", "storage"], **RECORD_WRITE, desc="2000 results at the most. A record only: it changes no limit of a machine.")
op("DELETE", "/laser/material-tests/{id}", "records", "operator", "Remove the result of a material test", errors=["unknown_record", "storage"], **RECORD_WRITE)

# ---------------------------------------------------------------------------------------------------------------------------------------
# Building the document


def catalog() -> dict[str, dict]:
    items = json.loads((ROOT / "docs" / "error-codes.json").read_text(encoding="utf-8"))
    return {item["code"]: item for item in items}


def cargo_version() -> str:
    found = re.search(r'(?m)^version\s*=\s*"([^"]+)"', (ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    if not found:
        raise SystemExit("Cargo.toml has no version")
    return found.group(1)


def operation_id(method: str, path: str) -> str:
    words = re.sub(r"[{}]", "", path).strip("/").replace("-", "_").split("/")
    return method.lower() + "_" + "_".join(words)


def schema_of(value) -> dict:
    return ref(value) if isinstance(value, str) else value


def build_operation(spec: dict, codes: dict[str, dict]) -> dict:
    role = spec["role"]
    errors = list(spec["errors"])
    if role != "none":
        errors.append("unauthorized")
    if role in ("person", "operator", "admin"):
        errors.append("forbidden")
    if spec["scope"]:
        errors.append("forbidden_scope")
    if spec["body"] is not None and spec["body_media"] == "application/json":
        errors.append("bad_request")
    for code in errors:
        if code not in codes:
            raise SystemExit(f"{spec['method']} {spec['path']}: the code {code} is not in docs/error-codes.json")
    responses: dict[str, dict] = {}
    status, schema, media = spec["ok"]
    ok_response: dict = {"description": spec["ok_desc"]}
    if schema is not None:
        content: dict = {"schema": schema_of(schema)}
        if spec["example"] is not None and spec["method"] != "POST":
            content["example"] = spec["example"]
        ok_response["content"] = {media: content}
    if schema == "Ok":
        ok_response["content"][media]["example"] = {"ok": True}
    responses[str(status)] = ok_response
    by_status: dict[str, list[str]] = {}
    for code in dict.fromkeys(errors):
        by_status.setdefault(str(codes[code]["status"]), []).append(code)
    for status_text, group in sorted(by_status.items()):
        responses[status_text] = {
            "description": "Refused with " + ", ".join(f"`{code}`" for code in sorted(group)) + ".",
            "content": {"application/json": {"schema": ref("ErrorBody"), "example": {"error": sorted(group)[0], "detail": ""}}},
        }
    for status_text, response in (spec["responses"] or {}).items():
        responses[status_text] = response
    description = spec["desc"]
    role_text = {"none": "No login.", "any": "Any login or token.", "person": "A person logged in (not a token).", "viewer": "Role viewer or higher.",
                 "operator": "Role operator or higher.", "admin": "Role admin."}[role]
    description = (description + " " if description else "") + role_text + (f" Scope `{spec['scope']}` if the token is limited by scopes." if spec["scope"] else "")
    operation: dict = {
        "operationId": operation_id(spec["method"], spec["path"]),
        "tags": [spec["tag"]],
        "summary": spec["summary"],
        "description": description,
        "x-role": role,
        "x-scope": spec["scope"],
        "x-error-codes": sorted(dict.fromkeys(errors)),
    }
    if spec["scope"] is None:
        del operation["x-scope"]
    names = re.findall(r"\{(\w+)\}", spec["path"])
    parameters = [{"name": n, "in": "path", "required": True, "description": PATH_PARAMS[n], "schema": S} for n in names] + spec["query"]
    if parameters:
        operation["parameters"] = parameters
    if spec["body"] is not None:
        content = {"schema": schema_of(spec["body"])}
        if spec["example"] is not None and spec["method"] in ("POST", "PUT"):
            content["example"] = spec["example"]
        operation["requestBody"] = {"required": spec["body_required"], "content": {spec["body_media"]: content}}
    if spec["security"] is not None:
        operation["security"] = spec["security"]
    elif role == "none":
        operation["security"] = []
    operation["responses"] = responses
    return operation


def build() -> dict:
    codes = catalog()
    paths: dict[str, dict] = {}
    seen: set[tuple[str, str]] = set()
    for spec in OPERATIONS:
        key = (spec["method"], spec["path"])
        if key in seen:
            raise SystemExit(f"{key} is described twice")
        seen.add(key)
        paths.setdefault(spec["path"], {})[spec["method"].lower()] = build_operation(spec, codes)
    ids = [operation["operationId"] for item in paths.values() for operation in item.values()]
    if len(ids) != len(set(ids)):
        raise SystemExit("two operations have the same operationId")
    return {
        "openapi": "3.1.0",
        "info": {
            "title": "EH3D Server API",
            "version": cargo_version(),
            "summary": "The REST and websocket interface of the EH3D server.",
            "description": (
                "Everything is under `/api/v1/` and answers JSON. A mistake is `{\"error\": \"<code>\", \"detail\": \"...\"}` with the status that fits; the codes are the "
                "catalog in `docs/error-codes.json`. Except the health check, the first set-up and the login, every request carries `Authorization: Bearer <token>`: the token "
                "of a login or the token of a program. A viewer reads, an operator also prepares, starts, stops and confirms jobs, an administrator also manages users, tokens "
                "and machines; a token may be limited further by scopes. Limits: passwords are 8 to 128 characters, a request body is at most `max_body_mb` of `server.cfg` "
                "(else `too_big`), a ticket is good for one use within 30 seconds, and five wrong passwords block a name for a while (`throttled`). "
                "`docs/API.md` explains the behaviour; this document is the contract of the routes."
            ),
            "license": {"name": "GPL-3.0-or-later", "identifier": "GPL-3.0-or-later"},
        },
        "servers": [{"url": PREFIX, "description": "The default port of the server is 18200."}],
        "tags": [{"name": name, "description": text} for name, text in TAGS],
        "paths": paths,
        "components": {
            "securitySchemes": {
                "bearerAuth": {"type": "http", "scheme": "bearer", "description": "The token of a login (`POST /login`) or of a program (`POST /tokens`)."},
                "ticketAuth": {"type": "apiKey", "in": "query", "name": "ticket", "description": "A ticket from `POST /tickets`, for the camera and the websocket."},
            },
            "schemas": SCHEMAS,
        },
        "security": SECURITY_BEARER,
    }


# ---------------------------------------------------------------------------------------------------------------------------------------
# YAML (block style; strings that are not plain words are written as JSON strings, which YAML reads the same)

PLAIN = re.compile(r"^[A-Za-z_][A-Za-z0-9_./-]*( [A-Za-z0-9_./-]+)*$")
RESERVED = {"true", "false", "null", "yes", "no", "on", "off", "y", "n", "~"}


def scalar(value) -> str:
    if value is None:
        return "null"
    if value is True:
        return "true"
    if value is False:
        return "false"
    if isinstance(value, (int, float)):
        return json.dumps(value)
    text = str(value)
    if PLAIN.match(text) and text.lower() not in RESERVED:
        return text
    return json.dumps(text, ensure_ascii=False)


def key_text(key: str) -> str:
    return scalar(key)


def to_yaml(value, indent: int = 0) -> list[str]:
    pad = "  " * indent
    lines: list[str] = []
    if isinstance(value, dict):
        if not value:
            return [pad + "{}"]
        for key, item in value.items():
            if isinstance(item, (dict, list)) and item:
                lines.append(f"{pad}{key_text(key)}:")
                lines.extend(to_yaml(item, indent + 1))
            else:
                text = "{}" if item == {} and isinstance(item, dict) else "[]" if item == [] and isinstance(item, list) else scalar(item)
                lines.append(f"{pad}{key_text(key)}: {text}")
    elif isinstance(value, list):
        for item in value:
            if isinstance(item, dict) and item:
                inner = to_yaml(item, indent + 1)
                lines.append(f"{pad}- {inner[0].lstrip()}")
                lines.extend(inner[1:])
            elif isinstance(item, list) and item:
                inner = to_yaml(item, indent + 1)
                lines.append(f"{pad}- {inner[0].lstrip()}")
                lines.extend(inner[1:])
            else:
                text = "{}" if item == {} and isinstance(item, dict) else "[]" if item == [] and isinstance(item, list) else scalar(item)
                lines.append(f"{pad}- {text}")
    else:
        lines.append(pad + scalar(value))
    return lines


def yaml_text(doc: dict) -> str:
    header = "# The contract of the REST interface of the EH3D server (OpenAPI 3.1).\n# Written by tools/make_openapi.py from the same table as openapi.json: do not edit by hand.\n"
    return header + "\n".join(to_yaml(doc)) + "\n"


def json_text(doc: dict) -> str:
    return json.dumps(doc, indent=2, ensure_ascii=False) + "\n"


# ---------------------------------------------------------------------------------------------------------------------------------------
# ROUTES.md

AUTH_TEXT = {"none": "none", "any": "any login or token", "person": "a person", "viewer": "viewer", "operator": "operator", "admin": "admin"}


def router_path(path: str) -> str:
    return PREFIX + re.sub(r"\{(\w+)\}", r":\1", path)


def routes_rows(doc: dict) -> list[tuple[str, str, str, str]]:
    rows = []
    for path, item in doc["paths"].items():
        for method, operation in item.items():
            auth = AUTH_TEXT[operation["x-role"]]
            if operation.get("x-scope"):
                auth += f" + `{operation['x-scope']}`"
            rows.append((router_path(path), method.upper(), auth, operation["summary"]))
    order = {"GET": 0, "POST": 1, "PUT": 2, "DELETE": 3, "HEAD": 4}
    rows.sort(key=lambda r: (r[0], order[r[1]]))
    return rows


def routes_text(doc: dict) -> str:
    out = [
        "# Routes of the server",
        "",
        "Every route of the router, with the method, who may call it and what it does. This table is written by `tools/make_openapi.py` from the same table as "
        "`docs/openapi.yaml`, the contract of the interface (with the schemas, the examples and the error codes of each route); do not edit it by hand.",
        "",
        "| Route | Method | Auth | Description |",
        "|---|---|---|---|",
    ]
    for route, method, auth, summary in routes_rows(doc):
        out.append(f"| `{route}` | {method} | {auth} | {summary} |")
    out.append("")
    return "\n".join(out)


def outputs() -> dict[str, str]:
    doc = build()
    return {"docs/openapi.json": json_text(doc), "docs/openapi.yaml": yaml_text(doc), "docs/ROUTES.md": routes_text(doc)}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--check", action="store_true", help="exit 1 when a written file is not what the table gives")
    args = parser.parse_args()
    files = outputs()
    problems = []
    for name, text in files.items():
        path = ROOT / name
        if args.check:
            current = path.read_bytes().decode("utf-8").replace("\r\n", "\n") if path.is_file() else None
            if current != text:
                problems.append(f"{name} is not what tools/make_openapi.py writes: run it")
        else:
            path.write_bytes(text.encode("utf-8"))
            print(f"wrote {name}")
    for problem in problems:
        print("  FAIL", problem)
    if args.check:
        print("MAKE_OPENAPI=" + ("FAIL" if problems else "PASS"))
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
