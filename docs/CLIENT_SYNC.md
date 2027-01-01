# Keeping the clients in step with the server

Studio, the Android and iOS apps, the panel next to the machine and the programs of the suite must be able to show, turn on and turn off **every switch and every setting of the
server**, and must follow each new one the server gets. Two files, both written from the code of this repository, carry that. A client copies them and checks its copy against
the server; it does not keep a list of its own.

| What the clients need | The file they copy | The generator that writes it and checks it | What a client checks |
| --- | --- | --- | --- |
| The sentence for every warning of a drilling or routing view (`view.warnings[].code`) | `docs/warning-codes.json` (code and `message` in en, es, de, fr, it, ja, zh, pt-PT) | `tests/warnings.rs` (`EH3D_WRITE_EXAMPLES=1 cargo test --test warnings` writes it) | that each warning code has its text in the eight languages of the client; the new one is `compensate_without_cutter` |
| The sentence for every error code | `docs/error-codes.json` (code, status, description) | `tests/errors.rs` (`EH3D_WRITE_EXAMPLES=1 cargo test --test errors` writes it) | that each code has its text in the eight languages of the client |
| Every setting and switch, with its texts | `docs/settings-contract.json` (`eh3d.settings.contract/1`) | `python tools/gen_settings_contract.py` (`--check` in the CI) | that its copy is the file of the server and that every key it shows is in it |
| Every route | `docs/openapi.json` | `python tools/make_openapi.py` (`--check` in the CI) | that every route it calls is in the document |

## A job that goes on after a stop: the further questions

A G-code job that goes on may wait up to three times, each time with `pause.kind = "resume"`. When `pause.power_on` is `true`, confirming switches the spindle or the laser on again; when
`pause.plunge` is `true`, the head is over the point and confirming takes the tool down into the work. A
client says so on the screen for each of the two, sends back the `pause.question` it shows (an answer without it is refused with `409 question_required`, whatever `answer_needs_question` says) and never
answers it by itself.

The pause of a G-code job of a laser ends the same way (`grbl_laser_pause_confirm`, on by default): the answer to `pause.kind = "hold"` only asks, and the job then shows `pause.kind = "resume"` with `pause.power_on` and a new `pause.question`. A client shows that question like the one above and sends it only when the person answers it again; it never chains the two answers.

## The pause of a drilling or routing job

`POST /jobs/:id/pause` (and the pause of the work queue) also takes a drilling or routing job. It stays `running` until the end of the hole or path it is on, then waits (`state = "waiting_operator"`) and is answered with `resume` or `confirm`:

| What it waits for | `pause` | The answer |
| --- | --- | --- |
| Held, head clear, spindle turning | `kind: "hold"` | lets the job go on |
| Held, spindle stopped (`pause_spindle = stop`) | `kind: "resume"`, `power_on: true` | starts the spindle; names its question |
| The spindle turns again, head waiting | `kind: "resume"`, `plunge: true` | moves the head and goes down into the work; names its question |

A client never chains the last two answers and never sends either by itself. `cancel` and the stop of the machine work at every one of these waits.

**Telling the person about a stop** (Studio, phones, watches and panels). Both routes of the stop of one machine answer as a machine of `POST /stop-all` does; read `outcome`, never the HTTP status alone, and never the older `stopped` of a server before this one. `stopped`: say stopped (with `evidence: simulator`, stopped in the simulation). `asked`: say that the stop was sent and is not confirmed, and keep the button usable. `not_reached`, `error`, `no_answer`, `refused`: say that the stop did not arrive or may not have, and point to the button of the machine. `idle`: say that the server had nothing to stop and sent nothing. A server without `outcome` in the answer confirms nothing: say sent.

A client that edits machines offers the member `tool_head` (`laser`, `spindle` or empty) and, not sending it, leaves it as it was.

## The switch of the orders to Klipper and OctoPrint printers

One new switch, `printer3d_lan_enabled` (group `machines`, `write.via = "policy"`, **on** by default), and one new error code, `printer_lan_off` (`409`), which needs its sentence in the eight languages. The page that draws the settings from the contract shows the switch by itself; switching it **on** again lowers the security, so it sends `account_password` (and `code`). A client keeps pause, cancel and the emergency stop of a 3D printer usable whatever the switch says. Studio has the copy of the contract and of the error codes; the Android and iOS apps have still to copy them.

## Updating the firmware of a drilling node

One new switch, `node_update_enabled` (group `machines`, `write.via = "policy"`, off by default), and the routes under `/api/v1/node-updates` (`docs/NODE_UPDATE.md`). The new error codes, each needs its sentence in the eight languages: `node_update_off`, `unknown_update_node`, `bad_update_node`, `update_node_exists`, `bad_firmware_image`, `firmware_unsigned`, `firmware_wrong_node`, `firmware_not_newer`, `node_unreachable`, `node_update_disabled`, `node_update_refused` and `nothing_staged`. A client shows the screen only while `GET /api/v1/node-updates` answers `enabled: true` and only to a person who is an administrator; shows the key once, when the node is registered; sends the image, shows `from_version` and `version`, asks for the confirmation and only then sends `confirm: true`; says that the node restarts and asks `info` again to show the version. It never sends the confirmation by itself. For the other nodes the update is still made at their panel.

### HTTPS to the node, and the password again: what Studio and the phone apps send and show

**Change of behaviour.** `send` without `account_password` is now refused with `403 account_password_required`.

* **Sending the image** (`POST /node-updates/{id}/send`): `{"sha256", "confirm": true, "account_password": <the password of the login, typed again>, "code": <code of the second step or a recovery code>}`. `code` only when `GET /auth/totp` says the person has the second step on. Ask for both each time, keep neither, never send them with `image`. A code works once, so confirming a certificate and then sending need two. Show the words of `account_password_required`, `account_code_required`, `wrong_password`, `totp_invalid`, `totp_used` and `throttled`; the checked image stays for its ten minutes, so ask again and resend.
* **Registering**: offer the scheme `http` or `https` (send `scheme`; `http` when it is not sent). Say that over HTTP the panel and the upload travel in clear. After registering an `https` node, show the key and then the certificate step (`certificate_shown`, or `GET .../certificate` when it is `null`).
* **The certificate step**: show `shown_sha256` whole, ask the person to compare it with the one the panel of the node shows, and send `POST /node-updates/{id}/certificate` `{"sha256", "confirm": true, "account_password", "code"}` only after they say it is the same. Never confirm by itself. A node with `scheme: "https"` and `certificate_confirmed: false` shows this step instead of the update.
* **The warning**: a node with `certificate_changed` (not null), or a `409 node_certificate_changed`, is shown as a warning with the confirmed fingerprint, the one shown, that nothing was sent, and that the way out, if the change is theirs, is to revoke and register the node again. No button that accepts the new certificate, and no automatic retry.
* The list and `info` add `scheme`, `certificate_sha256`, `certificate_confirmed` and `certificate_changed` to each node. Two new codes need their sentence in the eight languages: `node_certificate_unconfirmed` and `node_certificate_changed`; copy `docs/error-codes.json` and regenerate the client of `docs/openapi.json` (new route `/node-updates/{id}/certificate`).

