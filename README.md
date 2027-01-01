<!-- =============================================================================
EH3D-SERVER
Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
GPL-3.0-or-later - see LICENSE
============================================================================= -->

<p align="center">
  <img src="images/EH3D_BANNER.svg" alt="EH3D-SERVER banner" width="100%">
</p>

# <img src="images/brand/png/icon-64.png" alt="" width="40" height="40" align="absmiddle"> EH3D-SERVER

<p align="center">🇺🇸 <b>English</b> | <a href="README_spa.md">🇪🇸 Español</a> | <a href="README_fra.md">🇫🇷 Français</a> | <a href="README_ita.md">🇮🇹 Italiano</a> | <a href="README_deu.md">🇩🇪 Deutsch</a> | <a href="README_zho.md">🇨🇳 中文</a> | <a href="README_jpn.md">🇯🇵 日本語</a> | <a href="README_por.md">🇵🇹 Português</a></p>

### The center of the EH3D programs: it takes jobs from DRILLPRO, ROUTEPRO and the clients to come, plans them, runs them on the machine through its node and tells everybody how they go

<p align="center">
  <img src="https://img.shields.io/badge/License-GPL%203.0--or--later-blue.svg" alt="GPL 3.0 or later">
  <img src="https://img.shields.io/badge/Stack-Rust-DEA587.svg" alt="Rust">
  <img src="https://img.shields.io/badge/Languages-8-00E5FF.svg" alt="Languages">
  <img src="https://img.shields.io/badge/Version-0.5.0-0f6cbd.svg" alt="Version">
  <img src="https://img.shields.io/badge/Maturity-functional-4CAF50.svg" alt="Maturity">
</p>

---

**Honesty check - what actually runs today:** a Rust server (axum) with a REST and websocket interface that keeps users, machines and jobs, plans a drilling or routing job (holes and paths, or an Excellon or HP-GL file with its tool table) with the libraries of EH3D-DRILLPRO and EH3D-ROUTEPRO, shows a preview, and runs it on a machine through its EH3D-NODE-BUNGARD or on a simulator, with the dialogs of the operator, a stop and every change told as it happens. 1907 tests run on a computer, the jobs against the simulator. **Nothing has run on a real machine through it yet**, it does not terminate TLS, and of the clients besides the programs, EH3D-STUDIO exists (never tried against a real machine) and the Android app and the panel next to the machine do not exist yet. It is also the server of every EH3D application, with four common services (a store of projects, shared catalogs, machine plugins with a queue of jobs and a stream of events, and one login); they run only in the tests and no application uses them yet.

---

> **Safety and security status:** this is not a safety system. A job never starts by itself: a person with the role of operator starts it, one job at a time on a machine, and the planning refuses holes and paths outside the table and tools that are missing or out of range. Every request needs a token (a viewer reads, an operator runs jobs, an administrator manages users, tokens and machines); passwords are kept as Argon2 hashes, session and program tokens only as SHA-256, and the token of a node is never shown by the API. The server is for the house or a VPN into it: put HTTPS in front before anything outside reaches it. The stop of the machine does not depend on the server alone: the node stops by itself when its link goes quiet. The project is independent: it is not made, endorsed or supported by Bungard Elektronik.

## 📋 At a glance

| | |
|---|---|
| Version | `0.5.0` |
| Maturity | Functional |
| Tests | 1907 |
| Stack | Rust (axum, tokio) |
| On real hardware | No: tested against the simulator; nothing has run on a real machine through the server yet |

