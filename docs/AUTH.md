# The single login

The fourth of the four common services (`docs/SERVICES.md`): one place where every application of EH3D logs in, with the role the person has and the application the login is for. The routes are under `/api/v1/auth`; the contract is the `auth` tag of `docs/openapi.yaml`. The code is `src/auth.rs` (the rules) and `src/api_auth.rs` (the routes).

**Nothing of the first version changes.** `POST /login`, `POST /logout`, `GET /session`, the users, the tokens of programs and their scopes work as they did. A login made with `POST /login` is the same kind of login with no application; a token from either login is a token for every route.

## The applications

A login says which application it is for. The server knows these by name; `auth_extra_apps` in `server.cfg` adds more and `auth_known_apps_only = false` accepts any well-formed name (lower case letters, digits and hyphens, up to 32):

| App | What it is |
|---|---|
| `bungard-gui` | the program of the drilling and routing machine |
| `studio` | EH3D-STUDIO, the web and desktop control center |
| `android`, `ios`, `watch` | the mobile apps and the watch |
| `hmi` | the panel next to the machine |
| `pcb`, `cam`, `laser`, `pnp`, `cad`, `tool-manager` | the design and production tools |
| `phoenix-cnc`, `phoenix-pnp`, `phoenix-pcb`, `phoenix-laser`, `phoenix-cad`, `phoenix-3dp` | the PHOENIX programs, each by its own name |
| `drillpro`, `routepro`, `isocam`, `vision-studio`, `stencilcam`, `autolevel`, `cam-debugger` | the programs of the Bungard drilling and routing machine and the CAM and vision tools |
| `cli` | scripts and the command line |

`GET /auth/apps` lists the ones the server accepts. The application is also the folder of the projects in the store (`docs/PROJECT_STORE.md`) and the default `app` of the jobs a login prepares (`docs/MACHINE_PLUGINS.md`). A name the server does not accept is refused with `422 bad_app`.

## Logging in

`POST /auth/login` with `{"name", "password", "app", "station_key"?}` gives `{"token", "name", "role", "app", "station", "session_id", "expires_s"}` (`station` says whether the login was made at a registered station, see "Stations" below). The token is the bearer token of every request. The role is the one of the person (`viewer`, `operator`, `admin`); what each may do is in `docs/API.md`. A login lasts `session_hours`; it survives a restart of the server only with `persist_sessions`.

**The claims.** `GET /auth/session` says who the token is: `{"name", "role", "is_token", "app", "session_id", "created", "last_seen", "expires", "token_id", "template", "scopes"}`. For a person `app` and `session_id` are those of the login; a token of a program (`POST /tokens`) has no login, so they are null and its `scopes` are the ones it was given. An application reads its role from here and shows only what the role allows; the server enforces it anyway.

**Renewing.** `POST /auth/refresh` (a person) makes the login last again as long as a login does, with the same token, but never past `auth_refresh_max_hours` from the moment it was made (168 by default); after that the person logs in again. It answers `{"expires_s"}`, the seconds left. A login that expired answers `404 unknown_session`.