### Registering asks for the password, and the warning reaches the phone

**Change of behaviour.** `POST /node-updates` without `account_password` is now refused with `403 account_password_required`.

* **Registering** (Studio): send `account_password` and, with the second step on, `code` in the body of the registration. Ask each time, keep neither.
* **The notice**: a notification `node.certificate_changed` for the administrators, with `data` = `{"node", "name", "machine"}`; every client that lists notifications (Studio, Android, iOS) shows its own sentence in the eight languages.
* **The phones**: the push message `data.eh3d` = `node_certificate` (Android and iOS word it; an older app ignores it). The websocket also carries `{"type": "node_certificate_changed"}`.

## Moving by hand is off by default

A change of behaviour: `jog`, `laser/test-fire` and `hold` answer `409 hand_motion_off` until an administrator switches `hand_motion_enabled` on. `GET /api/v1/auth/motion-unlock` adds `enabled`. Studio shows that it is off and asks for a confirmation each time the panel is unlocked. The phone applications still have to do the same: read `enabled`, say that moving by hand is off on this server (or show the text of `hand_motion_off` in the eight languages) and ask for the confirmation each time the control is armed.

## The contract of the settings

`docs/settings-contract.json` lists every key of `server.cfg` (185 today): its group, type (`boolean`, `integer`, `string`, `list`), range, default and unit, whether a change is in
force at once (`apply: "now"`) or read when the server starts (`apply: "restart"`), the route that writes it, the role and scope it needs, whether it is a secret, the kind of
risk (`none`, `security`, `exposure`, `capacity`, `machine`, `data`) and three texts in each of the eight languages (en, es, de, fr, it, ja, zh and pt of Portugal): the `label`,
a short `help` and the `warning` (how a change is applied and what it risks). The same document, with the value in force of every key that is not a secret in `values` and the
version of the server in `server_version`, is the answer of `GET /api/v1/settings/contract` (administrator, scope `admin:policy`).

How a key is written is in its `write`:

* `write.via = "policy"`: `PUT /api/v1/auth/policy` with `{"key": ..., "value": ..., "confirm_weak": ...}` (and `account_password`, `code` when the change lowers the security, see below), administrator with `admin:policy`. A value looser than recommended needs
  `confirm_weak: true` (`409 weak_confirm_required`). A key or a value that does not fit is `422 bad_policy` and its `detail` names the key. The answer is the new policy and, in
  `changed`, the key, the old and the new value, `apply` and `restart_required`. The change is in the audit (`policy_change`: who, the key, the old and the new value; a secret
  key is written as `***`).
* `write.via = "api"`: `PUT /api/v1/settings/values` with `{"key": ..., "value": ...}`, administrator with `admin:policy`. The server writes the line in `server.cfg`; the value is in force
  after a restart (`apply: "restart"`). The answer has `from`, `to`, `changed` and `restart_required`; `GET /settings/contract` has in `pending_restart` the keys whose value in the file is not
  the running one (the values in `values` stay the running ones). A client says that a restart is needed, handles `bad_setting`, `setting_not_writable`, `settings_file` and
  `settings_write_off` (four new codes, each needs its sentence in the eight languages) and does not offer to change the key when `values.settings_write` is `false`.
  `write.mode` says how: `any` (any value in the range of the key) or `tighten_only` (a limit that a client may only make stricter: with `write.stricter = "lower"`, a value higher than
  the one in force is refused with `422 setting_not_stricter`). The value in force is the lower of what `server.cfg` says (it may wait in `pending_restart`) and what the server runs
  with, so a client offers for such a key only values from the minimum of its range up to the lower of those two, and sends nothing higher: a limit cannot be raised in two steps
  either. The refusal has its sentence in the eight languages in `write.api.tighten.message` of the contract (`{key}`, `{current}` and `{wanted}` are replaced by the client);
  a client that has its own catalog of sentences adds `setting_not_stricter` to it. Raising a limit is done in `server.cfg`; the client says so.
* `write.via = "file"`: the key is set in `server.cfg` and read when the server starts; there is no route. The contract lists it so that a client shows its value and says where it
  is set. A `PUT /auth/policy` that names it is refused with `bad_policy` and says so.

### The settings of the machines

The section `machine_settings` (`eh3d.machines.settings/1`) lists, for each plugin, every setting a machine of it may have: `key`, `type` (`number`, `integer`, `boolean`, `enum`,
`string`, `object`), `min` and `max` or `values`, `default` (`null`: not set, and what is not set is not checked or is taken from the profile of the model), `unit`, `secret`,
`stricter` (`lower`, `higher`, or the value of a switch that is stricter; `null` when neither is) and the `label` and `help` in the eight languages. Each plugin has its `title`.

The values of a machine are in the `settings` of `GET /api/v1/work/machines` (a secret one is masked). They are written with `PUT /api/v1/work/machines/{id}` by an administrator with
`machines:manage`, which takes the whole object. A client **shows** these settings and does not loosen a limit: today Studio and the phone apps list them read only. The server does
not itself refuse a looser value of a machine setting.

### The light view for the screens of the machines

The full contract needs an administrator with `admin:policy` and is some 250 KB, because of its texts in eight languages. A screen of a machine (the HMI of a node, which logs in
as the application `hmi` with the role of an operator) can read neither, so it keeps the copy of the contract and needs only the values. `GET /api/v1/settings/values` is for it:
read only, any login or token (viewer, operator or administrator; no scope), a few kilobytes and never more than 16 KiB, with no text, no secret and no path of the computer.

```json
{ "schema": "eh3d.settings.values/1", "server_version": "0.2.0", "contract_hash": "<sha-256>", "count": 89,
  "settings": { "session_hours": {"v": 12, "origin": "file", "editable": false},
                "password_min_len": {"v": 12, "origin": "override", "editable": true},
                "data_dir": {"hidden": true, "origin": "file", "editable": false} } }
```