**Jump to:** [Overview](#-overview) · [Architecture](#-architecture) · [Quick start](#-quick-start) · [Testing](#-testing) · [Structure](#-repository-structure) · [Related](#-related-projects)

## 🚦 Project status

Each line is one part of this repository and the light says how far it is today. It is written from what the repository can show (tests, builds, runs), not from what is planned.

🟢 Done and verified · 🟡 Works, with known limits · 🟠 Partly done or not verified yet · 🔴 Not done or not working

| Area | State | What it means here |
|---|---|---|
| Software | 🟡 | A Rust server (axum) keeps users, machines and jobs, plans drilling and routing jobs with the libraries of EH3D-DRILLPRO and EH3D-ROUTEPRO, shows a preview and runs the job with operator dialogs and a stop. |
| Tests | 🟡 | 1907 tests pass (`cargo test`): 949 in the modules and 958 on the interface end to end, with jobs running on the simulator (55 in `tests/api.rs`, 7 with the real programs in `tests/programs.rs`). |
| Interface for clients (API) | 🟡 | The REST requests and the websocket events are written down in `docs/API.md` (the routes also in the OpenAPI contract `docs/openapi.yaml`) and covered by the tests; only the programs' own server connection uses them so far. |
| Common services | 🟠 | The project store, the shared catalogs, the machine plugins with their queue and events, and the single login run in the tests on a computer; no application uses them yet, nothing has run on a real machine through the queue, and the catalogs have not been loaded with the real data of their programs. |
| Clients | 🔴 | EH3D-STUDIO and the Android app use it (neither tried against a real machine); the iOS app and the touch panels next to the machines are in development and have not run on hardware. |
| Security | 🟡 | Every request needs a token with one of three roles, passwords are Argon2 hashes and wrong passwords are slowed down; the server does not terminate TLS (put HTTPS in front) and has had no independent review. |
| Real hardware | 🟠 | The jobs have only run against the simulator: nothing has run on a real machine through the server. |
| Deployment | 🟠 | A systemd unit and `docs/DEPLOY.md` describe the service on the CM5; this repository does not record a deployment as done. |
| Integration | 🟠 | It plans with the same libraries as EH3D-DRILLPRO and EH3D-ROUTEPRO (their folders must sit next to this one) and talks to the link of EH3D-NODE-BUNGARD, which it has only reached through the simulator. |
| Documentation | 🟡 | README in eight languages, the API reference and the guide to running it as a service. |

## 🎯 Overview

* The **jobs**: a drilling job (holes and tools, or a `.NCD` file with its tool table) or a routing job (paths and tools, or a `.PLT` file with its tool table), planned with the libraries of the programs, so a client draws and a machine does exactly the same thing; refused with a code when a hole is outside the table or a tool is missing.
* **Free G-code jobs:** a job of `kind: gcode` carries the text of a program; the server cleans it (no comments, no settings commands of the controller), judges its `S` and `F` against the spindle of the machine and runs it line by line on the simulator or on a GRBL controller on a serial port of the server (`connection.kind = grbl`, a build with `--features serial`). The job can be held (`pause`), released (`resume`), stopped (`cancel`). A stop holds the movement and resets the controller only once it says that the machine stands still. A job that stopped goes on from the line it reached, after the operator confirms: up to a safe height, the spindle on and given its time, across to the point, down to it and on. Before the spindle or the laser is switched on again the job asks a second time, with its own question, unless the machine is said to carry a spindle (`tool_head`); a laser is switched on only once the head is back over the point. Before the tool goes down into the work again, with the head over the point and the spindle the program had on already turning, every machine not said to carry a laser asks once more, with its own question (`pause.plunge`). Where the state of the controller or the position is not certain, it is refused with the reason. Tried on the simulator only, never on a real GRBL controller. A program the controller would read in another way than the server did (an unreadable or repeated word, a command of the controller in the middle of a line, code after `M2`/`M30`, a wait for the operator with the spindle on) is refused with the line and the reason.
* The **preview**: the work in the order the machine does it, the tools with their count, the bounding box, an estimate of the time and the item at which each hole is finished - what a screen needs to draw the board and follow the job.
* The **run**: a job is ready until a person starts it; it runs on the library of the programs (the handshake, the arming, the reference run, the holes, the stop), waits at the dialogs of the operator (change the tool, confirm the spindle) until someone confirms, and can be stopped; the machine stops with the drivers off.
* The **machines**: for each one how to reach it (an EH3D-NODE-BUNGARD over the network, or the simulator), the text of its configuration files and the values tuned on it, so the calibration of a machine lives in one place for every client.
* The **fleet and the stations**: every machine belongs to a station (the bench, the room, the workshop) and `GET /api/v1/fleet` answers all of them at once, grouped by station, with what each one is doing (free, busy, waiting for the operator), its job with the progress and the number of jobs ready; the machines run at the same time, one job on each.
* The **people and the programs**: users with three roles, tokens for programs shown once, a slowdown on wrong passwords, and a set-up code on the console for the first administrator.
* The **events**: a websocket that sends every change of a job as it happens.
* The **service**: one binary and a small text file of settings, on port 18200 by default (not ARMOR's nor HYDRA-UMC's), with a systemd unit for the CM5.
* **Planned, not built yet**: HTTPS in the server itself, and the use of the node's lamps and its buffer to finish a held job when the server goes away.
* **A dry run of the exact plan and sanity checks in the view of every job:** the steps of a drilling or routing job are followed on paper, the way the control unit reads them, and the view carries `dry_run` (how far each axis goes from its switches, where the plan ends, the steps and the seconds) and `warnings` (a unit that is probably wrong, a work bigger than the table, a scale that is not 1). A plan that takes an axis past the course of the machine file is refused with `outside_course`, or only listed when the tuning of the machine says `dry_run = warn`; `dry_run_margin_mm`, `sanity_tiny_mm` and `sanity_far_mm` are keys of the same tuning. The measure and the summary come from `eh3d-summary` in EH3D-COMMON, so every program says the same.
* **The radius of the cutter in routing jobs:** when the tuning of a machine gives the diameter of its cutter (`cutter_mm`, `cutter_mm_tN`), a plot file is cut with the compensation of EH3D-ROUTEPRO (outlines outwards, cut-outs inwards, open paths as drawn, refused when the cutter does not fit) and the view shows the way that is really cut. Paths sent already worked out stay as sent unless the request says `compensate_paths`. Without a diameter nothing changes. Not tried on a machine.
* **A few settings can be changed from a client:** an administrator writes with `PUT /api/v1/settings/values` the settings that cannot loosen any protection (history kept, polling, the computing tasks) and, only to a stricter (lower) value, the limits (sizes, counts and times of what the server accepts: a higher one is refused with `setting_not_stricter`); comments of `server.cfg` stay, the change is in the audit and a restart is needed. `settings_write = false` turns it off; the systemd unit lets the server write the folder of its settings (`docs/DEPLOY.md`). No client uses it yet.
* **The four common services, for every EH3D application:** a **project store** (files with every version kept and checked, `If-Match` so two people never overwrite each other, an editing lock, import and export of the `.eh3dproj` container), **shared catalogs** (materials, tools, machine profiles, libraries and the components base, with search and `ETag`), **machine plugins** (any kind of machine behind one interface, a queue of jobs with history, a stream of server-sent events and notifications) and **one login** (the application and the role as claims, sessions that can be listed and closed, a policy for passwords and lockout). See [docs/SERVICES.md](docs/SERVICES.md).
* **Withdrawn revisions:** the owner or an administrator can withdraw a revision of a project without deleting its file, and restore it later. It records who and when, stays hidden unless asked for, and nothing new can be made from it.

## 🧩 Role in EH3D

EH3D-SERVER is the center of the EH3D family: the programs send their jobs to it, it talks to the machines through their nodes, and the other clients see and send the same jobs through the same interface. It uses the libraries of [EH3D-DRILLPRO](https://github.com/JuanenRac/EH3D-DRILLPRO) and [EH3D-ROUTEPRO](https://github.com/JuanenRac/EH3D-ROUTEPRO) and speaks to [EH3D-NODE-BUNGARD](https://github.com/JuanenRac/EH3D-NODE-BUNGARD).

## 🏛️ Architecture

<p align="center">
  <img src="images/architecture.svg" alt="EH3D-SERVER architecture: who uses it, what it holds and what it depends on" width="100%">
</p>

How the parts of this repository fit together: who uses it, what it holds and what it depends on. The picture is drawn from `docs/architecture.json` and checked against the code.

## ✨ Features

* **A preview that is the plan:** the preview and the real run come from the same planning, so what a client draws is what the machine does.
* **A job never starts by itself:** it is created ready, and only an operator starts it; one job at a time on a machine (`409 machine_busy`).
* **Operator dialogs over the network:** the job pauses at the tool change and the spindle confirmation until a client confirms.
* **A drilling or routing job can be held (tried on the simulator only, not on a machine):** `pause` holds it at the end of the hole or path it is on, with the head clear of the work. When the pause stopped the spindle (`pause_spindle = stop`), one named answer starts it and a second one lets the head go on; nothing confirms them by itself.
* **The end of a pause on a laser asks apart:** the resume of a held controller switches the beam on again, so on a machine with `tool_head: "laser"` the first resume only asks and the job goes on when a person confirms that question by name (`grbl_laser_pause_confirm`, on by default). Tried on the simulator only, not on a machine.
* **Tabs, perforation and adjusting a laser job while it runs (off by default, simulator only, not tried on a machine):** with `laser_vector_bridges` a cut of a vector job may leave tabs or dashes whole; with `laser_live_adjust` a person may change the power and the speed of a running job (`POST /work/machines/{id}/laser/adjust`), never past the limits of the server (`laser_live_adjust_power_max_pct` and `laser_live_adjust_speed_min_pct`: by default the power is only lowered and the speed only raised) nor past those of the machine.
* **Kerf, hatch and shared records for PNP and LASER (simulator only, not tried on a machine):** with `laser_vector_shape` (off by default) a cut of a vector job may compensate the width of the beam and an engraving may fill its closed shapes, within the same limits of power, feed and bed; the server also keeps the phases of pick-and-place boards and the results of laser material tests (records only: nothing moves).
* **Live events:** a websocket tells every change of a job as it happens, with the summaries of the jobs on connect.
* **Calibration in one place:** the configuration files and the tuned values of each machine are kept on the server, so every client plans with the same numbers.
* **A job that was running when the server stopped is marked failed:** nobody knows where the machine was, so nothing resumes by itself.
* **Durable files:** users, tokens, machines and jobs are JSON files written through a temporary file that is flushed to the disk before it replaces the old one, with the folder flushed after it; the file that is replaced is kept once as `<name>.bak`. A damaged file is still an error, never a silent restart from nothing, but when the copy is good the error names it and says how to recover (copy it over the file); it is never loaded by itself.
* **Updates from GitHub:** with `updates_dir` the server offers, to an administrator, the check of the latest releases of itself and of EH3D-STUDIO and their update (`/api/v1/updates`); a small helper started by systemd (`deploy/eh3d-update.py`) does the downloading, checks the SHA-256 of each file, refuses an archive with names outside its folder, replaces the installed folder (the old one is kept as `.previous`) and restarts the service. It demands a signature: the machine needs the file `/etc/eh3d-update.signers` and the release must publish the OpenSSH signature (`.sig`) of every file, which has to verify; without the file, or without a valid `.sig`, nothing is installed. A release later than the last one published without it also needs its record, `eh3d-release.json` (repository, version, and the name, architecture and SHA-256 of every file), signed the same way: nothing is installed if it is missing, signed by another key or does not agree with the download. The installation checked by the hash alone has to be allowed on purpose (the switch `update_allow_unsigned` of the security page of Studio, `require_signature` in the settings of the helper or its option `--allow-unsigned`), and even then a published signature must verify. It replaces itself with the copy that comes in the release. It has been tested with GitHub and systemd replaced by stand-ins, never on a real installation. An administrator can also put back the version that the last update left behind and empty the history of the updates.
* **Operation:** SIGTERM (`systemctl stop`) stops the machines that are running and then the server, in order; the systemd unit is hardened (`UMask=0077`, group `dialout`, no home folders, no new privileges); `GET /api/v1/health` gives the version, the revision of the interface and `ok` or `degraded` (a full or read-only disk, or a panic that poisoned a lock, which the server now survives), and more to who is logged in; a nightly timer backs up the data folder (`deploy/eh3d-backup.py`); `deploy/Caddyfile.example` and `docs/DEPLOY.md` give HTTPS with Caddy. These files are tested as files, never on the CM5.
* **Health, support and backup:** an administrator sees processor, memory, disk and temperature of the computer, downloads a support bundle with no names, addresses or secrets and, with `backup_enabled`, makes an encrypted backup of the data folder and restores it at the next start (`/api/v1/system`). Tried in the tests only.
* **Who has to prove more:** a login at a registered station asks for the code of two-step sign-in unless that station is allowed not to (off by default); the backup asks again for the password and the code; an `.eh3d` file with source code is downloaded by an administrator only; the passwords of a factory package travel only through HTTPS or from the computer of the server. Making a user, setting a password, raising a role, making or rotating a token and taking two-step sign-in off another person also ask for the password of the login (and the code, with two-step sign-in on; nobody is required to turn it on); a token of a program does none of this unless `tokens_manage_accounts` is on (off by default). Studio and the mobile apps have to follow these rules ([docs/CLIENT_SYNC.md](docs/CLIENT_SYNC.md)). Tried in the tests only.
* **The node of the drill head through the server:** when the configuration of a machine names the node (`head_address`, `head_token`), the server hands on its status (`GET /api/v1/machines/:id/head/status`), its camera as MJPEG (`.../head/stream`, with the token in the address for a browser) and a measure of the table (`POST .../head/measure`, operator), so a program on another network reaches it with the same login. Tested against a stand-in node, never against a real one.
* **The versions of the nodes, read only:** with `node_versions_enabled`, `GET /api/v1/nodes/versions` puts next to each feeder, head and drill head node the version it says and the one `server.cfg` expects, and marks the ones that are older or say none. This route only reads. Off by default; tried against nodes in memory only.
* **Updating the drilling nodes, off by default:** with `node_update_enabled` an administrator sends a drilling node a signed firmware image from the server, confirming each time with the password of the login (and the second-step code), with the machine still; each node has its own key, made by the server and shown once, and is reached over HTTP or over HTTPS trusting only the certificate whose fingerprint a person confirmed (`docs/NODE_UPDATE.md`). Tried against a node in memory only, never on a real node.
* **The quality check through the camera of the head:** the server turns the ring of LEDs on, takes a picture from the node, judges it with the analyser of the shop (the profile of each machine is kept by the server), makes the ring say how it went (green, or red blinking) and keeps the last check so the screen next to the machine and the phones show it: `GET/POST .../head/light`, `GET .../head/snapshot`, `POST/GET .../head/inspect`, `GET/PUT .../head/inspect/profile` and `POST .../head/inspect/calibrate`.
* **The spindle of the machine:** `GET` and `PUT /api/v1/machines/:id/spindle` say which spindle the machine carries (`original` or `vfd`) and its limits (turns, feed along the cut, plunge feed, thickest bit); a job that asks for more is refused with `spindle_limit` (the safety switch `guard` is `reject` by default; with `warn` the job goes through with the turns cut to the top of the spindle and every excess listed in `spindle_warnings`).
* **Fabrication (off by default):** the branches of manufacture of an `.eh3d` file of the store (code, firmware, assembly, test, production, product), a package for a factory signed on the computer of its owner, so the server never has the key, and the import of the lots that come back; a lot of another project is always refused, and results without a signature that verifies are refused unless an administrator asks to take them. Tried in the tests only. See [docs/FABRICATION.md](docs/FABRICATION.md).
* **A project store with versions:** a file is never overwritten, every write is a new version with its SHA-256, a write over an existing file must say which version it was made from (`If-Match`), the bytes are checked against their hash at every read, and names that could leave the folder or belong to Windows are refused.
* **Machines behind plugins:** the Bungard machines are the `bungard` plugin (same machines, same jobs, same old routes) and a `demo` plugin without hardware serves the tests, and the simulators `laser` (limits of power and feed, an emergency stop that latches), `pnp` (feeders and placement jobs) and `pcb` (checks and reports) serve the laser, pick-and-place and board programs; `cnc` (a program held to the travel, a jog with limits, an emergency stop that latches until an administrator releases it), `gerber` and `cam` (Gerber checks, G-code for drilling, outlines and isolation) and `printer3d` (limits of temperature by model, watched heaters, drivers for Moonraker and OctoPrint) do the same for CNC, board-tool and 3D-printing programs; a generic queue keeps the history of every job, and a stream of events (`GET /api/v1/events/stream`) lets a client reconnect with `Last-Event-ID` without losing anything. All of these plugins are **simulator only**: their capabilities say `evidence: simulator` and the detail of each of their machines says `simulator_only`, and nothing has run on a real laser, router, pick-and-place machine, board station or printer through the server. The server can announce itself on the local network (`_eh3d._tcp`, off by default), serves its own contract at `GET /api/v1/openapi.json`, and, behind a switch that is off by default and a key per machine, answers read-only routes for Moonraker and OctoPrint clients. Also simulated: `vision` (the results of the camera programs as `vision-<kind>.json` artifacts) and `cad` (checks and reports of the PHOENIX-CAD project file), a Marlin printer on a simulated serial line and, as an experiment, a Bambu Lab printer in LAN mode that never accepts a certificate that is not the pinned one; a farm route shares a print among the free printers and leaves each copy waiting for a person; behind two more switches, off by default, the compatibility routes can also write (upload to the queue, pause, cancel) and the server can slice a mesh into G-code inside the limits of a printer profile. The slice route can also give the program as a binary G-code file (`.bgcode`) and read one back, and it reads 3MF files whose model is deflated; behind the switch `bambu_lan_enabled`, off by default, the server can reach a real Bambu Lab printer over TLS with its certificate pinned by fingerprint, an experiment that has only run against a printer in memory. For the reading of a printer that has no fingerprint set, the switch `bambu_remember_certificate` (off by default) keeps the certificate it shows the first time and takes only that one afterwards, until an administrator forgets it. Behind the switch `bambu_allow_files_read` (off by default), an operator can also list the `.3mf` files on the storage of such a printer and download them, read only: the server cannot upload, delete, rename or print, and it has been tried only against a printer made by the tests. The feeder and head nodes of a pick-and-place machine (EH3D-NODE-PNP-FEEDER and EH3D-NODE-PNP-HEAD) can be registered (`/api/v1/pnp/nodes`, off by default with `pnp_nodes_enabled`): the server asks them with their token, shows their health in the API and in the fleet, and treats silence, a refused token or a node that says it is safe as not ready, so no job of that machine starts meanwhile (simulator only: the tests ask nodes in memory). Behind `pnp_head_outputs_enabled`, off by default, a person can also use the paste dispenser and the generic actuators of a head node and order its check on itself: switching anything on asks for the role of operator, never a token of a program or a phone, the password typed again from Studio, a ready node and no job running on its machine; switching off and stopping stay open, and the stop of every machine switches those outputs off (tried only against a head in memory, never on a real one). A job of a laser, a pick-and-place machine or a CNC machine has a hash that a person can authorise (`/api/v1/work/jobs/{id}/authorize`), and with `work_require_authorization` on it starts only with that authorisation. The orders to a printer on Klipper or OctoPrint can be switched off (`printer3d_lan_enabled`, on by default): it is then read, and only pause, cancel, heaters off and the emergency stop are sent.
* **Printers watched, read only:** a list of 3D printers (Bambu Lab in LAN mode over TLS with a pinned certificate, Klipper through Moonraker, or simulated) whose state the server reads and shows at `/api/v1/printers`: temperatures, progress, time left, layers, alerts and whether there is a camera. It never sends a printer an order, G-code or a file, and no route could. Off until `printers_enabled`; the access code or key of a printer is kept apart and shown as `***`. Tried against printers in memory only: nothing has run against a real printer. Each printer also has its state and alerts in plain words in the eight languages (`GET /api/v1/printers/{id}/access`, with a sound, a voice text and a large-text hint for the clients to use) and a history of how its prints started and ended (`GET /api/v1/printers/{id}/history`); the translations have not been reviewed by a native speaker.
* **One login for every application:** a login says which application it is for, a person sees and closes their own open sessions and an administrator anybody's, passwords and lockout follow the settings, and the audit has the logins, the refusals and the closings, never a secret; `GET /api/v1/auth/policy` shows Studio the switches of security.
* **Moving by hand from Studio:** a jog or a test fire from Studio needs the password typed again (checked by the server, ending after `motion_unlock_s` without use, 5 minutes by default) and a button held down, as from a phone; releasing it, or losing the page or the network, stops the machine. Tried on the simulators only. Both are **off by default**: an administrator switches `hand_motion_enabled` on first.
* **State on MQTT, off by default:** with `mqtt_publish_enabled` the server publishes its status, the job counts and the state and progress of each machine on your MQTT broker. It only publishes: no order is taken, and no names or secrets are sent. Tried against a broker in memory only ([docs/MQTT.md](docs/MQTT.md)).
* **Program files from a phone for CNC and laser, off by default:** a short list of what the file may hold, then the limits of the machine; the job is always held and can only be started at Studio or at a panel, never from a phone. Simulator only.

## 🔒 Security & Safety

| Threat | Defense |
|---|---|
| Anyone on the network sending requests | every request but the health check, the first set-up and the login needs a token (`Authorization: Bearer`, or `?ticket=` for the websocket); three roles: viewer reads, operator runs jobs, administrator manages users, tokens and machines |
| Guessing a password | five wrong passwords block the name, for 30 s and then 60 s, 120 s and so on while they go on (`429 throttled`); the answer does not say which part was wrong, and an unknown name costs as much as a known one |
| A copy of the data folder | passwords are Argon2id hashes; session and program tokens are random and only their SHA-256 is kept, so a copy of the folder logs nobody in; the token of a node is never shown by the API |
| Taking over a fresh server | the first administrator is made with a set-up code that only the console prints |
| Locking everybody out | the last administrator cannot be deleted, disabled or demoted (`409 last_admin`) |
| A job that starts by itself or a second job on a machine | a job is created ready; only an operator starts it, and a machine runs one job at a time |
| A plan that would hit the table or use a missing tool | the planning refuses holes and paths outside the table, and tools that are missing or out of range, with a code |
| The server dies while the machine moves | the node stops by itself when its link goes quiet; the job is marked failed and never resumes by itself; the service stops its jobs on SIGINT |
| A huge request | the body is limited (`max_body_mb`, 8 MB by default) |
| Not knowing who did what | an audit line for every login (failed ones too), job, stop and change, on the console and in `audit.jsonl`; a job says who started and who stopped it; no secret is written |
| A client that writes its own address in a proxy header | `X-Forwarded-For` is believed only with `trust_forwarded_for` on and only on a connection from 127.0.0.1; off by default |
| A program token forgotten on a borrowed laptop | tokens can expire (`days`, `token_default_days`) and the list shows when each was last used |
| A thread of the server panics | with `exit_on_panic` (on) the running jobs are stopped and the server exits so that systemd starts it again |
| A damaged data file | an error, never a silent start from nothing |
| A service with too many rights | the systemd unit runs as its own user with `NoNewPrivileges`, `ProtectSystem=strict`, `PrivateTmp` and only three writable folders (data, updates and settings) |
| A job that asks the spindle for more than it gives | with a spindle chosen for the machine, the planning refuses (`422 spindle_limit`) turns or feeds beyond its limits, both when the job is made and when it starts; the switch is `reject` unless an administrator sets `warn` |

**What is not defended:** the server does not terminate TLS, so tokens and passwords cross the network in the clear unless HTTPS is put in front; the token of the websocket is in the address; it has had no independent review. Report a vulnerability privately (see [SECURITY.md](SECURITY.md)).

## 🔌 Interfaces

| Interface | What it is | Where |
|---|---|---|
| REST | `/api/v1/`: `health`, `setup`, `login`, `logout`, `session`, `account`, `users`, `tokens`, `updates`, `fleet`, `fleet`, `machines` (with `preview` and `jobs`), `jobs` (with `start`, `confirm`, `cancel`); JSON in and out, errors as `{"error","detail"}` | [docs/API.md](docs/API.md), `src/api.rs` |
| Websocket | `GET /api/v1/events?ticket=...`: a `hello` with the summaries of the jobs, then `job` and `job_removed` for every change | [docs/API.md](docs/API.md) |
| To the machine | a machine's `connection` is `node` (an EH3D-NODE-BUNGARD at an address with its token) or `demo` (the simulator) | [docs/API.md](docs/API.md), `src/machines.rs` |
| Command line | `eh3d-server [--config FILE] [--check]`; `--help` lists it; `--check` verifies the settings and the data folder without starting (exit code 1 when a check fails, 2 for a wrong command line) | `src/main.rs` |
| Service | one binary, port 18200 by default, a systemd unit | [docs/DEPLOY.md](docs/DEPLOY.md), `deploy/eh3d-server.service` |
| Common services | `/api/v1/apps/{app}/projects`, `catalogs`, `plugins`, `work`, `notifications`, `auth`; `GET /api/v1/events/stream` sends server-sent events | [docs/SERVICES.md](docs/SERVICES.md), [docs/openapi.yaml](docs/openapi.yaml) |

## ⚙️ Configuration

`server.cfg` (or the file given with `--config`) holds 154 optional keys; an unknown key or a value out of range is an error at start. `server.cfg.example` explains them.

| Key | Default | Range | What it does |
|---|---|---|---|
| `listen` | `127.0.0.1:18200` | an address and a port | where the server listens; this computer only by default (18200 is its own port) |
| `network_open` | `false` | true or false | listen on every address of the computer when `listen` is this computer only; a switch of the security page, read when the server starts |
| `update_allow_unsigned` | `false` | true or false | let the update helper install a release that has no signature when its hash is right; a switch of the security page (off: a signature is required) |
| `data_dir` | `data` | a folder | where users, tokens, machines and jobs are kept; back it up |
| `session_hours` | 12 | 1 to 720 | how long a login lasts |
| `max_body_mb` | 8 | 1 to 256 | the largest request, in megabytes |
| `keep_jobs` | 200 | 10 to 100,000 | how many finished jobs the list keeps |
| `exit_on_panic` | `true` | true or false | when a thread panics: stop the machines and exit so that the service restarts it (false: only write the panic) |
| `backup_enabled` | `false` | true or false | whether an administrator may make and restore encrypted backups of the data folder |
| `tokens_manage_accounts` | `false` | true or false | whether a token of a program with the administrator's scopes may make users and tokens, set passwords and raise roles |
| `trust_forwarded_for` | `false` | true or false | take the client's address from `X-Forwarded-For`, only on a connection from 127.0.0.1 (the local proxy) |
| `persist_sessions` | `false` | true or false | keep the logins on the disk (only the hash of each token) so a restart logs nobody out |
| `token_default_days` | 0 | 0 to 3650 | days a token of a program lasts when none is given (0: it does not expire) |
| `events_ping_s` | 30 | 1 to 3600 | seconds between the pings of the websocket of the events |
| `events_idle_s` | 90 | 2 to 86400 | seconds without any sign of life (a pong counts) before that websocket is closed |
| `audit_file` | `true` | true or false | write the audit (who did what) to `audit.jsonl` besides the console |
| `job_log` | `true` | true or false | write a line at the start and at the end of every job to `eh3d-jobs.log` |
| `log_max_kb` | 1024 | 16 to 1048576 | kilobytes at which the audit and the job log are set aside (one older copy of the job log is kept, four of the audit) |

The limits and the switches of the common services (the store, the catalogs, the queue, the stream of events, the logins, the passwords) are keys of the same file, each with its explanation in `server.cfg.example`; `GET /api/v1/auth/policy` shows an administrator the switches of security.

Names of users and tokens: letters, digits, `.`, `_` and `-`, up to 32 characters; passwords: 8 to 128 characters. The values tuned on each machine are not here: they live in the machine record, in the format of the machine file of the programs.

## 🚀 Quick start

You need a stable Rust toolchain, and EH3D-DRILLPRO and EH3D-ROUTEPRO next to this folder (the server uses their libraries).

```bash
cargo build --release
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --all --check
python -I tools/ci_validate.py
```

Run it with `run.bat` (Windows) or `./run.sh` (Linux); it builds first if needed. While it has no user the console shows a set-up code: make the administrator with `POST /api/v1/setup`, log in, add the machine with its node's address and token, and make a token for each program. `server.cfg.example` lists the settings; `docs/DEPLOY.md` installs it as a service on the CM5.

## 🧪 Testing

The suite has 1907 tests (`cargo test`, run on Windows and Linux in the CI with COMMON, DRILLPRO and ROUTEPRO checked out next to the server): 949 in the modules (settings and their ranges, users, roles, tokens, the slowdown on wrong passwords, the files and the job book, planning), 55 on the interface end to end through the real router (`tests/api.rs`), 2 that keep the examples of the answers that the clients read (`tests/examples.rs`), and 7 with the real programs sending their jobs to a real server on a real port, with the machine on the simulator (`tests/programs.rs`). The other files of `tests/` add 892 more (the four common services with their documents, artifacts, computing tasks, sharing, events, the catalog of the errors, the routes of the API document, a stop by signal and a panic). The CI also runs `cargo fmt --all --check`, `cargo clippy` with warnings as errors and `python -I tools/ci_validate.py`. Nothing here has been tested against a real node or machine. The helper that does the updates has 74 more tests of its own (`python -I tests/test_update_helper.py`, with GitHub and systemd replaced by stand-ins). Two more test files check that a panic that poisons a lock does not stop the server (`tests/poison.rs`) and that the real binary stops on SIGTERM (`tests/sigterm.rs`, on Linux); the backup and the files of the deployment have 14 and 24 tests of their own (`tests/test_backup.py`, `tests/test_deploy_files.py`). Two more test files check the websocket of the events on a real socket (`tests/events.rs`, 3 tests) and the catalog of the error codes against the source of the server (`tests/errors.rs`, 3 tests). The contract of the routes is checked against the router by `tests/openapi.rs` (6 tests) and by `python -I tools/check_openapi.py`, which the CI also runs.

## 🏗️ Build & Release

The version lives in `Cargo.toml` and in `eh3d.project.json`, and each version has its entry in [CHANGELOG.md](CHANGELOG.md). `build.sh` / `build.bat` build the release binary (`target/release/eh3d-server`) in a live panel, and `test.sh` / `test.bat` run only the tests; neither changes the version. No release has been published yet. On a CM5 (aarch64 Linux) build it on the machine itself; `docs/DEPLOY.md` installs it as a service.

## 📂 Repository Structure

<p align="center">
  <img src="images/repository-structure.svg" alt="Repository structure of EH3D-SERVER" width="100%">
</p>

<details>
<summary>Text version of the tree</summary>

```text
EH3D-SERVER/
├── src/
│   ├── api.rs                                                                                           the REST routes and the websocket
│   ├── auth.rs                                                                                          users, roles, tokens and the slowdown on wrong passwords
│   ├── plan.rs                                                                                          from the request to the items the machine runs
│   ├── jobs.rs state.rs                                                                                 the jobs and what the server is made of while it runs
│   ├── audit.rs errors.rs panic.rs                                                                      audit, job log, error codes, panic exit
│   ├── machines.rs store.rs                                                                             the machines, and the files written through a temporary file
│   ├── config.rs lib.rs main.rs                                                                         the settings file, the library root and the program
│   ├── settings.rs                                                                                      the contract of the settings keys
│   ├── updates.rs  head.rs                                                                              the updates of the services
│   ├── inspect.rs                                                                                       the quality check through the camera of the head
│   ├── gcode.rs gcode_run.rs                                                                            free G-code: cleaning, reading and the run on the simulator or on GRBL
│   ├── spindle.rs                                                                                       the spindle of a machine, its limits and the safety switch
│   ├── pstore.rs api_pstore.rs                                                                          the project store: versions, locks, the container
│   ├── api_fabrication.rs                                                                               fabrication files: branches, factory package, lots
│   ├── catalogs.rs api_catalogs.rs                                                                      the shared catalogs: materials, tools, libraries
│   ├── plugins.rs work.rs feed.rs api_work.rs                                                           machine plugins, job queue, events, notifications
│   ├── laser.rs pnp.rs pcb.rs plugin_*.rs                                                               the simulated laser, pick-and-place and board machines
│   ├── printers.rs api_printers.rs printer_readers.rs printer_status.rs                                 the 3D printers the server watches, read only
│   ├── printer_access.rs printer_history.rs                                                             the printers in plain words and the history of their prints
│   ├── bambu_state.rs bambu_source.rs bambu_net.rs bambu_command.rs bambu_files.rs                      the state of a Bambu printer, read only
│   ├── pnp_nodes.rs api_pnp_nodes.rs                                                                    the nodes of the pick-and-place machines
│   ├── pnp_head.rs api_pnp_head.rs                                                                      the dispenser, actuators and check of a head, off by default
│   ├── node_versions.rs                                                                                 the firmware versions of the nodes, read only
│   ├── node_update.rs api_node_update.rs                                                                updating the firmware of the drilling nodes
│   ├── cnc.rs gerber.rs cam.rs                                                                          the simulated CNC machine and the Gerber and CAM workers
│   ├── mdns.rs compat.rs                                                                                mDNS announcement and compatibility keys
│   ├── printer3d.rs printer_drivers.rs simjobs.rs simclock.rs secrets.rs                                the 3D printers, their drivers and what the simulations share
│   ├── marlin.rs bambu.rs bambu_mqtt.rs tls_pin.rs printer_lan.rs slicer.rs api_slice.rs multipart.rs   the Marlin and Bambu Lab printers (simulated) and the small slicer
│   ├── bgcode.rs inflate.rs heatshrink.rs                                                               binary G-code files (.bgcode) and the compression they use
│   ├── apps.rs api_auth.rs                                                                              the applications and the single login for all of them
│   └── backup.rs health.rs api_system.rs                                                                the health of the system, the support bundle and the encrypted backup
├── tests/                                                                                               the interface end to end on the simulator, and the real programs against a real server
├── docs/                                                                                                the API, its OpenAPI contract, the guide to running the server and the data of the two pictures
├── deploy/                                                                                              the systemd units and the helpers of the service
├── server.cfg.example                                                                                   the settings file with every key explained
├── tools/                                                                                               CI and README checks, OpenAPI, the script panel and the picture tools
├── images/                                                                                              banner and the Architecture and Repository Structure pictures
├── .github/                                                                                             CI and release workflows, issue and pull-request templates
├── build.sh build.bat                                                                                   build the release binary in a live panel
├── run.sh run.bat                                                                                       start the server (builds first if needed)
├── eh3d.project.json                                                                                    manifest: version, role, maturity and build command
├── Cargo.toml Cargo.lock                                                                                the Rust package, its dependencies and the libraries of the two programs
├── rust-toolchain.toml                                                                                  the pinned Rust toolchain
├── CHANGELOG.md                                                                                         what changed in each version
├── SECURITY.md SUPPORT.md                                                                               how to report a vulnerability and where to ask
└── CONTRIBUTING.md CODE_OF_CONDUCT.md LICENSE                                                           how to contribute, the code of conduct and the licence
```

</details>

## 🗺️ Roadmap & Known limits

**Known limits today**

* Nothing has run on a real machine through the server: the jobs have only run against the simulator, and the link to EH3D-NODE-BUNGARD has not been reached for real.
* The server does not terminate TLS; put HTTPS in front before anything outside reaches it. It has had no independent review.
* Of the clients besides the programs, EH3D-STUDIO and the Android app exist; the iOS app and the touch panels are in development. None has been tried against a real machine.
* It needs the folders of EH3D-DRILLPRO and EH3D-ROUTEPRO next to it, because it uses their libraries.
* A job that was running when the server stopped is marked failed and does not resume.
* No application uses the common services yet (project store, catalogs, generic queue, single login): they are described and tested on a computer, not tried with a real client or a real machine.

**Next**

* Run a whole job on a real machine through the server and the node.
* HTTPS in the server itself.
* Use the node's lamps and its buffer to finish a held job when the server goes away.
* Build the first client besides the programs.

## 🌍 Languages

README and texts exist in English, Spanish, French, Italian, German, Chinese, Japanese and European Portuguese.

## 🔗 Related Projects

* [EH3D-DRILLPRO](https://github.com/JuanenRac/EH3D-DRILLPRO): the drilling program; its library plans and runs the drilling jobs
* [EH3D-ROUTEPRO](https://github.com/JuanenRac/EH3D-ROUTEPRO): the routing program; its library plans the routing jobs
* [EH3D-NODE-BUNGARD](https://github.com/JuanenRac/EH3D-NODE-BUNGARD): the node in the machine's box that the server talks to
* [EH3D-COMMON](https://github.com/JuanenRac/EH3D-COMMON): the common parts of the family

## 📚 Documentation

* [The API](docs/API.md): every request, the job and the view a client draws, the states and the websocket.
* [The routes](docs/openapi.yaml): the OpenAPI contract of every route (role, scope, schemas, examples and error codes), with its table in [docs/ROUTES.md](docs/ROUTES.md).
* [The settings contract](docs/CLIENT_SYNC.md): every key of `server.cfg` with its range, default, how it is changed and its texts in eight languages (`docs/settings-contract.json`, served by `GET /api/v1/settings/contract`), and how Studio and the apps keep in step with it. `GET /api/v1/settings/values` is its light, read-only view for any login (a few KB, with an `ETag`, no secret, text or path), for the screens of the machines.
* [The common services](docs/SERVICES.md): the project store, the shared catalogs, the machine plugins with the queue and the events, and the single login, each with its own page ([PROJECT_STORE.md](docs/PROJECT_STORE.md), [CATALOGS.md](docs/CATALOGS.md), [MACHINE_PLUGINS.md](docs/MACHINE_PLUGINS.md), [AUTH.md](docs/AUTH.md)).
* [The design run, the audit and the security switches](docs/DESIGN_RUN.md): running the installed design program on a board of a project, with the report kept as a file of the project, and what the administrator reads and changes while the server runs ([AUTH.md](docs/AUTH.md)).
* [Running the server](docs/DEPLOY.md): the build, the first start, the service on the CM5 and the safety of the deployment.
* [Changelog](CHANGELOG.md)

## 🤝 Contributing & Community

* Before a pull request run `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` and `python -I tools/ci_validate.py`: all must pass. See [CONTRIBUTING.md](CONTRIBUTING.md) and the [code of conduct](CODE_OF_CONDUCT.md).
* The README exists in eight languages: a change to the text is made in all eight files, and the two pictures are drawn from `docs/architecture.json` and `docs/structure.json` by `tools/make_architecture.py` and `tools/make_structure.py`.
* A change to a route of the API needs its entry in `docs/API.md`, a test through the real router and, for a request that changes something, the role that may do it. It also needs its operation in the OpenAPI document: run `python tools/make_openapi.py`, which writes `docs/openapi.yaml`, `docs/openapi.json` and `docs/ROUTES.md`.
* Report a vulnerability privately: [SECURITY.md](SECURITY.md). Questions, ideas and reports: electrohobby3d@gmail.com ([SUPPORT.md](SUPPORT.md)).

## 👤 AUTHOR

**JuanenRac (Electro Hobby 3D)** · electrohobby3d@gmail.com

## 📜 LICENSE

Software: GPL-3.0-or-later. See [LICENSE](LICENSE). Hardware designs of the suite use CERN OHL-S.