**Remember me in a cookie (`auth_remember_cookie`, off by default).** Studio keeps the token of a "remember me" sign-in in `localStorage`, where a script of the page could read it. With this switch on in `server.cfg` (it needs a restart; it is not on the security page and no client can write it), a sign-in that sends the headers `X-EH3D-Remember: 1` and `X-EH3D-Client: studio` also gets `Set-Cookie: eh3d_session=<token>; HttpOnly; SameSite=Strict; Path=/api/; Max-Age=<expires_s>` (with `; Secure` when `tls_cert_file` is set), and the answer says `"cookie": true`. Studio then keeps no token at all in the page: after a reload it signs in again with the cookie alone. A request is judged by the cookie only when it has no `Authorization` header, it sends `X-EH3D-Client` (a page of another site cannot add that header without the server's leave) and its `Origin`, if it has one, is the host of the request; a wrong or missing condition is a plain `401 unauthorized`, and a bad `Authorization` is never rescued by the cookie. The token in `Authorization` stays valid for the phones, the panels, the PHOENIX programs and anything that has no browser. `POST /auth/refresh` through the cookie sets it again for the time that is left, and `POST /auth/logout`, `/auth/logout-all` and `POST /logout` take it away (`Max-Age=0`). The cookie is as long-lived as the login, no longer. The server serves Studio from its own address, so the cookie is the same-origin kind; behind a proxy that rewrites `Host` the origin check refuses it and Studio falls back to the page storage.

**Ending.** `POST /auth/logout` ends the login that asks; `POST /auth/logout-all` ends every login of the person. Changing the role or the password of a user, disabling or deleting them also ends their logins (as it did).

**Stations.** The `app` a client writes in its login is only what it says it is. What a login may set going on a machine is decided by the server: an administrator registers each station (the Studio of a workshop, the panel of a machine, a program on a bench) with `POST /auth/stations` `{"name", "app", "login_without_code"?}`, which answers the station's key once (`eh3dst_...`; the server keeps only its SHA-256), lists them with `GET /auth/stations` removes one with `DELETE /auth/stations/{id}` (its logins end at once) and changes its `login_without_code` with `PUT /auth/stations/{id}` (see "Two-step sign-in" below). A client that logs in with `"station_key"` gets the `app` of its station, whatever it wrote, and `"station": true`; a wrong or removed key is refused as a wrong password. With `auth_start_needs_station` on (the default; Studio, the panels and the machine programs send the key of their station, `server_station_key`; off, the security page names it in `attention`) only a login made at a station, or a token of a program that names the scope of the action, starts, confirms, resumes or authorizes a job of a machine that moves (CNC, laser, Bungard) or moves it by hand, and only they switch a heater or a fan of a printer on or start and resume a job of a 3D printer; any other login is treated as a phone, which may still switch them off. With the switch off the `app` written in the login is believed, as in the earlier versions: only for clients that do not send the key of their station yet. Every login may still stop a machine.

**Tokens of programs.** With `auth_start_needs_station` on, a token of a program (`POST /tokens`) starts or authorizes a job of a machine that moves only if it was given the scope by name (`jobs:start`, `jobs:authorize`); the scopes of its template are not enough. The same holds for the routes that move, fire or heat a machine with no job (jog, test fire, laser adjust, temperatures, the light, fan and temperature orders of a Bambu Lab printer): they need `jobs:start` by name, and so does starting a job of a 3D printer; switching a heater or a fan off does not. Stopping needs no scope. A token made without `days` lasts `token_default_days` (90 by default).

## The password before moving a machine by hand

A jog and a test fire exist at all only while the switch `hand_motion_enabled` is on. It is **off by default**: an administrator who is a person switches it on (the security page, `PUT /auth/policy` with `confirm_weak`, or `server.cfg`); off, they are refused to everybody with `409 hand_motion_off`, a hold is neither given nor kept alive, and `GET /auth/motion-unlock` answers `enabled: false`. A token of a program can switch it off, not on.

A phone asks for its own unlock before it moves a machine; a browser has none. So a login of Studio (its `app` is `studio`, or the login named `studio` at a station) types its password again before it takes a hold-to-run, jogs or test-fires: `POST /api/v1/auth/motion-unlock` `{"password": "..."}` (operator, `jobs:start`, a person). The unlock ends after `motion_unlock_s` seconds without use (300 by default, 30 to 1800, `server.cfg`); each hold, beat, jog or test fire starts the time again, asking `GET /api/v1/auth/motion-unlock` does not. `DELETE` locks at once and lets the holds of the login go. A wrong password answers `403 wrong_password`, never ends the login, and counts like a wrong password of a login. The unlock is not kept over a restart of the server. Without it the answer is `403 motion_locked`. Logins of the phones, of the panels and of the programs are not asked, and stopping is never asked.

## Updating the firmware of the nodes

`fabrication_enabled` (off by default, takes effect at once) opens the fabrication routes (`docs/FABRICATION.md`); turning it on needs the confirmation of a looser value.

`node_update_enabled` (off by default, takes effect at once) lets an administrator send a drilling node a signed firmware image from the server (`docs/NODE_UPDATE.md`). Turning it on needs a person who is an administrator and the confirmation of a looser value; a token of a program can switch it off, not on, and neither registers a node nor updates one.

## Who a user is

Each user has, besides the name, an identifier (`uid` in `users.json`) that is given once and never again. What a person makes (projects and their revisions, shares, artifacts, uploads, tasks, jobs of the queue, locks and notifications) is filed under it, and the API shows the name. Deleting a user and making another with the same name gives a different person: nothing is inherited, and what the deleted one made is left to the administrators.

**Users from before the identifiers.** Their identifier is their name, which is what their things were already filed under, so nothing has to be moved or rewritten and they keep everything; `users.json` gets the field the next time it is saved. A user deleted before this and not made again leaves things that no new user gets. If a server is taken back to a version from before the identifiers and users are changed there, that version writes `users.json` without them: the users made in the meantime should then be checked, because they come back identified by their name.

What a token with scopes, and a token that expires, may do with users, tokens and keys is in `docs/API.md`: users are made, passwords set, users enabled and roles raised only from a login of a person or with a token that does not expire.

## The open logins

`GET /auth/sessions` lists the open logins of the caller, the newest first: `{"id", "name", "role", "app", "created", "last_seen", "expires", "ip", "current"}`. The `id` is not the token and cannot be used as one; `current` marks the login that asks; `ip` is the address of the connection (never a header a client can write). An administrator lists everybody's with `?all=true`. `DELETE /auth/sessions/{id}` closes one: a person closes their own (the phone that was lost), an administrator closes anybody's; the token of that login stops working at once. Another person's id answers `404 unknown_session`, the same as an id that never existed. `auth_max_sessions` limits how many logins a person has open at once (20 by default, 0 for no limit): the oldest is closed when a new one comes.

## Passwords and lockout

| Setting | Default | What it does |
|---|---|---|
| `password_min_len` | 8 | the shortest password (8 to 128; the longest is always 128) |
| `password_classes` | 1 | how many of lower case, upper case, digits and anything else a password needs (1 to 4) |
| `password_deny_name` | true | a password may not contain the name of the person (names of four characters or more), in any letter case |
| `auth_max_failures` | 5 | wrong passwords in a row that block a name |
| `auth_lockout_s` | 30 | the first block, in seconds; it doubles while the wrong passwords go on (up to 64 times) |
| `login_ip_limit` | 10 | wrong passwords in a row, with any names, that block an address |
| `login_ip_trusted` | empty | up to 16 addresses of the socket that the limit above never blocks (a proxy of this computer, a station); a setting of the file only, and the limit of each user name still holds for them |

The policy holds wherever a password is set: the first administrator, `POST /users`, `PUT /users/{name}` and `PUT /account`. A refused password answers `422 weak_password`. A blocked name or address answers `429 throttled` even to the right password; the time that the hash of a name that does not exist takes is the same as that of one that does, so the answer does not tell which names exist. A wrong old password in `PUT /account` counts like a wrong password of a login, so an open session cannot be used to guess it.

## Two-step sign-in

Off until a person turns it on for their own account, in Studio. It asks, besides the password, for the 6 digits of an authenticator app (TOTP, RFC 6238: SHA-1, 6 digits, 30 seconds, one step of clock difference either way; the clock of the server has to be right).

| Request | What it does |
|---|---|
| `GET /auth/totp` | `{"enabled", "recovery_left"}` of the person who asks |
| `POST /auth/totp/setup` | `{"password"}`: makes a secret and answers it once, with the `otpauth://` address a QR code carries; it waits 10 minutes for its first code and is kept in memory only |
| `POST /auth/totp/enable` | `{"code"}`: the first code of the app turns it on, closes the other logins of the person and answers 10 recovery codes, shown this once |
| `POST /auth/totp/disable` | `{"password", "code"}` |
| `POST /auth/totp/recovery-codes` | `{"password", "code"}`: new recovery codes; the earlier ones stop working |
| `DELETE /users/{name}/totp` | an administrator takes it off another person who lost their phone, and closes their logins. Only a person, never a token, and not their own |

**Signing in.** `POST /login` and `POST /auth/login` take `code`. Without it a person with the second step on is answered `401 totp_required` after the right password, and only then: a wrong password is `bad_credentials` as ever. A code is the 6 digits of the app or one recovery code (each works once). A code, or a step of time, that was used is refused (`401 totp_used`), so a code that was seen cannot be played again. Wrong codes are counted apart from wrong passwords, with the same `auth_max_failures`, `auth_lockout_s` and `login_ip_limit`, and a right password does not clear them (`429 throttled`).

**At a station.** A login made with the key of a station asks for the code like any other (`401 totp_required`, and the client sends `code`), unless that station has `login_without_code`. It is off for every station, new or already registered. An administrator switches it on per station, `PUT /auth/stations/{id}` `{"login_without_code": true}` (or at its registration): only a person, never a token of a program. Switching it off closes the logins made at that station (`closed` in the answer). With it on, whoever reads the key of the station and knows a password gets in without the code, the one of an administrator included: switch it on only for a station that cannot ask for a code, and give it an account of its own with no more than the `operator` role.

**Asked again.** Switching `backup_enabled` on, making a backup and restoring one ask for the password of the login again in `account_password` and, when the person has the second step on, for a code (or a recovery code) in `code`: `403 account_password_required`, `account_code_required`, `wrong_password`, `totp_invalid`, `totp_used` or `429 throttled`, and the login stays. A code works once, so switching the backup on and downloading it need two different codes. Wrong ones count like the wrong ones of a login.

**Asked again on the accounts.** Whoever makes a way into an account, or widens one, types the password of their login again in `account_password` and, with the second step on, a code in `code`, with the same answers as above:

| Request | When |
|---|---|
| `POST /users` | always |
| `PUT /users/{name}` | when it sets a password, enables a disabled user or raises a role (lowering a role or disabling asks nothing) |
| `PUT /account` | the old password is already asked (`old`); a person with the second step on sends `code` too |
| `POST /tokens`, `POST /tokens/{id}/rotate` | always (rotate takes `{"account_password", "code"?}`) |
| `DELETE /users/{name}/totp` | always (it takes the same body) |
| `POST /auth/stations`, `PUT /auth/stations/{id}` | with `login_without_code: true` |
| `PUT /auth/policy` | switching `tokens_manage_accounts` on |

Nobody needs to have the second step on for this: without it the password is enough. Deleting a user or a token, closing logins and every change that only takes away ask nothing. A token of a program has no password to type: it is refused (`403 forbidden`) on all of these unless an administrator switches `tokens_manage_accounts` on (off by default), and then only for users and tokens, within the limits of `docs/API.md`; the second step and the stations stay for a person.

**What is not asked.** A token of a program has no code. The unlock to move a machine by hand keeps asking for the password only.

**On the disk.** `totp.json` of the data folder holds, for each person, the secret sealed with XChaCha20-Poly1305 under the key `totp.key` of the same folder, the SHA-256 of each recovery code and the last step used; both files go in the encrypted backup. No secret or code is written in a log, the audit or the support bundle. Sealing does not protect against somebody who has the whole data folder, since the key is in it: keep the folder private. Restoring an older backup brings back what had been used since it was made. A server taken back to a version from before this ignores the second step.

**Lost phone, no recovery codes and no other administrator:** stop the server, remove the entry of the person from `totp.json` and start it again.

The audit writes `totp_setup`, `totp_enabled`, `totp_disabled`, `totp_recovery_renewed`, `totp_reset`, `totp_refused`, `totp_recovery_used`, `login_code_needed`, `identity_refused` and `station_change`.

## The switches of security

`GET /auth/policy` (administrator) is what the security page of Studio shows: every switch of security of `server.cfg` with its value and whether it is as strict as recommended (`safe`), and in `attention` the keys that deserve a look. No secret is ever in it: no token, no hash, no key. The switches are `url_token`, `trust_forwarded_for`, `local_until_setup`, `persist_sessions`, `exit_on_panic`, `login_ip_limit`, `session_hours`, `token_default_days`, `auth_known_apps_only`, `auth_max_sessions`, `auth_max_failures`, `auth_lockout_s`, `auth_refresh_max_hours`, `password_min_len`, `password_classes`, `password_deny_name`, `audit_file`, `audit_denials`, `auth_start_needs_station`, `plain_http_private_only`, `studio_csp`, `project_require_if_match` and `project_shared`. Each has a conservative default; the ones that stay as they were in the first version so that nothing breaks (`auth_start_needs_station = false`, `password_classes = 1`) are the ones `attention` names on a new install. `design_run` is one more switch of the page: whether the server may run the design program (`docs/DESIGN_RUN.md`). `network_open` is another: the server listens on this computer only (`listen = 127.0.0.1:18200`) and the switch, off by default, opens it to the network (the same port on every address of the computer) without writing the file; it is kept at once and read when the server starts, which the list says in `restart_required`, and an address written in `listen` on purpose is never narrowed. `update_allow_unsigned` is the last one: the helper of the updates installs only releases signed by one of the allowed signers of the machine, and with this switch on it may also install one that has no signature when its hash is right (a signature that is published must verify in any case); the server writes the switch in the request it leaves for the helper. `update_keep_logins` is one more: the update of the server restarts it and the logins are kept in memory (unless `persist_sessions` is on), so the update would log everybody out and the pages could not follow it to the end; with the switch on, an update (or an undoing) of the server writes the SHA-256 of each login (never the token) to `sessions-update.json` of the data folder, rewritten while the logins change, and the server that starts takes them up only if it starts within `update_keep_logins_s` seconds (300 by default, 30 to 900) of the request; the file is used once and removed in every case. `persist_sessions` keeps its own, wider meaning. `mdns_announce` and `compat_api` are two more, both off by default and both taking effect at once: the first makes the server announce itself on the local network as `_eh3d._tcp` (`docs/DEPLOY.md`, "Finding the server on the network"), the second lets the routes of Moonraker and OctoPrint at the root of the address answer for the 3D printers that have a key for them (`docs/MACHINE_PLUGINS.md`, "Compatibility routes"). The list also has `editable`, the keys that can change while the server runs; the others are changed in the file and the server is started again.

`voice_engine` (off by default, a switch of the page that takes effect at once) lets the server read aloud the urgent notice of a printer: `GET /api/v1/printers/{id}/access/voice` runs the program named by `voice_program` of `server.cfg` (a full path, never looked up in the search path; the key cannot be changed through the API), with the arguments of `voice_args` and no shell, an empty environment and the time limit `voice_timeout_s`, gives it the `speak` text the server itself wrote and answers with the WAV the program writes. Turning it on needs the confirmation of a looser value. See `docs/DEPLOY.md`.

`bambu_remember_certificate` (off by default) lets the real link of a `bambu` machine with no pinned certificate remember the one the printer shows the first time and require it from then on (docs/MACHINE_PLUGINS.md).

`compat_write`, `slice_enabled` and `bambu_lan_enabled` are three more switches of the page, all off by default and as strict as recommended while off, and all take effect at once. `compat_write` lets the routes of Moonraker and OctoPrint at the root of the address WRITE (pause, resume and cancel a print, start one that waits, upload a file to the queue of a 3D printer): it matters only while `compat_api` is on, only a key made with `write: true` may use them, and an uploaded file waits in the queue for a person to start it (`docs/MACHINE_PLUGINS.md`). `slice_enabled` lets the server slice a mesh into G-code inside the limits of a printer profile (`POST /api/v1/slice`); the keys `slice_phoenix_bin`, `slice_timeout_s`, `slice_max_mb`, `slice_max_layers` and `slice_max_gcode_mb` of `server.cfg` bound it and are read when the server starts; the same switch lets `POST /api/v1/slice` give the program as a binary G-code file and `POST /api/v1/slice/bgcode` read one. `bambu_lan_enabled` lets the server reach a real Bambu Lab printer over the LAN (MQTT over TLS, an experiment): with it off only the simulated printer is served and a machine with the address of a real printer answers `409 bambu_lan_off`; with it on, the connection is made only when the fingerprint of the certificate of the printer is pinned in the settings of the machine, and `bambu_lan_port` and `bambu_lan_timeout_s` of `server.cfg` (read when the server starts) give the port of the broker and the time a connection and each answer may take.

`printers_machines_view` is a switch of the page, off by default: with it on, `GET /api/v1/printers` also shows the machines of the plugin `bambu`, read only and without address, serial number, access code or fingerprint.

`bambu_read_enabled` is one more switch of the page, off by default and as strict as recommended while off: it lets the machines of the plugin `bambu` read the state of a Bambu Lab printer (`GET /api/v1/work/machines/{id}/state`) and nothing else, because those machines never write to a printer. With it off the route answers `409 bambu_off`, and each machine also has its own `enabled` setting, off by default; `bambu_read_min_interval_s` (the least seconds between two readings) and `bambu_read_max_message_kb` (the largest message that is read) of `server.cfg` bound the reading, a machine can only make them stricter, and a client can only lower the second (`docs/MACHINE_PLUGINS.md`).

Four more switches open the few orders a machine of the plugin `bambu` may send, all off by default and as strict as recommended while off, with effect at once: `bambu_write_enabled` (the general one), `bambu_write_light_fan_enabled`, `bambu_write_temperature_enabled` and `bambu_write_print_enabled`. An order needs the general switch, the switch of its group, the settings `enabled` and `write` of the machine and `"confirm": true` in the request (operator; `jobs:start`, or `jobs:cancel` to hold or stop a print). The ceilings `bambu_write_nozzle_max_c`, `bambu_write_bed_max_c` and `bambu_write_heat_max_s` of `server.cfg` can only be lowered by a client (`docs/MACHINE_PLUGINS.md`).

`persist_sessions` keeps the logins across a restart of the server: with it on, the server writes to `sessions.json` of the data folder only the SHA-256 of each token with the user, the role, the application and the expiry (never the token, and the file is private to its account and written whole or not at all), and takes up at start the ones that have not expired and whose user still counts; a closed login or a deleted user is not written again, and a file that does not read means that everybody signs in again. It is off by default, takes effect at once (turning it on writes the logins that are open, turning it off removes the file) and is a switch of the security page of Studio.

`phone_files_cnc_enabled` and `phone_files_laser_enabled` let a phone send a program file to a CNC or a laser machine, held (`docs/MACHINE_PLUGINS.md`); both off by default, with effect at once.

`printer_idle_heat_off` (on by default) and `printer_idle_heat_off_min` (30 minutes, 1 to 1440) switch off the heaters of a 3D printer of the plugin `printer3d` that is left hot with no job (`docs/MACHINE_PLUGINS.md`); both take effect at once, and turning the first off or raising the second over 30 needs the confirmation of a looser value.

`PUT /auth/policy` (administrator) changes one switch while the server runs: `{"key": "password_min_len", "value": 12}`. The keys that can change are `url_token`, `audit_denials`, `design_run`, `network_open`, `update_allow_unsigned`, `update_allow_upload`, `app_update_offer`, `voice_engine`, `update_keep_logins`, `mdns_announce`, `compat_api`, `compat_write`, `slice_enabled`, `bambu_lan_enabled`, `bambu_read_enabled`, `printers_machines_view`, `bambu_write_enabled`, `bambu_write_light_fan_enabled`, `bambu_write_temperature_enabled`, `bambu_write_print_enabled`, `phone_files_cnc_enabled`, `phone_files_laser_enabled`, `push_enabled`, `mqtt_publish_enabled`, `persist_sessions`, `login_ip_limit`, `auth_max_failures`, `auth_lockout_s`, `auth_refresh_max_hours`, `password_min_len`, `password_classes`, `password_deny_name`, `backup_enabled`, `printer_idle_heat_off`, `printer_idle_heat_off_min`, `job_schedule_enabled`, `job_schedule_grace_min`, `fabrication_enabled` and `tokens_manage_accounts`, with the ranges `server.cfg` has; the new values are used by the next request (`network_open` is read when the server starts). A key that is not one of them, or a value that does not fit, is `422 bad_policy`. A value looser than recommended (`safe: false` in the answer) changes nothing and answers `409 weak_confirm_required` unless the body also says `"confirm_weak": true`; a stricter value needs no confirmation. The answer is the new policy. A change is written to the audit (`policy_change`: who, the key, the old and the new value) and kept in `policy.json` of the data folder, where it wins over `server.cfg` for that key the next time the server starts; `server.cfg` itself is never rewritten.

`node_update_enabled` (off by default, takes effect at once) opens the update of the firmware of the drilling nodes from the server.

`tokens_manage_accounts` (off by default, takes effect at once) lets a token of a program with the administrator's scopes make users and tokens, rotate tokens, set passwords, enable users and raise roles (see "Two-step sign-in", "Asked again on the accounts"). Only a person switches it on, with the confirmation of a looser value and the password of the login again.

`hand_motion_enabled` (off by default, takes effect at once) opens the jog of a CNC machine and the test fire of a laser; turning it on needs the confirmation of a looser value.

`mqtt_publish_enabled` (off by default) publishes the state on your MQTT broker (`docs/MQTT.md`); the server only publishes and takes no order from it. Turning it on needs the confirmation of a looser value.

`job_schedule_enabled` (off by default) lets a job be scheduled for a time of day and `job_schedule_grace_min` (5 minutes, 1 to 60) is how late one may still be queued (`docs/API.md`): at its time a job is only put in the queue, held, and nothing is started. Turning the first on or raising the second over 5 needs the confirmation of a looser value.

`backup_enabled` (off by default, takes effect at once) lets a person who is an administrator make and restore encrypted backups of the data folder (`docs/API.md`); only a person may change it (a token of a program is `403 forbidden`), and turning it on needs the confirmation of a looser value and the password of the login again (`account_password`, with `code` when the person has the second step on).

`PUT /settings/values` (administrator, scope `admin:policy`) writes in `server.cfg` the few settings that cannot loosen any protection (`keep_jobs`, `keep_tasks`, `work_keep`, `notifications_keep`, `events_ping_s`, `printer_poll_s` and `tasks_enabled`): the list is of what is allowed, a test fails when a setting of the server is not classified, and `settings_write = false` in the file turns the route off. Nothing of this page, of logins, passwords, users or the network is in that list. Details in `docs/API.md`.

`GET /settings/contract` (administrator, scope `admin:policy`) is the contract of ALL the settings of `server.cfg`, the switches of this page and the rest: for each key its group, type, range, default and unit, whether a change is in force at once or read when the server starts, which route writes it (`PUT /auth/policy` for the keys above, `server.cfg` for the others, which a `PUT /auth/policy` refuses with `bad_policy` and the name of the key), the role and scope it needs, whether it is a secret (its value is then never given back and the audit writes `***`), the kind of risk, and a label, a short help and a warning in eight languages. The answer is `docs/settings-contract.json` with `values` (the value in force of every key that is not a secret) and `server_version`. The answer to `PUT /auth/policy` also has `changed` (the key, the old and the new value, `apply`: `now` or `restart`, and `restart_required`). Studio and the apps draw their settings pages from it and keep a copy of the file with a parity guard (`docs/CLIENT_SYNC.md`). `GET /settings/values` is the light view for a viewer or an operator (the value in force, `origin` `file` or `override`, `editable`; no secret, no text, no path; `ETag`), read only: it changes nothing of the switches above.

`GET /auth/keys` (administrator) lists the tokens of programs by identifier, name, role, age, last use and expiry, and tells the SHA-256 fingerprint of the certificate named by `tls_cert_file` in `server.cfg` (the certificate the reverse proxy in front of the server shows; the server does not terminate TLS itself), with `tls.spki` (the pin of its public key, base64, what phones and screens pin) and `tls.pin_code` (`eh3d-pin:<spki>`, the text of the pairing QR code). The three are `null` when no certificate is named or the file holds none. No secret is ever in it.

## The audit

Every login (`login`: who, role, application, session, address), every failed login (`login_failed`: the code, never the password), every login refused for its application (`login_denied`), every logout, closing and renewal of a session, and with `audit_denials` (on by default) every request refused with `401` or `403` (`denied`: method, path, address and whether a token came; the query is never written, because a ticket may be in it). The lines go to the console and to `audit.jsonl`. No password and no token is ever written, whole or in part.

`GET /audit?since=&until=&who=&event=&limit=` (administrator) reads them back: the lines of `audit.jsonl` and of the older copy the file was set aside as, the newest first, as objects with `at` (seconds since 1970), `event` and the fields the event was written with. `limit` is 100 by default and at most 1000. With `audit_file` off the answer says `"enabled": false` and has no lines.

## What has been tried

All of it runs in the tests through the real router. The mobile apps, the panel and the watch have not been changed to use these routes yet.