* `v` is the value in force; `origin` is `override` when a change made through `PUT /api/v1/auth/policy` differs from `server.cfg`, and `file` otherwise (the built-in default
  included); `editable` says whether that route changes the key (only an administrator may). A key marked `secret` in the contract has `"v": "***"` and `"secret": true` and no
  `origin`, whatever its value; a key whose `format` is `path` has `"hidden": true` and no `v`. A long text or list is cut (`truncated: true`; the limits are in `read_light.limits`
  of the contract).
* `contract_hash` is the SHA-256 of `docs/settings-contract.json` with LF line ends (the full answer has it too). A client that keeps a copy of the contract compares it with the
  hash of its copy: the same hash, same keys and texts; another hash, the copy is out of date and the client says so (and an administrator reads the full contract).
* The answer has an `ETag` (the SHA-256 of its text in quotes) and `Cache-Control: private, no-cache`; `If-None-Match` with the tag, a list of tags or `*` is answered `304` with
  no body. A client asks every few seconds and reads the body only when the tag changed.
* `?keys=a,b` and `?group=id` narrow it; a key or group that the contract does not have, a query that does not decode and a query over 2048 bytes are `422 bad_request` and the detail
  names what was wrong. A parameter it does not know is ignored.
* A refusal (no login, a token that is not valid) is in the audit as `denied`, like every other route; a read that is allowed writes no line, like the other reads. The server has no
  limit of requests of its own for the reads; the limit of wrong passwords of the login is the only one, and it applies as it does everywhere.
* The view opens no write. The `PUT` of the same address is another operation, for an administrator with `admin:policy` only (below, `write.via = "api"`).

What a client regenerates: it copies the new `docs/settings-contract.json` (it has `read_light`; no key was changed or moved) and its parity guard passes as before. A client that has
no copy of the contract in its tree (the screens of the nodes keep the embedded one) may read `contract_hash` to know whether its copy is the one of the server. No new error code
was added (`bad_request` already exists), so `docs/error-codes.json` and the tables of texts do not change.

### How a client uses it

1. Copy `docs/settings-contract.json` of the server it is built for into its own tree (the same way it copies `docs/error-codes.json`).
2. Draw the settings page from it: the groups in order, then the settings of each group, with `label[lang]`, `help[lang]` and `warning[lang]`; a switch for a `boolean`, a number with
   `min`, `max` and `unit` for an `integer`, a text for a `string`, a list for a `list`. Show `warning` before a change whose `risk` is not `none` or whose `apply` is `restart`.
3. Read the values from `GET /api/v1/settings/contract` (`values`; an administrator) or, for any other role, from `GET /api/v1/settings/values`, and write with the `write` of each entry. Do not write a key the contract does not list, and do not hide one it
   does list.
4. Keep a **parity guard** like the one of the error codes: a test that fails when the copy of the contract differs from the file of the server (it compares the files, or runs
   `python tools/gen_settings_contract.py --check` of the server it is next to), and when a key the client shows is not in the contract or a key of the contract is not shown. A
   client may hide a key on purpose only by naming it in a list of exceptions with its reason.

### What the clients take from the nodes of the pick-and-place machines and from the authorization of a job

Six keys are new in the contract (`pnp_nodes_enabled`, `pnp_nodes_max`, `pnp_node_poll_s`, `pnp_node_silence_s`, `pnp_node_timeout_s` and `work_require_authorization`, all with
`write.via = "file"`, so a client shows them and says where they are set), and the group `pnp_nodes` is new. A client copies the new `docs/settings-contract.json` and
`docs/error-codes.json` (nine codes: `pnp_nodes_off`, `unknown_pnp_node`, `bad_pnp_node`, `pnp_node_exists`, `pnp_nodes_full`, `pnp_node_disabled`, `pnp_node_not_ready`,
`stale_authorization` and `authorization_required`), gives each its sentence in the eight languages, and regenerates its client of `docs/openapi.json`. Then:

* the screens of the machines and Studio read `GET /api/v1/pnp/nodes` (viewer, `machines:view`) and show each node with its `health` and `ready`; the fleet has `pnp_nodes` while the
  switch is on; the websocket sends `{"type":"pnp_node","id","health","ready"}` when a node changes (a client that listens asks the list again, it does not poll the nodes);
* registering a node, and changing its address, token or machine, needs `account_password` (and `code` with the second step on) in the body: Studio and the apps ask for the password in that form and send it only then; a program token cannot do either (`403 forbidden`);
* only an administrator registers, changes or removes a node, an operator can ask a node now (`POST /pnp/nodes/{id}/poll`), and the token is never in an answer (`********`);
* every job of the generic queue has `toolpath_sha256` and `authorization`; a client that starts a job of a laser, a pick-and-place machine or a CNC machine shows the hash, lets
  a person with `jobs:authorize` authorise it (`POST /work/jobs/{id}/authorize`) and may send the same hash with the start (`409 stale_authorization` when the job is not the one
  that was shown; `409 authorization_required` while `work_require_authorization` is on and there is none; `409 pnp_node_not_ready` when a node of the machine is not ready).

### What the clients take from the settings of one object of a laser job

`docs/settings-contract.json` has a section `objects` (`eh3d.objects.contract/1`) next to `settings`: the keys of one object (`power`, `speed`, `passes`, `mode`, `layer`), the two keys of
the whole set of overrides of a job (`on_excess`, `max_overrides`), each with its kind, range, default, `safety`, `write` (`mode`: `any` or `tighten_only`, and `stricter`: `lower`, `higher` or `reject`; `bound` names what a value is held to) and its label and help in the eight languages, the fifteen stable codes `PHOENIX-LASER-OBJ-*` (`codes`, with the sentence they come with in `codes_when`; a client keeps its own sentence of each code in each language) and the two routes (`routes`). The words, the keys and the codes are those of the contract of EH3D-PHOENIX-LASER. A client copies the new contract and `docs/error-codes.json` (one new code, `bad_objects`, which needs its sentence in the eight languages), regenerates its client of `docs/openapi.json` (two new routes of the machines of the plugin `laser`) and then:

* lists the objects of a job with `POST /work/machines/{id}/laser/objects` (`id`, `name`, `layer`, `strokes`, `length_mm`, the `layers` with the power and the speed an object of each is held to, the `limits` and the `digest` of the list) and keeps the overrides it makes together with that `digest`;
* shows what the rules would refuse before it sends (power above the layer or the machine, speed under the layer or over the machine, passes over the machine, a layer the job does not have, an unknown object), and sends the overrides to `POST /work/machines/{id}/laser/objects/check`, whose `422 bad_objects` has the code first in its detail and names the object;
* only hardens the limits: `max_overrides` is lowered, never raised past 1000, `on_excess` is `reject` unless `limits.on_excess` of the list says `clamp` too;
* sends the same `overrides` (with `on_excess`, `max_overrides` and `digest`) in the vector request of the job, which applies them when it is prepared and answers `view.objects` (`applied`, `skipped`, `notes`); the check route itself applies nothing (`applied: false`, `forwarded: false`). A job whose overrides break a rule, or whose `digest` is another, is refused with `422 bad_objects`.

### What the clients take from the program files of a phone for CNC and laser

Two switches are new in the contract, `phone_files_cnc_enabled` and `phone_files_laser_enabled` (security page, off by default), and three codes: `phone_file_off`, `phone_file_refused` and `phone_start_refused`. A client shows the switches with the others. A phone offers the file only for a machine whose entry in `GET /work/machines` says `phone_file: true`, sends it with `POST /work/machines/{id}/phone-file` and offers no way to authorize, start or resume a job that says `from_phone: true`; holding and cancelling stay.

### What the clients take from the machines that read a Bambu Lab printer

Three keys are new in the contract: `bambu_read_enabled` (a switch of the security page, `write.via = "policy"`, off by default, `risk: exposure`), `bambu_read_min_interval_s` (`write.via = "api"`, `mode: any`, 5 to 3600: an administrator sets it from a client, never under 5) and `bambu_read_max_message_kb` (`write.mode = tighten_only`, `stricter: lower`); they are in the group `printer_status`. A client copies the new `docs/settings-contract.json` and `docs/error-codes.json` (four new codes: `bambu_off`, `bambu_read_only`, `bambu_network_pending` and `bambu_source`, each with its sentence in the eight languages), regenerates its client of `docs/openapi.json` (one new route, `GET /work/machines/{id}/state`, and the plugin `bambu`) and then:

* shows the switch `bambu_read_enabled` with the other switches of the security page of Studio and of the clients, and the keys `bambu_read_min_interval_s` and `bambu_read_max_message_kb` with the settings of their group; a machine of the plugin `bambu` also has its own `enabled` (in its settings, off by default), so a screen offers it only while the switch of the server is on and says which of the two is off when the state answers `409 bambu_off`;
* reads the state with `GET /work/machines/{id}/state` (viewer, `machines:view`) and does not poll faster than `next_read_in_s` says: a reading before the interval is over answers `fresh: false` with the state it already had; the document `state` (`eh3d.bambu.state/1`) has `null` for what the printer did not say, which a screen shows as unknown and never as zero;
* shows `evidence` (`simulator` or `capture`: nothing has run against a real printer) and `health` (`ok`, `ended`, `no_report`, `source_error`) next to the state, and the `alerts` with their code and severity;
* offers no control for these machines: `capabilities.writes` is `none`, there is no job, and a job or an order sent to one is `405 bambu_read_only`; an operation that does not exist for them is `501 not_supported`;
* never asks for, shows or stores an address, a serial number or an access code of a printer: they are not settings of a machine and no answer has them (`detail.access.configured` says only whether the computer of the server has them);
* only hardens the limits: the size of a message can be lowered, never raised, and the interval of a machine can only be longer than the one of the server.

**The real link of a `bambu` machine reads now.** `capabilities.network` and `detail.network` are `read_only` (`off` in the detail while `bambu_lan_enabled` is off). With `source: network` the state route answers `409 bambu_lan_off` or `502 bambu_source` where it answered `501 bambu_network_pending`, its `evidence` is `network` and `read.source_error` may be `bambu-link-lost`, `bambu-link-untrusted` or `bambu-link-refused`. Orders to such a machine are still `501 bambu_network_pending`: a client keeps its order controls hidden unless `detail.open_groups` names the group.

### What the clients take from the files of a Bambu Lab printer

A new switch of the security page, `bambu_allow_files_read` (`write.via = "policy"`, off by default, `risk: exposure`), three settings (`bambu_files_max_mb`, `tighten_only`, `stricter: lower`; `bambu_files_port` and `bambu_files_timeout_s`, of the file `server.cfg` only), five new codes (`bambu_files_off`, `bambu_files_busy`, `bambu_files_failed`, `bambu_file_not_found`, `bambu_file_too_large`) and two new routes for an operator with `machines:view`. A client that wants the files:

* offers them only for a machine whose detail says `source: network`, and shows the sentence of the code when the answer is `409 bambu_files_off` or `409 bambu_lan_off`;
* lists with `GET /work/machines/{id}/bambu/files` (`files` with `name` and `bytes`, `skipped`, `max_bytes`) and downloads with `GET /work/machines/{id}/bambu/files/{name}`, the name percent-encoded, as bytes (`application/octet-stream`);
* treats a name as text of an unknown origin: it never uses it as a path on the computer of the person without cleaning it;
* offers no upload, delete, rename or print: the server has none.

### What the clients take from the one list of the printers

One new switch of the security page, `printers_machines_view` (off by default), and one new code, `printer_is_machine`. With the switch on, `GET /api/v1/printers` adds `origin` (`list` or `machine`) to every entry and `machine` to the ones of a machine. A client tells two printers apart by origin and id together (the same id may be in both), says which ones are machines and offers neither editing nor removing them. An entry without `origin` is one of the list.

### What the clients take from the remembered certificate of a Bambu printer

One new switch of the security page, `bambu_remember_certificate` (off by default), one new code, `bambu_certificate_changed` (`502`, answered by the state route of a machine whose printer shows another certificate than the remembered one), and one new route for an administrator, `POST /work/machines/{id}/bambu/forget-certificate` with `{"confirm": true}`. `detail.access.certificate_remembered` is there, and true, when the server has one to forget. A client shows the words of the code and, if it offers to forget it, only to an administrator and after asking.

### What the clients take from the versions of the nodes

Four keys are new in the contract, all with `write.via = "file"` in the group `machines` (a client shows them and says where they are set): the switch `node_versions_enabled` (off by default) and the texts `node_version_feeder`, `node_version_head` and `node_version_drill_head`. One error code is new, `node_versions_off` (501, needs its sentence in the eight languages), and one route, `GET /api/v1/nodes/versions` (viewer, `machines:view`). A client copies the new `docs/settings-contract.json` and `docs/error-codes.json`, regenerates its client of `docs/openapi.json` and shows, where it lists the nodes, `version`, `expected` and `state` of each one, with a notice while `notice` is true. `version` and `expected` may be `null` (unknown, never zero). A client offers **no** update of a node: `update` is `at_the_node`, so it only says that the node is updated at its own panel.

Studio has it. Pending to be synchronized: the Android app, the iOS app and the panels of the machines.

### What the clients take from the outputs of a head

One key is new in the contract, `pnp_head_outputs_enabled` (off by default, `write.via = "file"`, group `pnp_nodes`), and four error codes that need their sentence in the eight languages: `pnp_head_outputs_off` (501), `pnp_node_busy`, `pnp_node_refused` (both 409) and `pnp_node_unreachable` (502). The routes are under `/api/v1/pnp/nodes/{id}`: `GET outputs`, `POST actuator` (`{"actuator": 1..4, "percent": 0..100}`), `POST dispenser` (`{"action": "pulse" | "prime" | "stop"}`) and `POST selftest`; a node has `last_selftest` (`null` until a person orders a check). A client copies `docs/settings-contract.json`, `docs/error-codes.json` and `docs/openapi.json`. On a head node, Studio shows the actuators and the dispenser and offers the check; before switching anything on it asks for the confirmation of the person and, on `403 motion_locked`, for the password (`POST /api/v1/auth/motion-unlock`), as for a jog. Stopping and switching off need neither. A phone switches nothing on (`403 phone_start_refused`) unless `pnp_head_phone_outputs` is on (see below); otherwise it may offer only to stop and to switch off. No client sends an order on its own, and the check is never run without the person asking for it.

Studio has it. Pending to be synchronized: the Android app, the iOS app and the panels of the machines.

## The rule for the server

**A key, a switch or a route that is added to the server needs its entry in the contract in the same commit.**

* A new key of `server.cfg` (an arm of `parse` in `src/config.rs`): its default in `ServerConfig::default()`, its line in `server.cfg.example`, its entry in `SETTINGS` of
  `tools/settings_contract_texts.py` (group, risk, label and help in the eight languages), then `python tools/gen_settings_contract.py` and the new `docs/settings-contract.json`.
* A key that becomes a switch of the security page (`policy::KEYS`): the same, and the generator marks it `write.via = "policy"` by itself; name it in `docs/AUTH.md`.
* A new route: `tools/make_openapi.py` (and `docs/ROUTES.md`), as before; a new error code: `src/errors.rs`, `docs/API.md`, `docs/error-codes.json` and its eight texts where the clients keep them.
* The CI fails if it is forgotten: `python tools/gen_settings_contract.py --check` (a key of the code that is not in the contract, a key of the contract that the code does not
  have, a missing language, an example file or a default that disagrees, a file on disk that is not what the sources give), and the tests `src/settings.rs` and
  `tests/settings_contract.rs`, which read the source of `src/config.rs` and `src/policy.rs` and the contract itself.

A key that holds a secret is marked `"secret": true` (`SECRET_KEYS` in the same file): the server never gives its value back and the audit writes it as `***`. No key of `server.cfg`
holds a secret today; a password, a token or a key never goes into the file.

## Orders to Bambu printers

Seven keys are new in the contract: the switches `bambu_write_enabled`, `bambu_write_light_fan_enabled`, `bambu_write_temperature_enabled` and `bambu_write_print_enabled` (security page, off by default) and the ceilings `bambu_write_nozzle_max_c`, `bambu_write_bed_max_c` and `bambu_write_heat_max_s` (`write.mode = tighten_only`). The section `bambu_write` of the contract has the routes, their switches and the words of their error codes in the eight languages. A client:

* shows the switches with the other switches of the security page and the ceilings with the limits it may only lower;
* offers a control only for the groups in `detail.open_groups`, with the ranges of `detail.limits`, and asks the person before it sends `"confirm": true`;
* sends `POST /work/machines/{id}/bambu/light`, `fan`, `temperature` or `print` and shows the words of the code it gets back;
* offers no start, resume, move, extrusion, file or G-code control, because the server has none.

`capabilities.writes` of the plugin is now `limited` (with `writes_default: off`) and `read_only` is `false`; `writes` and `read_only` of a machine say what is open at that moment. This replaces what the section on the reading of Bambu printers says about controls.

## Idle printer heaters

Two keys are new in the contract, in the group `machines`: the switch `printer_idle_heat_off` (on by default) and `printer_idle_heat_off_min` (minutes, 30 by default, unit `minutes`). Both are changed with `PUT /auth/policy` and take effect at once; turning the first off or raising the second over 30 needs `confirm_weak`. A client shows them with the other switches of the security page and copies `docs/settings-contract.json` again.

When the server switches such heaters off it makes a notification of the kind `printer.heaters_off` for everybody, with `data` = `{"machine", "heaters", "minutes", "sent"}`; a client shows its own sentence in the eight languages (one for `sent` true, one for false). `PUT /work/machines/{id}/temperatures` with a `target_c` of 0 is accepted with `printer3d_lan_enabled` off and on a latched machine, so a client keeps the switching off at hand in both cases.

## Heaters and fans need a station

With `auth_start_needs_station` on, a login made at no registered station (every phone) gets `403 phone_start_refused` when it switches a heater or a fan on (`PUT /work/machines/{id}/temperatures`, the Bambu Lab `temperature` and `fan` orders with a number above 0) and when it authorizes, starts or resumes a job of a 3D printer. A job it prepares for a printer comes back with `held: true`. A client keeps offering the switching off (0), the cancel and the stops, and shows the words of the code for the rest. No code is new.

## The voice of the notices of a printer

Four keys are new in the contract (the switch `voice_engine`, `write.via = "policy"`, off by default and looser when on, and `voice_program`, `voice_args` and `voice_timeout_s`, `write.via = "file"`, all in the group `printer_status`: a client shows them and says where they are set) and two codes in `docs/error-codes.json` (`voice_off`, `voice_failed`; each needs its sentence in the eight languages). `GET /printers/{id}/access` carries `voice.offered`; a client that wants the server's voice asks `GET /printers/{id}/access/voice?lang=` only while it is true, plays the `audio/wav` it gets (`204` means nothing to say) and falls back on the sound and the text when it gets `409` or `502`. A client never turns the switch on without the confirmation of a looser value and never sets the program, its arguments or its time limit.

## Tabs, perforation and the adjustment of a laser job that runs

Four keys are new in the contract (`laser_vector_bridges`, `laser_live_adjust`, `laser_live_adjust_power_max_pct` and `laser_live_adjust_speed_min_pct`, all with `write.via = "file"`, in the group `machines`, so a client shows them and says where they are set) and two codes in `docs/error-codes.json`: `laser_adjust_off` (409) and `laser_adjust_limit` (422), which each client gives their sentence in the eight languages. A client copies the new `docs/settings-contract.json` and `docs/error-codes.json` (`tools/sync_settings_contract.py --write` and `tools/sync_api_examples.py` of the client) and regenerates its client of `docs/openapi.json`. Then:

* an operation with `mode: cut` may carry `tabs`, `tab_width_mm`, `perf_cut_mm` and `perf_gap_mm` only while `detail.vector_bridges` of the machine is true; the window of PHOENIX-LASER sends them from its layers and reads `view.bridges` (`paths`, `whole_paths`, `pieces`) of the job, and the note that the server ignores them goes only when `vector_bridges` is true;
* the screen of a running laser job offers the adjustment only when `detail.live_adjust.enabled` is true, draws its sliders inside `detail.live_adjust.bounds` (`power_pct` and `speed_pct`, each with `min` and `max`) and sends `POST /work/machines/{id}/laser/adjust` with whole percents; whatever a client lets a person type, the server decides (`422 laser_adjust_limit`) and the client shows the values the answer gives (`power_pct`, `speed_pct`, `was`, `bounds`);
* a client never sends a value above the bounds, and its own ceiling for raising a value can only be lower than the one of the server.

## Kerf, hatch, sub-layers and the records of PNP and LASER

One key is new in the contract (`laser_vector_shape`, `write.via = "file"`, in the group `machines`) and three codes in `docs/error-codes.json` (`bad_record` 422, `record_conflict` 409, `unknown_record` 404), each with its sentence in the eight languages of a client. New routes `GET|POST /api/v1/pnp/processes`, `GET|PUT|DELETE /api/v1/pnp/processes/{id}`, `GET|POST /api/v1/laser/material-tests` and `DELETE /api/v1/laser/material-tests/{id}` (`docs/API.md`). Then:

* an operation carries `kerf_mm`, `kerf_side` (mode `cut`), `hatch_spacing_mm`, `hatch_angle_deg`, `hatch_cross` and `overscan_mm` (mode `engrave`) only while `detail.vector_shape` of the machine is true; the client reads `view.shape` of the job and keeps its note that the server ignores them while it is false;
* a sub-layer is sent as one more operation on its layer, with any server;
* a client that changes a process sends the `revision` it read and, on `409 record_conflict`, reads it again and shows both, never writing over the other one by itself.

## Scheduled jobs

Two keys are new in the contract, in the group `machines`: the switch `job_schedule_enabled` (off by default, looser when on) and `job_schedule_grace_min` (minutes, 5 by default), both changed with `PUT /auth/policy`. New routes `GET|POST /api/v1/work/schedules` and `DELETE /api/v1/work/schedules/{id}`, new error codes `schedule_off`, `bad_schedule_time` and `unknown_schedule`, and new kinds of notification `schedule.queued`, `schedule.missed` and `schedule.failed` (`docs/API.md`). Studio has them; the phone applications do not yet, and no notice is sent to a phone.

## State on MQTT

Nine keys are new in the contract, in the group `network`: the switch `mqtt_publish_enabled` (off by default, looser when on, changed with `PUT /auth/policy`) and, only in `server.cfg`, `mqtt_host`, `mqtt_port`, `mqtt_tls`, `mqtt_tls_fingerprint`, `mqtt_user`, `mqtt_password_file`, `mqtt_topic_prefix` and `mqtt_interval_s`. No route and no error code is new. The topics are in `docs/MQTT.md`.

## Fabrication

One key is new in the contract, in the group `projects`: the switch `fabrication_enabled` (off by default, looser when on, changed with `PUT /auth/policy`). New routes under `/api/v1/apps/{app}/projects/{id}/fabrication` (`docs/FABRICATION.md`) and ten new error codes: `bad_fabrication_file`, `bad_fabrication_signature`, `fabrication_file_exists`, `fabrication_lot_conflict`, `fabrication_off`, `fabrication_other_project`, `fabrication_refused`, `production_by_import`, `unknown_fabrication_branch` and `unknown_fabrication_export`. Pending in the clients:

* **Studio** signs on the computer of the owner: the `to_sign` of `export/prepare` is signed there and only the signature and the public key are sent. It sends the key of the factory with the results and never sends `accept_unsigned`: results without a signature that verifies are not imported from Studio. It never offers to force a return of another project, sends `replace=true` only when the person ticks it, and shows `note_warning`.
* **Android and iOS** take the new codes into their copy of `error-codes.json`, their sentences and the lists of their error tests, and the new key into their copy of the settings contract.

## Account actions ask again: the clients have to follow

**Change of behaviour.** Until a client follows it, these actions fail with `403 account_password_required` (no new error code). Send `account_password` (the password of the login, typed again) and, when `GET /auth/totp` says the person has the second step on, `code`; keep neither, and remember that a code works once (two actions in a row need two codes). Two-step sign-in is not required.

* **Studio** (users, tokens, stations, security page): `POST /users`; `PUT /users/{name}` when it sets a password, enables a disabled user or raises a role (do not ask when it only lowers or disables); `POST /tokens`; `POST /tokens/{id}/rotate` (now takes a body); `DELETE /users/{name}/totp` (now takes a body); `POST /auth/stations` and `PUT /auth/stations/{id}` with `login_without_code: true`.
* **Every client that changes the own password** (Studio, Android, iOS, the panels): `PUT /account` also takes `code` for a person with the second step on (`403 account_code_required`).
* **Android and iOS**, if they manage users or tokens: the same bodies as Studio.
* **Programs with a token** can no longer make users or tokens, rotate a token, set a password, enable a user or raise a role (`403 forbidden`), unless an administrator switches `tokens_manage_accounts` on. Studio draws that switch from the contract of the settings, off by default, with its warning and the password asked again when it is turned on. Copy `docs/settings-contract.json` and regenerate the client of `docs/openapi.json`.

## Lowering a switch of security asks again: the clients have to follow

**Change of behaviour.** `PUT /api/v1/auth/policy` now answers `403 account_password_required` to every change that lowers the security, not only to switching the backup or `tokens_manage_accounts` on: the password policy, the lock after wrong attempts, `update_allow_unsigned`, `update_allow_upload`, `network_open`, `node_update_enabled`, `hand_motion_enabled` and every other key of the security page (`docs/AUTH.md`, "Asked again on the switches of security"). Hardening stays free.

* Send `{"key", "value", "confirm_weak", "account_password": <the password of the login, typed again>, "code": <only with the second step on>}`. Ask each time, keep neither; a code works once.
* A client may decide before sending (the direction of the list in `docs/AUTH.md`), or send without them, and on `403 account_password_required` (or `account_code_required`) ask the person and send the same change again. Keep the `confirm_weak` question first: without it the answer is still `409 weak_confirm_required`.
* A switch that was not changed goes back to the value in force. A login made with a token of a program gets `403 forbidden` when it lowers: say that a person has to do it.
* Studio (security page) and every phone or panel screen that changes a switch. `tokens_manage_accounts` stays off by default.

## Access rules: the clients have to follow them

These change what an existing client gets; until it follows them, the action fails with the code named here. Four new error codes need their sentence in the eight languages (`account_password_required`, `account_code_required`, `https_required_for_passwords`, `sources_admin_only`): copy `docs/error-codes.json` again (`tools/sync_api_examples.py`) and regenerate the client of `docs/openapi.json`; copy `docs/settings-contract.json` for the new words of `backup_enabled`.

* **Login at a station** (Studio, the panels, the machine programs, every client that sends `station_key`): a person with the second step on now gets `401 totp_required`; ask for the code and send the login again with `code`, unless the station has `login_without_code` (off by default). A panel that cannot ask for a code cannot sign such a person in until an administrator switches it on.
* **Station list** (Studio): `GET /auth/stations` answers `login_without_code`; offer the switch with `PUT /api/v1/auth/stations/{id}` `{"login_without_code": true|false}` (and in the registration), off by default, with a warning that the key of the station and a password then get in without the code. Say that switching it off closes its logins (`closed`).
* **Backup** (Studio and any client that switches it on, makes or restores one): send `account_password` and, for a person with the second step on (`GET /auth/totp`), `code` in `PUT /auth/policy` (`backup_enabled` to `true`), `POST /system/backup` and `POST /system/restore`. Ask for them each time and keep neither. A code works once.
* **Project store** (every client that reads files or exports a project): for a login that is not an administrator, an `.eh3d` with source code answers `403 sources_admin_only`, also to the person who wrote it. Show the words of the code; do not offer a retry. The same holds for reading the files of the branch `code` of the fabrication routes.
* **Factory package** (Studio): `encrypt` in `export/prepare` needs HTTPS or the computer of the server (`403 https_required_for_passwords`); over plain HTTP offer the package without encryption or tell the person to use the `https://` address.


## Withdrawn revisions of a project

* `GET /projects` and `GET /projects/:id` leave the withdrawn revisions out and add `withdrawn_count`; `?withdrawn=true` gives them with `withdrawn: {by, at}`. `head` is the last revision in force: a client that already sends `head` as `parent` needs no change.
* A client that lists revisions should offer withdraw and restore to the owner and the administrators, hidden by default.
* Two new codes need their sentence in the eight languages: `revision_withdrawn` (a new revision, task, machine job, slice or artifact made from a withdrawn file) and `unknown_revision`; copy `docs/error-codes.json` and regenerate the client of `docs/openapi.json`.

## Head check before a job, and head outputs from a phone

Two switches are new in the contract, group `pnp_nodes`, both `write.via = "policy"` and off by default: `pnp_head_check_required` and `pnp_head_phone_outputs`. One new error code needs its sentence in the eight languages: `pnp_head_check_missing` (409), answered by `POST /api/v1/work/jobs/{id}/start` on a `pnp` machine.

* A client that starts pick-and-place jobs shows the refusal and, on a head node, offers the check (`POST /api/v1/pnp/nodes/{id}/selftest`, after the confirmation of the person). It never runs it by itself.
* While `pnp_head_phone_outputs` is on, the phone applications may offer `POST /api/v1/pnp/nodes/{id}/actuator`, `/dispenser` and `/selftest`, asking for the confirmation of the person and, on `403 motion_locked`, for the password (`POST /api/v1/auth/motion-unlock`). `GET /api/v1/auth/motion-unlock` answers `required: false` for a phone: that is about moving by hand, not about these orders, so the client goes by the `403`. Switching off and stopping need neither. A program token never switches anything on. A phone cannot read the switch unless its login is an administrator: it goes by the answer (`403 phone_start_refused`).

## Parked nozzles of a head

A head node with motors starts with `status.parked` false (`GET /api/v1/pnp/nodes`): no nozzle moves until a person confirms that every nozzle is at the top and every rotation at zero. One new route, no new key in the settings contract and no new error code: copy `docs/openapi.json`.

* `POST /api/v1/pnp/nodes/{id}/parked` with `{"confirm": true}` answers `200` `{"ok": true, "parked": true, "evidence": "simulator", "simulator_only": true}`.
* Offer it on a head node while `status.parked` is exactly `false` (a status without the key is a firmware that does not ask). Ask the person to look at the head and confirm, each time; never send it by itself, at the start of a job or after a reconnection.
* On `403 motion_locked` ask for the password, send `POST /api/v1/auth/motion-unlock` `{"password"}` and send the confirmation again. It is asked of every application, a phone included, also one that never types it to jog. Keep no password.
* Show the words of the code on a refusal: `403 forbidden` (a token of a program, a viewer), `409 pnp_node_busy` (stop the job first), `409 pnp_node_refused` (the message ends with the word of the node: `safe_state` after a physical stop, `token_rejected`, `not_supported_by_its_firmware`), `502 pnp_node_unreachable`, `409 pnp_node_disabled`, `404 unknown_pnp_node`, `501 pnp_nodes_off`, `422 bad_request`.
* Phones offer it too (role `operator`, after the password): neither `pnp_head_phone_outputs` nor `auth_start_needs_station` applies to it. A server of before this change answers a phone `403 phone_start_refused`.
* `status.parked` follows at the next poll of the node (or `POST /api/v1/pnp/nodes/{id}/poll`).

Pending to be synchronized: the pick-and-place program. Studio and the Android app have the button; the iOS app has it in its source, not built yet.

## Acknowledging a head

A head node in its safe state (`status.safe`), after a physical stop included, stays there until a person acknowledges it. One new route, no new key in the settings contract and no new error code: copy `docs/openapi.json`.

* `POST /api/v1/pnp/nodes/{id}/ack` with `{"confirm": true}` (the safe state) or `{"confirm": true, "nozzle": n}` (the fault of a nozzle). Same person, password and refusals as the parked nozzles.
* `409 pnp_node_refused` ends with the word of the node: `stop_pressed`, `still_active` (try again after a few seconds).
* Offer it while `status.safe` is true or a nozzle shows a fault, after asking the person to look at the head. Never send it by itself.

Pending to be synchronized: Studio, the Android app, the iOS app, the pick-and-place program.

## A real machine is no longer told as a simulator

The `detail` of a machine of a plugin has a new key, `simulated`, and `simulator_only` now has the same value: `false` while the machine has a link to a real one. `evidence` stays `simulator` (how proven the program is). A client shows the notice "simulated" by `simulated` (or `simulator_only` with an older server), and `evidence` only as a note. No new route, setting or error code.

Pending to be synchronized: Studio, the Android app, the iOS app, the screens of the machines.

## A restart that waits for a person, and keep-out boxes

One new route, three new error codes (`bad_keepout`, `no_restart_waiting`, `restart_changed`, each needs its sentence in the eight languages) and two new fields of a Bungard machine: copy `docs/openapi.json`, `docs/error-codes.json` and `docs/settings-contract.json`.

* While `GET /api/v1/updates` has `restart` (not `null`), Studio and the phone apps show a warning with a button: the new version is installed but the server was not restarted, because it could not be told whether a job runs (`why`: `damaged` or `old`; with `mark_jobs` and `mark_age_s`, what the last word was and how long ago). Before the button does anything they show what is discarded: each job of `discards.jobs` (machine, name, state); with `discards.jobs_known` false, that any job may be running; with `discards.logins_end`, that everybody logs in again; and that a 3D printer goes on with its print. They ask the person to look at the machines.
* The confirmation sends `POST /api/v1/updates/restart` `{"id": restart.id, "jobs": [the ids shown], "confirm": true}`, only with the login of a person who is an administrator. On `409 restart_changed` read the view again and show it again; never repeat the confirmation by itself. Then follow the update as usual (`state`, `log`): a job the server can tell again keeps the restart from being done.
* The machine pages show and edit `keepouts` (one line `name x0 y0 z0 x1 y1 z1` for each box, mm of the machine) and `keepout_margin_mm`, and answer `422 bad_keepout`.
* A G-code job that is not resumed because of a box is `failed` and its `message` begins with `the job is not resumed` and names the box: show it as it comes.
* A program that sends G-code jobs and has keep-out boxes of its own sends them in the request (`keepouts`, `keepout_margin_mm`). The server adds them to the ones of the machine and answers `422 bad_keepout` to one that does not read. The boxes of the machine stay an administrator's to set; the request cannot take one away.

Pending to be synchronized: Studio, the Android app, the iOS app, and the programs that send G-code jobs.

## The moves of a G-code program against the keep-out boxes

Two new error codes, `keepout_crossed` and `keepout_unchecked` (both `422`, each needs its sentence in the eight languages), and a new help text of the machine setting `keepouts`: copy `docs/openapi.json`, `docs/error-codes.json` and `docs/settings-contract.json`.

* `preview`, `POST /machines/{id}/jobs`, `resume-from` and `POST /jobs/{id}/start` may answer them when boxes are set: say the sentence of the code and show `detail`, which names the box and the line. The job stays as it was.
* On a GRBL machine the moves are judged once the controller is open: a job that is not taken is `failed` and its `message` begins with `the job is not started` or `the job is not resumed`: show it as it comes.

Pending to be synchronized: Studio, the Android app, the iOS app, and the programs that send G-code jobs.

## A machine saved over the version that was read, and the fingerprint of a node

* `PUT /api/v1/machines/{id}` needs `If-Match` with the `ETag` that `GET /api/v1/machines/{id}` answers (unless the switch `machine_require_if_match` is off; on by default, on the security page): `428 precondition_required` without it, `412 precondition_failed` when the machine changed since it was read. On `412` read the machine again, show what changed and let the person decide; do not send it again by itself.
* `409 node_certificate_unconfirmed` and `409 node_certificate_changed` carry the fingerprint the node shows in `certificate_shown`: take it from there, not from the words of `detail`.
* `422 course_unknown`: a real machine with no configuration file takes no drilling or routing job. Say that its machine file has to be added.
* A job of a queue that starts by itself may become `held` after another job of the machine did not get to its end; its `message` says why: show it.

Pending to be synchronized: Studio (the `If-Match` of the machine page and the copy of the settings contract). The phone applications do not save machines.

## A laser whose head is not where its job was analysed

One new error code, `laser_position_changed` (409), answered by `POST /api/v1/work/jobs/{id}/start` on a laser whose jobs go to its controller; a job that fails for it later has a `message` beginning with `laser_position_changed:`. The server has already taken the position of the controller: a client shows the words of the code, never repeats the start and offers to prepare the job again. Copy `docs/error-codes.json` and regenerate the client of `docs/openapi.json`. The sentence in the eight languages:

| Language | Sentence |
|---|---|
| `en` | The laser head is not where it was when the job was analysed. Nothing was sent; prepare the job again. |
| `es` | El cabezal del láser no está donde estaba al analizar el trabajo. No se ha enviado nada; vuelve a preparar el trabajo. |
| `de` | Der Laserkopf ist nicht dort, wo er bei der Analyse des Auftrags war. Es wurde nichts gesendet; bereiten Sie den Auftrag erneut vor. |
| `fr` | La tête laser n'est pas là où elle était lors de l'analyse de la tâche. Rien n'a été envoyé ; préparez à nouveau la tâche. |
| `it` | La testa laser non è dove si trovava quando il lavoro è stato analizzato. Non è stato inviato nulla; prepara di nuovo il lavoro. |
| `pt` | A cabeça do laser não está onde estava quando o trabalho foi analisado. Nada foi enviado; prepare o trabalho novamente. |
| `ja` | レーザーヘッドがジョブを解析したときの位置にありません。何も送信していません。ジョブをもう一度準備してください。 |
| `zh` | 激光头不在分析作业时的位置。没有发送任何内容；请重新准备作业。 |
