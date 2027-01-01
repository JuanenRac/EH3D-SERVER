// =============================================================================
// EH3D-SERVER - src/config.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The server's own settings: one small text file of `key = value` lines, as the machine file of the programs. Every key is optional, an
//! unknown key or a value out of range is an error (nothing is silently replaced by a default).

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use serde::Serialize;

/// The settings. It is `Serialize` so that `settings::values` can show the value in force of every key (the field names are the keys of `server.cfg`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ServerConfig {
    /// Where the server listens. The default is this computer only (`127.0.0.1`); a server that nodes or other computers must reach needs `listen = 0.0.0.0:18200` or the
    /// switch `network_open`. The default port, 18200, is the EH3D server's own (ARMOR and HYDRA-UMC use others on the same machine).
    pub listen: SocketAddr,
    /// Opens the server to the network: when `listen` is an address of this computer only, the server listens on every address of the computer (same port) instead. It is a
    /// switch of the security page (`PUT /api/v1/auth/policy`) that is read when the server starts. Off by default.
    pub network_open: bool,
    /// Whether the helper that updates the services may install a release that has no signature when its hash is right. Off by default: a signature is required. It is a
    /// switch of the security page (`PUT /api/v1/auth/policy`) and the server passes it to the helper with each request to apply an update.
    pub update_allow_unsigned: bool,
    /// Whether an administrator may upload the files of a release from Studio, for the helper to install them with no network. Off by default. A switch of the security
    /// page that takes effect at once; an uploaded release is installed only when it is signed, whatever `update_allow_unsigned` says.
    pub update_allow_upload: bool,
    /// The most megabytes of the package of an uploaded release (1 to 256).
    pub update_upload_max_mb: u64,
    /// Whether the server speaks the urgent notices of a printer with a voice engine of this computer (`GET /api/v1/printers/{id}/access/voice`). Off by default. A switch
    /// of the security page that takes effect at once; it needs `voice_program` as well.
    pub voice_engine: bool,
    /// The explicit path of the program that turns a text into speech (a WAV on its standard output, the text on its standard input). Empty: no voice. Never looked up in the search path.
    pub voice_program: Option<PathBuf>,
    /// The arguments of `voice_program`, separated by spaces; `{lang}` is replaced by the language of the notice in lower case (`en`, `pt-pt`). No shell reads them.
    pub voice_args: String,
    /// The longest a run of the voice program may take, in seconds (1 to 60); past it the program is stopped.
    pub voice_timeout_s: u64,
    /// Whether the server offers the Android app that an administrator installed from an upload to the phones that are signed in. Off by default. A switch of the
    /// security page that takes effect at once. The phone installs nothing unless its user accepts.
    pub app_update_offer: bool,
    /// The folder where the update helper leaves the published Android app (the APK and `app.json`); the server only reads it. Empty: no app is offered.
    pub app_update_dir: PathBuf,
    /// Whether the logins survive the restart that an update of the server makes (the logins are kept in memory unless `persist_sessions` is on, so the update would log
    /// everybody out and the pages could not follow it to the end). Off by default. It is a switch of the security page (`PUT /api/v1/auth/policy`); `persist_sessions`
    /// keeps its own, wider meaning and is not changed by it.
    pub update_keep_logins: bool,
    /// How long, in seconds, the logins kept for an update stay good: they are used only by a server that starts within this time of the request to update (30 to 900).
    pub update_keep_logins_s: u64,
    /// Whether the server announces itself on the local network (mDNS, `_eh3d._tcp`) so that the programs can find it. Off by default. It is a switch of the security page
    /// (`PUT /api/v1/auth/policy`) and takes effect at once. Only HTTPS is announced: with no `tls_cert_file` or with `mdns_https_port = 0` nothing is.
    pub mdns_announce: bool,
    /// The port of the HTTPS proxy in front of the server, the one that is announced (443; 0: nothing is announced).
    pub mdns_https_port: u16,
    /// The name of the instance in the announcement (empty: `EH3D Server` and the name of the computer).
    pub mdns_name: String,
    /// Whether the routes of Moonraker and OctoPrint at the root of the address answer (for the machines that have a key for them, `POST /api/v1/work/machines/:id/compat/key`).
    /// Off by default. It is a switch of the security page and takes effect at once.
    pub compat_api: bool,
    /// Whether the routes of Moonraker and OctoPrint that WRITE (start, pause and cancel a print, upload a file to the queue) answer, for a machine whose key was made with
    /// `write: true`. Off by default, and it only matters while `compat_api` is on. It is a switch of the security page and takes effect at once.
    pub compat_write: bool,
    /// Whether the server may slice a mesh into G-code (`POST /api/v1/slice`). Off by default. It is a switch of the security page and takes effect at once.
    pub slice_enabled: bool,
    /// Whether the server reaches a real Bambu Lab printer over the LAN (MQTT over TLS on `bambu_lan_port`, the certificate of the printer pinned by its fingerprint). Off by
    /// default: with it off, only the simulated printer (`host` is `sim`) is served. It is a switch of the security page and takes effect at once.
    pub bambu_lan_enabled: bool,
    /// Whether orders leave for a 3D printer behind Klipper (Moonraker) or OctoPrint. On by default. Off: its state is still read and nothing is sent to it but the
    /// emergency stop. It is a switch of the security page and takes effect at once.
    pub printer3d_lan_enabled: bool,
    /// The port of the MQTT broker of a Bambu Lab printer in LAN mode (1 to 65535).
    pub bambu_lan_port: u16,
    /// How long, in seconds, the connection to a Bambu Lab printer and each of its answers may take (1 to 60).
    pub bambu_lan_timeout_s: u64,
    /// Whether the machines of the plugin `bambu` may list the `.3mf` files on the storage of their printer and read one (nothing is uploaded, deleted, renamed or
    /// started). Off by default: with it off those routes answer 409. It is a switch of the security page and takes effect at once.
    pub bambu_allow_files_read: bool,
    /// The port of the FTP over TLS of a Bambu Lab printer in LAN mode (1 to 65535).
    pub bambu_files_port: u16,
    /// The largest file of a printer that is read, in megabytes (1 to 512): a longer one is refused, never cut. A client can only lower it.
    pub bambu_files_max_mb: u64,
    /// The most time, in seconds, that the whole list or the whole read of a file may take (5 to 600); each wait also has `bambu_lan_timeout_s`.
    pub bambu_files_timeout_s: u64,
    /// Whether the server keeps a list of 3D printers, reads their state (never anything else) and shows it (`/api/v1/printers`). Off by default: with it off the routes
    /// answer 501 and the server opens no connection to any printer. A Bambu Lab printer on the LAN also needs `bambu_lan_enabled`. Read when the server starts.
    pub printers_enabled: bool,
    /// The most printers the list takes (1 to 64).
    pub printers_max: u32,
    /// Every how many seconds the state of each printer is read (1 to 3600).
    pub printer_poll_s: u64,
    /// How old what a printer said may be and still be shown as current, in seconds (5 to 3600); never less than two polls.
    pub printer_stale_s: u64,
    /// How many seconds a connection to a Moonraker printer and each of its answers may take (1 to 30); a Bambu printer uses `bambu_lan_timeout_s`.
    pub printer_timeout_s: u64,
    /// Whether the machines of the plugin `bambu` may read the state of a Bambu Lab printer (never write to it). Off by default: with it off the route of the state of such a
    /// machine answers 409 and nothing is read. It is a switch of the security page and takes effect at once; each machine also has its own `enabled`.
    pub bambu_read_enabled: bool,
    /// Whether the real link of a `bambu` machine whose entry in the private file pins no certificate remembers the one the printer shows the first time and requires it
    /// from then on; another one is refused until an administrator forgets it. Off by default: with it off such an entry is refused (or takes any certificate when it says
    /// `"certificate": "unchecked"`). A switch of the security page that takes effect at once.
    pub bambu_remember_certificate: bool,
    /// Whether the list of the printers (`GET /api/v1/printers`) also shows the machines of the plugins that are printers, read only. Off by default; a switch of the
    /// security page that takes effect at once.
    pub printers_machines_view: bool,
    /// The least seconds between two readings of the source of a machine of the plugin `bambu` (1 to 3600). A machine can ask for more, never for less.
    pub bambu_read_min_interval_s: u64,
    /// The largest message of the report of a printer that is read, in kilobytes (1 to 1024). A machine can ask for less, never for more, and a client can only lower it.
    pub bambu_read_max_message_kb: u64,
    /// The general switch of the orders a machine of the plugin `bambu` may send (light, fan, temperatures, hold and stop). Off by default; each group has its own switch too.
    pub bambu_write_enabled: bool,
    /// Whether those machines may switch the chamber light and set the part cooling fan. Off by default.
    pub bambu_write_light_fan_enabled: bool,
    /// Whether those machines may set the target of the nozzle and of the bed, under the ceilings below and switched off by itself. Off by default.
    pub bambu_write_temperature_enabled: bool,
    /// Whether those machines may hold and stop a print (never start one). Off by default.
    pub bambu_write_print_enabled: bool,
    /// Whether a phone may send a program file to a CNC machine, always held (`src/phone_files.rs`). Off by default.
    pub phone_files_cnc_enabled: bool,
    /// The same for a laser machine. Off by default.
    pub phone_files_laser_enabled: bool,
    /// The hottest the nozzle may be asked by those machines, in degrees (1 to 300). A machine can ask for less, never for more.
    pub bambu_write_nozzle_max_c: u64,
    /// The hottest the bed may be asked, in degrees (1 to 100).
    pub bambu_write_bed_max_c: u64,
    /// The longest a heater is left on by one order before the server sets its target back to 0, in seconds (1 to 3600).
    pub bambu_write_heat_max_s: u64,
    /// Whether the server keeps a list of the nodes of the pick-and-place machines (feeders and heads), asks them for their status and shows it (`/api/v1/pnp/nodes`, the
    /// fleet). Off by default: with it off the routes answer 501 and the server opens no connection to any node. Read when the server starts.
    pub pnp_nodes_enabled: bool,
    /// The most nodes the list takes (1 to 200).
    pub pnp_nodes_max: u32,
    /// Every how many seconds the server asks each node for its status (1 to 3600). A node goes to its safe state when it hears nothing for its own `server_lost_ms`, so this must be well below it.
    pub pnp_node_poll_s: u64,
    /// How many seconds a node may be quiet before it counts as silent and not ready (2 to 3600); never less than two polls.
    pub pnp_node_silence_s: u64,
    /// How many seconds a request to a node may take (1 to 30).
    pub pnp_node_timeout_s: u64,
    /// Whether the server passes on to a head node the orders of its paste dispenser, its generic actuators and its check on itself (`/api/v1/pnp/nodes/{id}/…`). Off by
    /// default: with it off nothing is switched on through the server. Read when the server starts.
    pub pnp_head_outputs_enabled: bool,
    /// Whether a job of a pick-and-place machine starts only after the head node of the machine passed its check on itself (switch `pnp_head_check_required`).
    pub pnp_head_check_required: bool,
    /// Whether a login of a phone may switch outputs of a head on, with the password typed again (switch `pnp_head_phone_outputs`).
    pub pnp_head_phone_outputs: bool,
    /// Saving a machine that exists needs `If-Match` with the tag of the version that was read (switch `machine_require_if_match`).
    pub machine_require_if_match: bool,
    /// Whether the server reads the version of the firmware of the nodes and tells which need a look (`/api/v1/nodes/versions`). Off by default; read only: the server never
    /// updates a node. Read when the server starts.
    pub node_versions_enabled: bool,
    /// The version expected of the feeder nodes (`0.1.8`); empty: they are shown and not judged.
    pub node_version_feeder: String,
    /// The same for the head nodes of the pick-and-place machines.
    pub node_version_head: String,
    /// The same for the node of the drill head.
    pub node_version_drill_head: String,
    /// The program of the suite that slices (`phoenix-3dp`), by its full path, for the requests that ask for it. Empty: only the small slicer of the server is used.
    pub slice_phoenix_bin: Option<PathBuf>,
    /// The longest a slice may take, in seconds (1 to 600).
    pub slice_timeout_s: u64,
    /// The biggest mesh a slice takes, in megabytes (1 to 200).
    pub slice_max_mb: u64,
    /// The most layers a slice may make (10 to 20000).
    pub slice_max_layers: u64,
    /// The biggest G-code a slice may give, in megabytes (1 to 200).
    pub slice_max_gcode_mb: u64,
    /// Whether an administrator may change from a client the few settings of `settings_write::WRITABLE` (`PUT /api/v1/settings/values`). On by default; it stays in
    /// the file.
    pub settings_write: bool,
    /// Where users, tokens, machines and jobs are kept.
    pub data_dir: PathBuf,
    /// How long a login lasts, in hours.
    pub session_hours: u32,
    /// The largest job (or file) a request may carry, in megabytes.
    pub max_body_mb: usize,
    /// How many finished jobs are kept in the list.
    pub keep_jobs: usize,
    /// A folder with the pages of EH3D-STUDIO: when it is set the server serves them at `/` (on the same address, so the pages need no
    /// cross-origin permission). Not set: the server answers only the API.
    pub studio_dir: Option<PathBuf>,
    /// The folder where the server and the update helper meet (see `updates`). Not set: the updates are not offered.
    pub updates_dir: Option<PathBuf>,
    /// How long, in seconds, a G-code job waits for the machine to finish its last moves (the controller takes lines ahead of the movement)
    /// before it is marked as failed.
    pub gcode_finish_wait_s: u64,
    /// How long, in seconds, a GRBL machine may take to answer an ordinary line of a G-code job before the job is stopped and marked as failed.
    pub grbl_line_timeout_s: u64,
    /// The same for the homing cycle (`$H`), which answers only when the machine has finished.
    pub grbl_homing_timeout_s: u64,
    /// The same for a jog (`$J=...`).
    pub grbl_jog_timeout_s: u64,
    /// How many lines before the one a stopped G-code job had reached a resumed job starts again: the controller takes lines ahead of the movement, so the last ones sent were not all done.
    pub resume_margin_lines: usize,
    /// How long, in seconds, a GRBL machine that is stopped may take to say that it stands still before the reset goes all the same (the position is then not known).
    pub grbl_stop_wait_s: u64,
    /// A pause of a GRBL machine also stops the spindle and the coolant (the safety door of the firmware, `0x84`), which start again when the
    /// job goes on. Off by default. Not tried on a real machine.
    pub grbl_spindle_stop_on_pause: bool,
    /// A G-code job of a machine said to carry a laser (`tool_head` = `laser`) that the operator paused asks apart before it goes on, because the
    /// resume switches the beam on again. On by default.
    pub grbl_laser_pause_confirm: bool,
    /// The jobs of a laser machine of the plugin `laser` whose settings say `grbl_link = tcp` go to its real GRBL controller over that link, line by line with the
    /// receive buffer of the controller counted, instead of the simulator; every such job starts only with an authorization of its hash. Off by default. Not tried on a
    /// real machine.
    pub laser_grbl_jobs: bool,
    /// A vector job of a laser machine may ask for tabs and a perforation in its cut operations (`tabs`, `tab_width_mm`, `perf_cut_mm`, `perf_gap_mm`). They only take burning
    /// away, but a job that asks for them is refused while this is off, as it always was. Off by default. Not tried on a real machine.
    pub laser_vector_bridges: bool,
    /// A vector job of a laser machine may ask for the width of the beam in its cuts (`kerf_mm`, `kerf_side`) and for a hatch in its engravings (`hatch_spacing_mm` and
    /// the members with it). The program goes through every limit; a job that asks for them is refused while this is off. Off by default. Not tried on a real machine.
    pub laser_vector_shape: bool,
    /// A person may change the power and the speed of a laser job that runs or is held (`POST /work/machines/{id}/laser/adjust`), in percent of what the job was planned with.
    /// Off by default. Not tried on a real machine.
    pub laser_live_adjust: bool,
    /// The most power, in percent of the planned one, a live adjustment may ask for (100 to 200): 100, the default, lets it only lower the power. Whatever this says, the
    /// power never goes over the limit of the machine (`power_limit_pct`).
    pub laser_live_adjust_power_max_pct: u64,
    /// The least speed, in percent of the planned one, a live adjustment may ask for (10 to 100): 100, the default, lets it only raise the speed, because a slower head burns more.
    /// Whatever this says, the speed never goes over the feed limit of the machine (`max_feed_mm_min`).
    pub laser_live_adjust_speed_min_pct: u64,
    /// The height, in mm of the work coordinates, a resumed G-code job goes up to before the spindle starts and before it crosses.
    pub resume_safe_z_mm: u64,
    /// How long, in seconds, a resumed G-code job gives the spindle to reach its speed.
    pub resume_spindle_wait_s: u64,
    /// The most, in mm/min, a resumed G-code job goes down at, back to where the program had the tool.
    pub resume_plunge_feed_mm_min: u64,
    /// How far, in micrometres, each axis may be from where a stopped job left the machine for the job to go on by itself.
    pub resume_position_tolerance_um: u64,
    /// `confirm` and `resume` of a job must name the question they answer (`pause.question`), the default. Off: an answer without it is taken, as
    /// programs from before it send it; one that names another question is refused either way.
    pub answer_needs_question: bool,
    /// Whether a notice is sent to the registered phones through Firebase (`src/push.rs`). Off by default.
    pub push_enabled: bool,
    /// The service account file of the Firebase project of the owner; it stays on this computer.
    pub push_service_account_file: PathBuf,
    /// Whether the state of the server is published on an MQTT broker (`docs/MQTT.md`). Off by default; it never takes an order from it.
    pub mqtt_publish_enabled: bool,
    /// The name or address of the broker; empty, nothing is published.
    pub mqtt_host: String,
    /// The port of the broker.
    pub mqtt_port: u16,
    /// Whether the line to the broker is TLS with its certificate pinned (`mqtt_tls_fingerprint`); off, only a broker of the local network is taken.
    pub mqtt_tls: bool,
    /// The SHA-256 fingerprint of the certificate of the broker.
    pub mqtt_tls_fingerprint: String,
    /// The user of the broker; empty, no user and no password are sent.
    pub mqtt_user: String,
    /// The file that holds the password of that user.
    pub mqtt_password_file: PathBuf,
    /// The first part of every topic; empty means `eh3d`.
    pub mqtt_topic_prefix: String,
    /// Every how many seconds the state is looked at and published.
    pub mqtt_interval_s: u64,
    /// How many wrong passwords in a row, with any names, block an address (the one of the socket) for a while; 0 turns it off.
    pub login_ip_limit: u32,
    /// The addresses of the socket that the limit `login_ip_limit` never blocks, up to 16 (the address of a reverse proxy that is on this computer, or of a station of the workshop). Empty by
    /// default: no address is exempt. A setting of the file only; the limit of each user name still holds.
    pub login_ip_trusted: Vec<std::net::IpAddr>,
    /// Let the link to a 3D printer (Moonraker, OctoPrint) reach an address on the Internet. Off: only private networks, a VPN and this computer. A setting of the
    /// file only, read when the server starts.
    pub printer_public_addresses: bool,
    /// Accept the token of the session in the address (`?token=`) of the camera and of the websocket, as the first versions of the clients sent it. Off: only a ticket.
    pub url_token: bool,
    /// Let a sign-in that asks for it keep its token in a cookie (HttpOnly, SameSite=Strict, `Secure` with TLS) that the browser sends by itself, so that Studio does not keep the token where a script can read it. A request with the cookie also needs the header `X-EH3D-Client` and, when it names an origin, the one of the server. The token in `Authorization` keeps working for every client. Off by default.
    pub auth_remember_cookie: bool,
    /// While the server has no user yet, answer only the connections that come from this very computer (127.0.0.1): the first administrator is made from here. True always applies it. When
    /// the line is not in the file, it applies by itself as soon as the server can be reached from the network (`network_open`, or a `listen` that is not this computer); `local_until_setup = false`
    /// is the explicit way to turn it off there. See `local_until_setup_in_force`.
    pub local_until_setup: bool,
    /// Whether `local_until_setup` was written in the file (true or false): then it is what the file says and nothing is decided from the network switch.
    #[serde(skip)]
    pub local_until_setup_set: bool,
    /// What happens when any thread of the server panics: true stops the machines that are running and exits (the service manager starts the server again); false
    /// only writes the panic to the console and goes on, with the locks recovered.
    pub exit_on_panic: bool,
    /// Take the address of a client from the `X-Forwarded-For` header, but only on a connection that comes from 127.0.0.1 (the reverse proxy on this computer). Off by default:
    /// the address of the socket is the one that counts.
    pub trust_forwarded_for: bool,
    /// Keep the logins in the data folder (only the SHA-256 of each token), so that a restart of the server does not log anybody out.
    pub persist_sessions: bool,
    /// How many days a token of a program lasts when the request that makes it gives no number; 0 is for ever.
    pub token_default_days: u32,
    /// How often, in seconds, the websocket of the events sends a ping.
    pub events_ping_s: u64,
    /// How long, in seconds, a websocket may stay without sending anything (a pong counts) before the server closes it.
    pub events_idle_s: u64,
    /// Write a line for every event of the audit (who did what) to `audit.jsonl` in the data folder, besides the console.
    pub audit_file: bool,
    /// Write a line to the audit for every request refused with 401 or 403 (the method, the path, the address; never the query).
    pub audit_denials: bool,
    /// Write a line at the start and at the end of every job to `eh3d-jobs.log` in the data folder.
    pub job_log: bool,
    /// The size, in kilobytes, at which `audit.jsonl` and `eh3d-jobs.log` are set aside (the job log keeps one older copy, the audit four).
    pub log_max_kb: u64,
    /// Whether the server takes computing tasks at all (`/api/v1/tasks`). The tasks have no effect on any machine.
    pub tasks_enabled: bool,
    /// Whether the engine that exercises the task system (`server.selftest`) is there. Off: only the engines of the design suite are.
    pub tasks_selftest: bool,
    /// How many tasks may be waiting or running, all users together.
    pub max_tasks: usize,
    /// How many finished tasks the list keeps.
    pub keep_tasks: usize,
    /// How many tasks run at the same time.
    pub max_concurrent_tasks: usize,
    /// The longest a task may run, in seconds.
    pub task_timeout_s: u64,
    /// How many tasks one user may have waiting or running.
    pub tasks_per_user: usize,
    /// The largest parameters of a task, in kilobytes.
    pub task_params_kb: usize,
    /// How long, in seconds, a request that carries an idempotency key is remembered.
    pub idempotency_ttl_s: u64,
    /// The most the artifact store holds, in gigabytes (each blob counted once).
    pub artifact_store_gb: u64,
    /// The largest artifact or upload, in megabytes.
    pub max_upload_mb: u64,
    /// How long, in seconds, an upload nobody touches is kept.
    pub upload_ttl_s: u64,
    /// How many uploads one user may have open.
    pub uploads_per_user: usize,
    /// How many days an artifact nothing points to is kept (0: for ever).
    pub artifact_unreferenced_days: u64,
    /// Whether a project or an artifact can be shared with other people at all. Off: only the owner and the administrators see anything.
    pub shares_enabled: bool,
    /// The most places a request may name in the `rack` of a drilling or routing job (`rack.first` and the entries of `rack.slots`): the tool changer of the machines has fourteen.
    pub rack_max_slots: usize,
    /// The largest file of a project of the project store, in megabytes.
    pub project_max_file_mb: u64,
    /// The most a project of the store may hold, in megabytes (every distinct version counted once).
    pub project_max_mb: u64,
    /// The most files one project of the store may have.
    pub project_max_files: usize,
    /// The most projects one application may have in the store.
    pub project_max_projects: usize,
    /// How many versions of a file are kept (0: all of them).
    pub project_versions_kept: usize,
    /// The longest an editing lock of a project lasts without being renewed, in seconds.
    pub project_lock_ttl_s: u64,
    /// A write over an existing file needs `If-Match` (else `428 precondition_required`).
    pub project_require_if_match: bool,
    /// Team mode: every person with access to the store sees and writes the projects of the application, not only their owner and the administrators.
    pub project_shared: bool,
    /// The largest dataset an administrator may upload to a catalog, in megabytes.
    pub catalog_max_mb: u64,
    /// The most items a dataset of a catalog may have.
    pub catalog_max_items: usize,
    /// The most items one page of a catalog answers with.
    pub catalog_page_max: usize,
    /// How many jobs of the generic queue may be waiting, all machines together.
    pub work_queue_max: usize,
    /// How many finished jobs of the generic queue are kept.
    pub work_keep: usize,
    /// Whether a job of the plugins `laser`, `pnp` and `cnc` starts only after a person authorised the hash of what it will do (`POST /api/v1/work/jobs/:id/authorize`) and
    /// the start names the same hash. Off by default: a job starts as it always did. Read when the server starts.
    pub work_require_authorization: bool,
    /// How many clients may listen to the stream of events (`/api/v1/events/stream`) at once.
    pub events_clients_max: usize,
    /// How many events the stream keeps for a client that reconnects with `Last-Event-ID`, and how many a client may fall behind.
    pub events_queue: usize,
    /// How many notifications are kept.
    pub notifications_keep: usize,
    /// Only the applications named in the table of docs/AUTH.md (and `auth_extra_apps`) may log in or have a store.
    pub auth_known_apps_only: bool,
    /// More application names, besides the known ones.
    pub auth_extra_apps: Vec<String>,
    /// How many logins of the applications one person may have open at once (0: no limit); the oldest is closed when a new one comes.
    pub auth_max_sessions: usize,
    /// How many wrong passwords in a row block a name for a while.
    pub auth_max_failures: u32,
    /// The first block after too many wrong passwords, in seconds; it doubles for as long as they go on.
    pub auth_lockout_s: u64,
    /// The longest a login can be renewed in all, in hours counted from the moment it was made.
    pub auth_refresh_max_hours: u64,
    /// The shortest password, in characters.
    pub password_min_len: usize,
    /// How many of the four classes (lower case, upper case, digits, other) a password needs.
    pub password_classes: usize,
    /// A password may not contain the name of the person (names of four characters or more).
    pub password_deny_name: bool,
    /// Whether the server may run the design program (`design_program`) for `POST /api/v1/apps/pcb/jobs`. Off by default: the server executes nothing for a client.
    pub design_run: bool,
    /// The explicit path of the design program (`phoenix`) the server runs when `design_run` is on. It is never looked up in the search path of the system.
    pub design_program: Option<PathBuf>,
    /// The folder of the `.eh3d` project files that `GET /api/v1/folder-projects` lists (the files directly in it; no sub-folder, no link). Empty: no list (off by default).
    /// A setting of the file only; the server reads the folder and never writes in it.
    pub project_folder: Option<PathBuf>,
    /// The longest a run of the design program may take, in seconds; past it the program is stopped and the job fails.
    pub design_timeout_s: u64,
    /// The most the design program may write to its output, in kilobytes; what comes after is dropped.
    pub design_max_output_kb: u64,
    /// How many runs of the design program may go on at the same time; one more is refused with `429 queue_full`.
    pub design_max_parallel: u64,
    /// The certificate (PEM) the reverse proxy in front of the server shows, so that `GET /auth/keys` can tell its SHA-256 fingerprint. The server does not terminate TLS itself.
    pub tls_cert_file: Option<PathBuf>,
    /// Only a login made at a registered station (with its key) is taken to be at Studio or at a panel: any other login of a person is treated as a phone, so it does
    /// not start, confirm or resume a machine that moves. On by default; off, the application a login names is believed, as in the first versions.
    pub auth_start_needs_station: bool,
    /// The longest gap between two beats of the hold-to-run button of a phone, in milliseconds: past it the hold ends and a move it allowed is stopped.
    pub phone_deadman_ms: u64,
    /// The longest a hold-to-run of a phone lasts in all, in seconds, however it beats.
    pub phone_hold_max_s: u64,
    /// How long the password typed in Studio to move a machine by hand lasts without use, in seconds.
    pub motion_unlock_s: u64,
    /// Plain HTTP is answered only for clients on this computer or a private network (10/8, 172.16/12, 192.168/16, link-local, fc00::/7); a client at any other
    /// address has to come through HTTPS (the reverse proxy of docs/DEPLOY.md). On by default.
    pub plain_http_private_only: bool,
    /// The pages of Studio carry a Content-Security-Policy that lets them load only from this server. On by default; the headers against framing and sniffing go
    /// out in any case.
    pub studio_csp: bool,
    /// Whether an administrator may make an encrypted backup of the data folder from a client and restore one (`/api/v1/system/backup` and `restore`). Off by
    /// default: a backup carries every account and every key of the server, under the password of whoever makes it.
    pub backup_enabled: bool,
    /// Whether a token of a program with the administrator's scopes may make users and tokens, set passwords and raise roles, which a person only does after
    /// typing their password again. Off by default.
    pub tokens_manage_accounts: bool,
    /// Whether the heaters of a 3D printer of the plugin `printer3d` that are left hot with no job are switched off. On by default.
    pub printer_idle_heat_off: bool,
    /// How long, in minutes, a heater stays hot with no job and no new order before it is switched off.
    pub printer_idle_heat_off_min: u64,
    /// Whether a job can be scheduled for a time of day: at its time it is put in the queue, held, and its owner is told. Nothing is started. Off by default.
    pub job_schedule_enabled: bool,
    /// How late, in minutes, a scheduled job may still be queued (the server was off, the clock jumped); later it is missed.
    pub job_schedule_grace_min: u64,
    /// Whether a machine may be moved by hand (a CNC jog) or a laser test-fired at all. Off by default: an administrator switches it on.
    pub hand_motion_enabled: bool,
    /// Whether an administrator may send a node a new firmware from the server. Off by default.
    pub node_update_enabled: bool,
    /// Whether the branches of manufacture of the `.eh3d` files of the store may be read and written, a package for a factory made and the results of a lot imported
    /// (`/api/v1/apps/:app/projects/:id/fabrication`). Off by default.
    pub fabrication_enabled: bool,
    /// The largest backup that can be uploaded to be restored, in megabytes.
    pub backup_restore_max_mb: u64,
    /// The share of the disk of the data folder in use, in per cent, from which the health of the system warns.
    pub health_disk_warn_pct: u64,
    /// The temperature of the computer, in degrees Celsius, from which the health of the system warns.
    pub health_temp_warn_c: u64,
    /// How many of the last lines of the audit the support bundle summarises (0: none).
    pub support_bundle_log_lines: u64,
}

impl ServerConfig {
    /// Whether the server answers only its own computer while it has no user: `local_until_setup` when it is on, otherwise (the line is not in the file) whenever the server can be reached from
    /// the network, that is when `network_open` is on or `listen` names an address that is not this computer. An explicit `local_until_setup = false` turns it off.
    pub fn local_until_setup_in_force(&self, network_open: bool) -> bool {
        self.local_until_setup
            || (!self.local_until_setup_set && (network_open || !self.listen.ip().is_loopback()))
    }

    /// The address the server binds: `listen`, or the same port on every address of the computer when `network_open` is on and `listen` is an address of this computer only. An
    /// address that `listen` names on purpose (a network address) is never narrowed.
    pub fn bind_address(&self, network_open: bool) -> SocketAddr {
        if !network_open || !self.listen.ip().is_loopback() {
            return self.listen;
        }
        let any: std::net::IpAddr = match self.listen {
            SocketAddr::V4(_) => std::net::Ipv4Addr::UNSPECIFIED.into(),
            SocketAddr::V6(_) => std::net::Ipv6Addr::UNSPECIFIED.into(),
        };
        SocketAddr::new(any, self.listen.port())
    }

    /// The times a GRBL controller waits, by the kind of line.
    pub fn grbl_timeouts(&self) -> eh3d_controller::grbl::Timeouts {
        use std::time::Duration;
        eh3d_controller::grbl::Timeouts {
            line: Duration::from_secs(self.grbl_line_timeout_s),
            homing: Duration::from_secs(self.grbl_homing_timeout_s),
            jog: Duration::from_secs(self.grbl_jog_timeout_s),
        }
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            listen: "127.0.0.1:18200".parse().expect("a valid default address"),
            network_open: false,
            update_allow_unsigned: false,
            update_allow_upload: false,
            update_upload_max_mb: 64,
            voice_engine: false,
            voice_program: None,
            voice_args: String::new(),
            voice_timeout_s: 15,
            app_update_offer: false,
            app_update_dir: PathBuf::from("/opt/eh3d-android"),
            update_keep_logins: false,
            update_keep_logins_s: 300,
            mdns_announce: false,
            mdns_https_port: 443,
            mdns_name: String::new(),
            compat_api: false,
            compat_write: false,
            slice_enabled: false,
            bambu_lan_enabled: false,
            printer3d_lan_enabled: true,
            bambu_lan_port: 8883,
            bambu_lan_timeout_s: 5,
            bambu_allow_files_read: false,
            bambu_files_port: 990,
            bambu_files_max_mb: 100,
            bambu_files_timeout_s: 120,
            printers_enabled: false,
            printers_max: 8,
            printer_poll_s: 5,
            printer_stale_s: 90,
            printer_timeout_s: 5,
            bambu_read_enabled: false,
            bambu_remember_certificate: false,
            printers_machines_view: false,
            bambu_read_min_interval_s: 5,
            bambu_read_max_message_kb: 256,
            bambu_write_enabled: false,
            bambu_write_light_fan_enabled: false,
            bambu_write_temperature_enabled: false,
            bambu_write_print_enabled: false,
            phone_files_cnc_enabled: false,
            phone_files_laser_enabled: false,
            bambu_write_nozzle_max_c: 300,
            bambu_write_bed_max_c: 100,
            bambu_write_heat_max_s: 1800,
            pnp_nodes_enabled: false,
            pnp_nodes_max: 32,
            pnp_node_poll_s: 1,
            pnp_node_silence_s: 20,
            pnp_node_timeout_s: 3,
            pnp_head_outputs_enabled: false,
            pnp_head_check_required: false,
            pnp_head_phone_outputs: false,
            machine_require_if_match: true,
            node_versions_enabled: false,
            node_version_feeder: String::new(),
            node_version_head: String::new(),
            node_version_drill_head: String::new(),
            slice_phoenix_bin: None,
            slice_timeout_s: 60,
            slice_max_mb: 20,
            slice_max_layers: 2_000,
            slice_max_gcode_mb: 32,
            settings_write: true,
            data_dir: PathBuf::from("data"),
            session_hours: 12,
            max_body_mb: 8,
            keep_jobs: 200,
            studio_dir: None,
            updates_dir: None,
            gcode_finish_wait_s: 900,
            grbl_line_timeout_s: 5,
            grbl_homing_timeout_s: 120,
            grbl_jog_timeout_s: 60,
            resume_margin_lines: 16,
            grbl_stop_wait_s: 3,
            grbl_spindle_stop_on_pause: false,
            grbl_laser_pause_confirm: true,
            laser_grbl_jobs: false,
            laser_vector_bridges: false,
            laser_vector_shape: false,
            laser_live_adjust: false,
            laser_live_adjust_power_max_pct: 100,
            laser_live_adjust_speed_min_pct: 100,
            resume_safe_z_mm: 5,
            resume_spindle_wait_s: 3,
            resume_plunge_feed_mm_min: 100,
            resume_position_tolerance_um: 50,
            answer_needs_question: true,
            push_enabled: false,
            push_service_account_file: PathBuf::from("push-service-account.json"),
            mqtt_publish_enabled: false,
            mqtt_host: String::new(),
            mqtt_port: 1883,
            mqtt_tls: false,
            mqtt_tls_fingerprint: String::new(),
            mqtt_user: String::new(),
            mqtt_password_file: PathBuf::from("mqtt-password.txt"),
            mqtt_topic_prefix: String::new(),
            mqtt_interval_s: 10,
            login_ip_limit: 10,
            login_ip_trusted: Vec::new(),
            printer_public_addresses: false,
            url_token: false,
            auth_remember_cookie: false,
            local_until_setup: false,
            local_until_setup_set: false,
            exit_on_panic: true,
            trust_forwarded_for: false,
            persist_sessions: false,
            token_default_days: 90,
            events_ping_s: 30,
            events_idle_s: 90,
            audit_file: true,
            audit_denials: true,
            job_log: true,
            log_max_kb: 1024,
            tasks_enabled: true,
            tasks_selftest: false,
            max_tasks: 100,
            keep_tasks: 200,
            max_concurrent_tasks: 2,
            task_timeout_s: 600,
            tasks_per_user: 10,
            task_params_kb: 64,
            idempotency_ttl_s: 86_400,
            artifact_store_gb: 4,
            max_upload_mb: 512,
            upload_ttl_s: 86_400,
            uploads_per_user: 4,
            artifact_unreferenced_days: 30,
            shares_enabled: true,
            rack_max_slots: 14,
            project_max_file_mb: 64,
            project_max_mb: 512,
            project_max_files: 2000,
            project_max_projects: 1000,
            project_versions_kept: 50,
            project_lock_ttl_s: 300,
            project_require_if_match: true,
            project_shared: false,
            catalog_max_mb: 16,
            catalog_max_items: 100_000,
            catalog_page_max: 200,
            work_queue_max: 200,
            work_keep: 500,
            work_require_authorization: false,
            events_clients_max: 32,
            events_queue: 256,
            notifications_keep: 200,
            auth_known_apps_only: true,
            auth_extra_apps: Vec::new(),
            auth_max_sessions: 20,
            auth_max_failures: 5,
            auth_lockout_s: 30,
            auth_refresh_max_hours: 168,
            password_min_len: 8,
            password_classes: 1,
            password_deny_name: true,
            design_run: false,
            design_program: None,
            project_folder: None,
            design_timeout_s: 120,
            design_max_output_kb: 4096,
            design_max_parallel: 1,
            tls_cert_file: None,
            auth_start_needs_station: true,
            phone_deadman_ms: 500,
            phone_hold_max_s: 60,
            motion_unlock_s: 300,
            plain_http_private_only: true,
            studio_csp: true,
            backup_enabled: false,
            tokens_manage_accounts: false,
            printer_idle_heat_off: true,
            printer_idle_heat_off_min: 30,
            job_schedule_enabled: false,
            job_schedule_grace_min: 5,
            hand_motion_enabled: false,
            node_update_enabled: false,
            fabrication_enabled: false,
            backup_restore_max_mb: 4096,
            health_disk_warn_pct: 90,
            health_temp_warn_c: 80,
            support_bundle_log_lines: 200,
        }
    }
}

/// The least seconds between two readings of a Bambu printer that the server ever takes, whatever the file or a client says.
pub const BAMBU_READ_FLOOR_S: u64 = 5;

fn number(key: &str, value: &str, low: u64, high: u64) -> Result<u64, String> {
    let n: u64 = value
        .parse()
        .map_err(|_| format!("{key} must be a whole number, not '{value}'"))?;
    if n < low || n > high {
        return Err(format!("{key} must be from {low} to {high}"));
    }
    Ok(n)
}

fn flag(key: &str, value: &str) -> Result<bool, String> {
    match value.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Ok(true),
        "false" | "no" | "off" | "0" => Ok(false),
        _ => Err(format!("{key} must be true or false, not '{value}'")),
    }
}

pub fn parse(text: &str) -> Result<ServerConfig, String> {
    let mut c = ServerConfig::default();
    // an editor of Windows may save the file with a byte order mark; it is not part of the first key
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("line {}: expected key = value", n + 1));
        };
        let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
        let at = |e: String| format!("line {}: {e}", n + 1);
        match key.as_str() {
            "listen" => {
                c.listen = value.parse().map_err(|_| {
                    at(format!(
                        "listen must be an address like 127.0.0.1:18200, not '{value}'"
                    ))
                })?
            }
            "data_dir" => {
                if value.is_empty() {
                    return Err(at("data_dir must not be empty".into()));
                }
                c.data_dir = PathBuf::from(value);
            }
            "session_hours" => c.session_hours = number(&key, value, 1, 720).map_err(at)? as u32,
            "max_body_mb" => c.max_body_mb = number(&key, value, 1, 256).map_err(at)? as usize,
            "keep_jobs" => c.keep_jobs = number(&key, value, 10, 100_000).map_err(at)? as usize,
            "studio_dir" => {
                c.studio_dir = if value.is_empty() {
                    None
                } else {
                    Some(PathBuf::from(value))
                }
            }
            "updates_dir" => {
                c.updates_dir = if value.is_empty() {
                    None
                } else {
                    Some(PathBuf::from(value))
                }
            }
            "gcode_finish_wait_s" => {
                c.gcode_finish_wait_s = number(&key, value, 1, 86_400).map_err(at)?
            }
            "grbl_line_timeout_s" => {
                c.grbl_line_timeout_s = number(&key, value, 1, 3_600).map_err(at)?
            }
            "grbl_homing_timeout_s" => {
                c.grbl_homing_timeout_s = number(&key, value, 1, 3_600).map_err(at)?
            }
            "grbl_jog_timeout_s" => {
                c.grbl_jog_timeout_s = number(&key, value, 1, 3_600).map_err(at)?
            }
            "local_until_setup" => {
                c.local_until_setup_set = true;
                c.local_until_setup = match value.to_ascii_lowercase().as_str() {
                    "true" | "yes" | "on" | "1" => true,
                    "false" | "no" | "off" | "0" => false,
                    _ => {
                        return Err(at(format!(
                            "local_until_setup must be true or false, not '{value}'"
                        )))
                    }
                }
            }
            "url_token" => {
                c.url_token = match value.to_ascii_lowercase().as_str() {
                    "true" | "yes" | "on" | "1" => true,
                    "false" | "no" | "off" | "0" => false,
                    _ => {
                        return Err(at(format!(
                            "url_token must be true or false, not '{value}'"
                        )))
                    }
                }
            }
            "auth_remember_cookie" => c.auth_remember_cookie = flag(&key, value).map_err(at)?,
            "login_ip_limit" => {
                c.login_ip_limit = number(&key, value, 0, 1_000).map_err(at)? as u32
            }
            "printer_public_addresses" => {
                c.printer_public_addresses = flag(&key, value).map_err(at)?
            }
            "login_ip_trusted" => {
                let mut list = Vec::new();
                for item in value.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    let address = item.parse::<std::net::IpAddr>().map_err(|_| {
                        at("login_ip_trusted is a list of IP addresses separated by commas".into())
                    })?;
                    if !list.contains(&address) {
                        list.push(address);
                    }
                }
                if list.len() > 16 {
                    return Err(at("login_ip_trusted holds up to 16 addresses".into()));
                }
                c.login_ip_trusted = list;
            }
            "grbl_stop_wait_s" => c.grbl_stop_wait_s = number(&key, value, 1, 60).map_err(at)?,
            "grbl_spindle_stop_on_pause" => {
                c.grbl_spindle_stop_on_pause = flag(&key, value).map_err(at)?
            }
            "grbl_laser_pause_confirm" => {
                c.grbl_laser_pause_confirm = flag(&key, value).map_err(at)?
            }
            "laser_grbl_jobs" => c.laser_grbl_jobs = flag(&key, value).map_err(at)?,
            "laser_vector_bridges" => c.laser_vector_bridges = flag(&key, value).map_err(at)?,
            "laser_vector_shape" => c.laser_vector_shape = flag(&key, value).map_err(at)?,
            "laser_live_adjust" => c.laser_live_adjust = flag(&key, value).map_err(at)?,
            "laser_live_adjust_power_max_pct" => {
                c.laser_live_adjust_power_max_pct = number(&key, value, 100, 200).map_err(at)?
            }
            "laser_live_adjust_speed_min_pct" => {
                c.laser_live_adjust_speed_min_pct = number(&key, value, 10, 100).map_err(at)?
            }
            "resume_safe_z_mm" => c.resume_safe_z_mm = number(&key, value, 0, 500).map_err(at)?,
            "resume_spindle_wait_s" => {
                c.resume_spindle_wait_s = number(&key, value, 0, 120).map_err(at)?
            }
            "resume_plunge_feed_mm_min" => {
                c.resume_plunge_feed_mm_min = number(&key, value, 1, 100_000).map_err(at)?
            }
            "resume_position_tolerance_um" => {
                c.resume_position_tolerance_um = number(&key, value, 1, 10_000).map_err(at)?
            }
            "resume_margin_lines" => {
                c.resume_margin_lines = number(&key, value, 0, 1_000).map_err(at)? as usize
            }
            "answer_needs_question" => c.answer_needs_question = flag(&key, value).map_err(at)?,
            "push_enabled" => c.push_enabled = flag(&key, value).map_err(at)?,
            "settings_write" => c.settings_write = flag(&key, value).map_err(at)?,
            "push_service_account_file" => c.push_service_account_file = PathBuf::from(value),
            "exit_on_panic" => c.exit_on_panic = flag(&key, value).map_err(at)?,
            "trust_forwarded_for" => c.trust_forwarded_for = flag(&key, value).map_err(at)?,
            "persist_sessions" => c.persist_sessions = flag(&key, value).map_err(at)?,
            "mqtt_publish_enabled" => c.mqtt_publish_enabled = flag(&key, value).map_err(at)?,
            "mqtt_host" => {
                if value.chars().count() > 253
                    || value.chars().any(|c| c.is_whitespace() || c.is_control())
                {
                    return Err(at("mqtt_host must be a name or an address".into()));
                }
                c.mqtt_host = value.to_string();
            }
            "mqtt_port" => c.mqtt_port = number(&key, value, 1, 65_535).map_err(at)? as u16,
            "mqtt_tls" => c.mqtt_tls = flag(&key, value).map_err(at)?,
            "mqtt_tls_fingerprint" => {
                if value.chars().count() > 95
                    || (!value.is_empty() && crate::bambu::normalize_fingerprint(value).is_none())
                {
                    return Err(at(
                        "mqtt_tls_fingerprint must be the 64 hexadecimal digits of the SHA-256 of the certificate".into(),
                    ));
                }
                c.mqtt_tls_fingerprint = value.to_string();
            }
            "mqtt_user" => {
                if value.chars().count() > 128 || value.chars().any(char::is_control) {
                    return Err(at("mqtt_user must be at most 128 characters".into()));
                }
                c.mqtt_user = value.to_string();
            }
            "mqtt_password_file" => c.mqtt_password_file = PathBuf::from(value),
            "mqtt_topic_prefix" => {
                if value.chars().count() > 64
                    || (!value.is_empty() && !crate::mqtt_publish::prefix_ok(value))
                {
                    return Err(at(
                        "mqtt_topic_prefix is letters, digits, - and _, in parts joined by /"
                            .into(),
                    ));
                }
                c.mqtt_topic_prefix = value.to_string();
            }
            "mqtt_interval_s" => c.mqtt_interval_s = number(&key, value, 2, 3_600).map_err(at)?,
            "audit_file" => c.audit_file = flag(&key, value).map_err(at)?,
            "audit_denials" => c.audit_denials = flag(&key, value).map_err(at)?,
            "job_log" => c.job_log = flag(&key, value).map_err(at)?,
            "token_default_days" => {
                c.token_default_days = number(&key, value, 0, 3_650).map_err(at)? as u32
            }
            "events_ping_s" => c.events_ping_s = number(&key, value, 1, 3_600).map_err(at)?,
            "events_idle_s" => c.events_idle_s = number(&key, value, 2, 86_400).map_err(at)?,
            "log_max_kb" => c.log_max_kb = number(&key, value, 16, 1_048_576).map_err(at)?,
            "tasks_enabled" => c.tasks_enabled = flag(&key, value).map_err(at)?,
            "tasks_selftest" => c.tasks_selftest = flag(&key, value).map_err(at)?,
            "max_tasks" => c.max_tasks = number(&key, value, 1, 100_000).map_err(at)? as usize,
            "keep_tasks" => c.keep_tasks = number(&key, value, 0, 100_000).map_err(at)? as usize,
            "max_concurrent_tasks" => {
                c.max_concurrent_tasks = number(&key, value, 1, 64).map_err(at)? as usize
            }
            "task_timeout_s" => c.task_timeout_s = number(&key, value, 1, 604_800).map_err(at)?,
            "tasks_per_user" => {
                c.tasks_per_user = number(&key, value, 1, 10_000).map_err(at)? as usize
            }
            "task_params_kb" => {
                c.task_params_kb = number(&key, value, 1, 65_536).map_err(at)? as usize
            }
            "idempotency_ttl_s" => {
                c.idempotency_ttl_s = number(&key, value, 60, 2_592_000).map_err(at)?
            }
            "artifact_store_gb" => {
                c.artifact_store_gb = number(&key, value, 1, 100_000).map_err(at)?
            }
            "max_upload_mb" => c.max_upload_mb = number(&key, value, 1, 65_536).map_err(at)?,
            "upload_ttl_s" => c.upload_ttl_s = number(&key, value, 60, 2_592_000).map_err(at)?,
            "uploads_per_user" => {
                c.uploads_per_user = number(&key, value, 1, 1_000).map_err(at)? as usize
            }
            "shares_enabled" => c.shares_enabled = flag(&key, value).map_err(at)?,
            "rack_max_slots" => c.rack_max_slots = number(&key, value, 1, 14).map_err(at)? as usize,
            "artifact_unreferenced_days" => {
                c.artifact_unreferenced_days = number(&key, value, 0, 36_500).map_err(at)?
            }
            "project_max_file_mb" => {
                c.project_max_file_mb = number(&key, value, 1, 4_096).map_err(at)?
            }
            "project_max_mb" => c.project_max_mb = number(&key, value, 1, 65_536).map_err(at)?,
            "project_max_files" => {
                c.project_max_files = number(&key, value, 1, 100_000).map_err(at)? as usize
            }
            "project_max_projects" => {
                c.project_max_projects = number(&key, value, 1, 1_000_000).map_err(at)? as usize
            }
            "project_versions_kept" => {
                c.project_versions_kept = number(&key, value, 0, 10_000).map_err(at)? as usize
            }
            "project_lock_ttl_s" => {
                c.project_lock_ttl_s = number(&key, value, 10, 86_400).map_err(at)?
            }
            "project_require_if_match" => {
                c.project_require_if_match = flag(&key, value).map_err(at)?
            }
            "project_shared" => c.project_shared = flag(&key, value).map_err(at)?,
            "catalog_max_mb" => c.catalog_max_mb = number(&key, value, 1, 1_024).map_err(at)?,
            "catalog_max_items" => {
                c.catalog_max_items = number(&key, value, 1, 10_000_000).map_err(at)? as usize
            }
            "catalog_page_max" => {
                c.catalog_page_max = number(&key, value, 1, 10_000).map_err(at)? as usize
            }
            "work_queue_max" => {
                c.work_queue_max = number(&key, value, 1, 100_000).map_err(at)? as usize
            }
            "work_require_authorization" => {
                c.work_require_authorization = flag(&key, value).map_err(at)?
            }
            "work_keep" => c.work_keep = number(&key, value, 0, 1_000_000).map_err(at)? as usize,
            "events_clients_max" => {
                c.events_clients_max = number(&key, value, 1, 10_000).map_err(at)? as usize
            }
            "events_queue" => {
                c.events_queue = number(&key, value, 16, 65_536).map_err(at)? as usize
            }
            "notifications_keep" => {
                c.notifications_keep = number(&key, value, 0, 100_000).map_err(at)? as usize
            }
            "auth_known_apps_only" => c.auth_known_apps_only = flag(&key, value).map_err(at)?,
            "auth_extra_apps" => {
                let mut names = Vec::new();
                for part in value.split(',').map(str::trim).filter(|p| !p.is_empty()) {
                    if !crate::apps::valid_app(part) {
                        return Err(at(format!(
                            "auth_extra_apps: '{part}' is not the name of an application (lower case letters, digits and hyphens, up to 32)"
                        )));
                    }
                    names.push(part.to_string());
                }
                c.auth_extra_apps = names;
            }
            "auth_max_sessions" => {
                c.auth_max_sessions = number(&key, value, 0, 10_000).map_err(at)? as usize
            }
            "auth_max_failures" => {
                c.auth_max_failures = number(&key, value, 1, 100).map_err(at)? as u32
            }
            "auth_lockout_s" => c.auth_lockout_s = number(&key, value, 1, 86_400).map_err(at)?,
            "auth_refresh_max_hours" => {
                c.auth_refresh_max_hours = number(&key, value, 1, 8_760).map_err(at)?
            }
            "password_min_len" => {
                c.password_min_len = number(&key, value, 8, 128).map_err(at)? as usize
            }
            "password_classes" => {
                c.password_classes = number(&key, value, 1, 4).map_err(at)? as usize
            }
            "password_deny_name" => c.password_deny_name = flag(&key, value).map_err(at)?,
            "network_open" => c.network_open = flag(&key, value).map_err(at)?,
            "update_allow_unsigned" => c.update_allow_unsigned = flag(&key, value).map_err(at)?,
            "update_allow_upload" => c.update_allow_upload = flag(&key, value).map_err(at)?,
            "app_update_offer" => c.app_update_offer = flag(&key, value).map_err(at)?,
            "app_update_dir" => c.app_update_dir = PathBuf::from(value),
            "update_upload_max_mb" => {
                c.update_upload_max_mb = number(&key, value, 1, 256).map_err(at)?
            }
            "update_keep_logins" => c.update_keep_logins = flag(&key, value).map_err(at)?,
            "mdns_announce" => c.mdns_announce = flag(&key, value).map_err(at)?,
            "mdns_https_port" => {
                c.mdns_https_port = number(&key, value, 0, 65535).map_err(at)? as u16
            }
            "mdns_name" => {
                if value.chars().count() > 63
                    || value.contains('.')
                    || value.chars().any(char::is_control)
                {
                    return Err(at(
                        "mdns_name is a name of up to 63 characters with no dots".into(),
                    ));
                }
                c.mdns_name = value.to_string()
            }
            "compat_api" => c.compat_api = flag(&key, value).map_err(at)?,
            "compat_write" => c.compat_write = flag(&key, value).map_err(at)?,
            "slice_enabled" => c.slice_enabled = flag(&key, value).map_err(at)?,
            "bambu_lan_enabled" => c.bambu_lan_enabled = flag(&key, value).map_err(at)?,
            "printer3d_lan_enabled" => c.printer3d_lan_enabled = flag(&key, value).map_err(at)?,
            "bambu_lan_port" => {
                c.bambu_lan_port = number(&key, value, 1, 65_535).map_err(at)? as u16
            }
            "bambu_lan_timeout_s" => {
                c.bambu_lan_timeout_s = number(&key, value, 1, 60).map_err(at)?
            }
            "bambu_allow_files_read" => c.bambu_allow_files_read = flag(&key, value).map_err(at)?,
            "bambu_files_port" => {
                c.bambu_files_port = number(&key, value, 1, 65_535).map_err(at)? as u16
            }
            "bambu_files_max_mb" => {
                c.bambu_files_max_mb = number(&key, value, 1, 512).map_err(at)?
            }
            "bambu_files_timeout_s" => {
                c.bambu_files_timeout_s = number(&key, value, 5, 600).map_err(at)?
            }
            "printers_enabled" => c.printers_enabled = flag(&key, value).map_err(at)?,
            "printers_max" => c.printers_max = number(&key, value, 1, 64).map_err(at)? as u32,
            "printer_poll_s" => c.printer_poll_s = number(&key, value, 1, 3_600).map_err(at)?,
            "printer_stale_s" => c.printer_stale_s = number(&key, value, 5, 3_600).map_err(at)?,
            "printer_timeout_s" => c.printer_timeout_s = number(&key, value, 1, 30).map_err(at)?,
            "bambu_read_enabled" => c.bambu_read_enabled = flag(&key, value).map_err(at)?,
            "bambu_remember_certificate" => {
                c.bambu_remember_certificate = flag(&key, value).map_err(at)?
            }
            "printers_machines_view" => c.printers_machines_view = flag(&key, value).map_err(at)?,
            "bambu_read_min_interval_s" => {
                // a file from before the floor may say 1 to 4: the server still starts and holds the floor
                let value = match value.parse::<u64>() {
                    Ok(n) if (1..BAMBU_READ_FLOOR_S).contains(&n) => "5",
                    _ => value,
                };
                c.bambu_read_min_interval_s = number(&key, value, 5, 3_600).map_err(at)?
            }
            "bambu_read_max_message_kb" => {
                c.bambu_read_max_message_kb = number(&key, value, 1, 1_024).map_err(at)?
            }
            "bambu_write_enabled" => c.bambu_write_enabled = flag(&key, value).map_err(at)?,
            "bambu_write_light_fan_enabled" => {
                c.bambu_write_light_fan_enabled = flag(&key, value).map_err(at)?
            }
            "bambu_write_temperature_enabled" => {
                c.bambu_write_temperature_enabled = flag(&key, value).map_err(at)?
            }
            "bambu_write_print_enabled" => {
                c.bambu_write_print_enabled = flag(&key, value).map_err(at)?
            }
            "phone_files_cnc_enabled" => {
                c.phone_files_cnc_enabled = flag(&key, value).map_err(at)?
            }
            "phone_files_laser_enabled" => {
                c.phone_files_laser_enabled = flag(&key, value).map_err(at)?
            }
            "bambu_write_nozzle_max_c" => {
                c.bambu_write_nozzle_max_c = number(&key, value, 1, 300).map_err(at)?
            }
            "bambu_write_bed_max_c" => {
                c.bambu_write_bed_max_c = number(&key, value, 1, 100).map_err(at)?
            }
            "bambu_write_heat_max_s" => {
                c.bambu_write_heat_max_s = number(&key, value, 1, 3_600).map_err(at)?
            }
            "pnp_nodes_enabled" => c.pnp_nodes_enabled = flag(&key, value).map_err(at)?,
            "pnp_nodes_max" => c.pnp_nodes_max = number(&key, value, 1, 200).map_err(at)? as u32,
            "pnp_node_poll_s" => c.pnp_node_poll_s = number(&key, value, 1, 3_600).map_err(at)?,
            "pnp_node_silence_s" => {
                c.pnp_node_silence_s = number(&key, value, 2, 3_600).map_err(at)?
            }
            "pnp_head_check_required" => {
                c.pnp_head_check_required = flag(&key, value).map_err(at)?
            }
            "pnp_head_phone_outputs" => c.pnp_head_phone_outputs = flag(&key, value).map_err(at)?,
            "machine_require_if_match" => {
                c.machine_require_if_match = flag(&key, value).map_err(at)?
            }
            "pnp_head_outputs_enabled" => {
                c.pnp_head_outputs_enabled = flag(&key, value).map_err(at)?
            }
            "pnp_node_timeout_s" => {
                c.pnp_node_timeout_s = number(&key, value, 1, 30).map_err(at)?
            }
            "node_versions_enabled" => c.node_versions_enabled = flag(&key, value).map_err(at)?,
            "node_version_feeder" => {
                if !value.is_empty() && crate::node_versions::numbers(value).is_none() {
                    return Err(at(
                        "node_version_feeder is a version like 0.1.8 (one to four numbers), or empty".into(),
                    ));
                }
                c.node_version_feeder = value.to_string()
            }
            "node_version_head" => {
                if !value.is_empty() && crate::node_versions::numbers(value).is_none() {
                    return Err(at(
                        "node_version_head is a version like 0.1.8 (one to four numbers), or empty"
                            .into(),
                    ));
                }
                c.node_version_head = value.to_string()
            }
            "node_version_drill_head" => {
                if !value.is_empty() && crate::node_versions::numbers(value).is_none() {
                    return Err(at(
                        "node_version_drill_head is a version like 0.1.8 (one to four numbers), or empty".into(),
                    ));
                }
                c.node_version_drill_head = value.to_string()
            }
            "slice_phoenix_bin" => {
                c.slice_phoenix_bin = if value.is_empty() {
                    None
                } else {
                    let path = PathBuf::from(value);
                    if !path.is_absolute() {
                        return Err(at(
                            "slice_phoenix_bin must be the full path of the program (it is never looked up in the search path)".into(),
                        ));
                    }
                    Some(path)
                }
            }
            "slice_timeout_s" => c.slice_timeout_s = number(&key, value, 1, 600).map_err(at)?,
            "slice_max_mb" => c.slice_max_mb = number(&key, value, 1, 200).map_err(at)?,
            "slice_max_layers" => {
                c.slice_max_layers = number(&key, value, 10, 20_000).map_err(at)?
            }
            "slice_max_gcode_mb" => {
                c.slice_max_gcode_mb = number(&key, value, 1, 200).map_err(at)?
            }
            "update_keep_logins_s" => {
                c.update_keep_logins_s = number(&key, value, 30, 900).map_err(at)?
            }
            "voice_engine" => c.voice_engine = flag(&key, value).map_err(at)?,
            "voice_program" => {
                c.voice_program = if value.is_empty() {
                    None
                } else {
                    let path = PathBuf::from(value);
                    if !path.is_absolute() {
                        return Err(at(
                            "voice_program must be the full path of the program (it is never looked up in the search path)".into(),
                        ));
                    }
                    Some(path)
                }
            }
            "voice_args" => {
                if value.chars().count() > 200 || value.chars().any(char::is_control) {
                    return Err(at(
                        "voice_args is up to 200 characters with no control characters".into(),
                    ));
                }
                c.voice_args = value.to_string()
            }
            "voice_timeout_s" => c.voice_timeout_s = number(&key, value, 1, 60).map_err(at)?,
            "design_run" => c.design_run = flag(&key, value).map_err(at)?,
            "design_program" => {
                c.design_program = if value.is_empty() {
                    None
                } else {
                    let path = PathBuf::from(value);
                    if !path.is_absolute() {
                        return Err(at(
                            "design_program must be the full path of the program (it is never looked up in the search path)".into(),
                        ));
                    }
                    Some(path)
                }
            }
            "project_folder" => {
                c.project_folder = if value.is_empty() {
                    None
                } else {
                    let path = PathBuf::from(value);
                    if !path.is_absolute() || value.chars().any(char::is_control) {
                        return Err(at(
                            "project_folder must be the full path of a folder, with no control characters".into(),
                        ));
                    }
                    Some(path)
                }
            }
            "design_timeout_s" => c.design_timeout_s = number(&key, value, 1, 3_600).map_err(at)?,
            "design_max_output_kb" => {
                c.design_max_output_kb = number(&key, value, 1, 65_536).map_err(at)?
            }
            "design_max_parallel" => {
                c.design_max_parallel = number(&key, value, 1, 64).map_err(at)?
            }
            "tls_cert_file" => {
                c.tls_cert_file = if value.is_empty() {
                    None
                } else {
                    Some(PathBuf::from(value))
                }
            }
            "auth_start_needs_station" => {
                c.auth_start_needs_station = flag(&key, value).map_err(at)?
            }
            "phone_deadman_ms" => {
                c.phone_deadman_ms = number(&key, value, 100, 2_000).map_err(at)?
            }
            "phone_hold_max_s" => c.phone_hold_max_s = number(&key, value, 5, 600).map_err(at)?,
            "motion_unlock_s" => c.motion_unlock_s = number(&key, value, 30, 1_800).map_err(at)?,
            "plain_http_private_only" => {
                c.plain_http_private_only = flag(&key, value).map_err(at)?
            }
            "studio_csp" => c.studio_csp = flag(&key, value).map_err(at)?,
            "backup_enabled" => c.backup_enabled = flag(&key, value).map_err(at)?,
            "tokens_manage_accounts" => c.tokens_manage_accounts = flag(&key, value).map_err(at)?,
            "printer_idle_heat_off" => c.printer_idle_heat_off = flag(&key, value).map_err(at)?,
            "printer_idle_heat_off_min" => {
                c.printer_idle_heat_off_min = number(&key, value, 1, 1_440).map_err(at)?
            }
            "job_schedule_enabled" => c.job_schedule_enabled = flag(&key, value).map_err(at)?,
            "hand_motion_enabled" => c.hand_motion_enabled = flag(&key, value).map_err(at)?,
            "node_update_enabled" => c.node_update_enabled = flag(&key, value).map_err(at)?,
            "fabrication_enabled" => c.fabrication_enabled = flag(&key, value).map_err(at)?,
            "job_schedule_grace_min" => {
                c.job_schedule_grace_min = number(&key, value, 1, 60).map_err(at)?
            }
            "backup_restore_max_mb" => {
                c.backup_restore_max_mb = number(&key, value, 1, 102_400).map_err(at)?
            }
            "health_disk_warn_pct" => {
                c.health_disk_warn_pct = number(&key, value, 50, 99).map_err(at)?
            }
            "health_temp_warn_c" => {
                c.health_temp_warn_c = number(&key, value, 40, 110).map_err(at)?
            }
            "support_bundle_log_lines" => {
                c.support_bundle_log_lines = number(&key, value, 0, 5_000).map_err(at)?
            }
            other => return Err(at(format!("unknown key '{other}'"))),
        }
    }
    if c.events_idle_s <= c.events_ping_s {
        return Err("events_idle_s must be longer than events_ping_s".into());
    }
    Ok(c)
}

/// Reads the file at `path`; with no path, `server.cfg` in the working folder, and the defaults when it is not there.
pub fn load(path: Option<&Path>) -> Result<ServerConfig, String> {
    match path {
        Some(p) => {
            let text = std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?;
            parse(&text)
        }
        None => match std::fs::read_to_string("server.cfg") {
            Ok(text) => parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ServerConfig::default()),
            Err(e) => Err(format!("server.cfg: {e}")),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_announcement_and_the_compatibility_routes_are_off_unless_the_file_turns_them_on() {
        let c = parse("").unwrap();
        assert!(!c.mdns_announce && !c.compat_api && c.mdns_name.is_empty());
        let c =
            parse("mdns_announce = true\nmdns_name = Bench server\ncompat_api = yes\n").unwrap();
        assert!(c.mdns_announce && c.compat_api);
        assert_eq!(c.mdns_name, "Bench server");
        assert!(parse("mdns_announce = maybe").is_err());
        assert!(parse("compat_api = 2").is_err());
        assert!(parse("mdns_name = a.b").is_err());
        assert!(parse(&format!("mdns_name = {}", "n".repeat(64))).is_err());
    }

    #[test]
    fn the_write_routes_and_the_slicer_are_off_unless_the_file_turns_them_on_and_are_checked() {
        let c = parse("").unwrap();
        assert!(!c.compat_write && !c.slice_enabled && c.slice_phoenix_bin.is_none());
        assert_eq!(
            (
                c.slice_timeout_s,
                c.slice_max_mb,
                c.slice_max_layers,
                c.slice_max_gcode_mb
            ),
            (60, 20, 2_000, 32)
        );
        let c = parse(
            "compat_write = yes\nslice_enabled = true\nslice_timeout_s = 5\nslice_max_mb = 2\nslice_max_layers = 50\nslice_max_gcode_mb = 4\n",
        )
        .unwrap();
        assert!(c.compat_write && c.slice_enabled);
        assert_eq!(
            (
                c.slice_timeout_s,
                c.slice_max_mb,
                c.slice_max_layers,
                c.slice_max_gcode_mb
            ),
            (5, 2, 50, 4)
        );
        for bad in [
            "compat_write = 2",
            "slice_enabled = maybe",
            "slice_timeout_s = 0",
            "slice_timeout_s = 601",
            "slice_max_mb = 201",
            "slice_max_layers = 9",
            "slice_max_gcode_mb = 0",
            "slice_phoenix_bin = phoenix-3dp",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert!(parse("slice_phoenix_bin =")
            .unwrap()
            .slice_phoenix_bin
            .is_none());
    }

    #[test]
    fn the_reader_of_bambu_machines_is_off_unless_the_file_turns_it_on_and_is_checked() {
        let c = parse("").unwrap();
        assert!(!c.bambu_read_enabled);
        assert_eq!(
            (c.bambu_read_min_interval_s, c.bambu_read_max_message_kb),
            (5, 256)
        );
        let c = parse(
            "bambu_read_enabled = on\nbambu_read_min_interval_s = 30\nbambu_read_max_message_kb = 64\n",
        )
        .unwrap();
        assert!(c.bambu_read_enabled);
        assert_eq!(
            (c.bambu_read_min_interval_s, c.bambu_read_max_message_kb),
            (30, 64)
        );
        // an older file with less than the floor still reads, and gets the floor
        for old in [
            "bambu_read_min_interval_s = 1",
            "bambu_read_min_interval_s = 4",
        ] {
            assert_eq!(parse(old).unwrap().bambu_read_min_interval_s, 5, "{old}");
        }
        for bad in [
            "bambu_read_enabled = maybe",
            "bambu_read_min_interval_s = 0",
            "bambu_read_min_interval_s = 3601",
            "bambu_read_max_message_kb = 0",
            "bambu_read_max_message_kb = 1025",
            "bambu_read_max_message_kb = big",
        ] {
            let e = parse(bad).unwrap_err();
            assert!(e.contains("bambu_read_"), "{bad}: {e}");
        }
    }

    #[test]
    fn the_lan_link_to_a_bambu_printer_is_off_unless_the_file_turns_it_on_and_is_checked() {
        let c = parse("").unwrap();
        assert!(!c.bambu_lan_enabled);
        assert_eq!((c.bambu_lan_port, c.bambu_lan_timeout_s), (8883, 5));
        let c = parse("bambu_lan_enabled = yes\nbambu_lan_port = 990\nbambu_lan_timeout_s = 12\n")
            .unwrap();
        assert!(c.bambu_lan_enabled);
        assert_eq!((c.bambu_lan_port, c.bambu_lan_timeout_s), (990, 12));
        for bad in [
            "bambu_lan_enabled = maybe",
            "bambu_lan_port = 0",
            "bambu_lan_port = 65536",
            "bambu_lan_timeout_s = 0",
            "bambu_lan_timeout_s = 61",
        ] {
            let e = parse(bad).unwrap_err();
            assert!(e.contains("bambu_lan_"), "{bad}: {e}");
        }
    }

    #[test]
    fn the_studio_folder_is_optional() {
        assert_eq!(parse("").unwrap().studio_dir, None);
        assert_eq!(
            parse(
                "studio_dir =
"
            )
            .unwrap()
            .studio_dir,
            None
        );
        assert_eq!(
            parse(
                "studio_dir = /opt/eh3d-studio
"
            )
            .unwrap()
            .studio_dir,
            Some(PathBuf::from("/opt/eh3d-studio"))
        );
    }

    #[test]
    fn the_defaults_are_the_servers_own_port_and_a_data_folder() {
        let c = parse("").unwrap();
        assert_eq!(c.listen.port(), 18200);
        assert_eq!(c.listen, "127.0.0.1:18200".parse().unwrap());
        assert!(c.listen.ip().is_loopback() && !c.network_open);
        assert_eq!(c.data_dir, PathBuf::from("data"));
        assert_eq!((c.session_hours, c.max_body_mb, c.keep_jobs), (12, 8, 200));
    }

    #[test]
    fn every_key_is_read_and_comments_are_ignored() {
        let c = parse("# a comment\nlisten = 127.0.0.1:18300\ndata_dir = /var/lib/eh3d\nsession_hours = 4\nmax_body_mb = 16 \n; another\nkeep_jobs = 50\n").unwrap();
        assert_eq!(c.listen, "127.0.0.1:18300".parse().unwrap());
        assert_eq!(c.data_dir, PathBuf::from("/var/lib/eh3d"));
        assert_eq!((c.session_hours, c.max_body_mb, c.keep_jobs), (4, 16, 50));
    }

    #[test]
    fn the_wait_for_the_end_of_a_gcode_job_is_a_setting() {
        assert_eq!(parse("").unwrap().gcode_finish_wait_s, 900);
        assert_eq!(
            parse(
                "gcode_finish_wait_s = 60
"
            )
            .unwrap()
            .gcode_finish_wait_s,
            60
        );
        assert!(parse(
            "gcode_finish_wait_s = 0
"
        )
        .is_err());
    }

    #[test]
    fn the_waits_of_a_grbl_machine_are_settings_with_safe_defaults() {
        let t = parse("").unwrap().grbl_timeouts();
        assert_eq!(
            (t.line.as_secs(), t.homing.as_secs(), t.jog.as_secs()),
            (5, 120, 60)
        );
        let c = parse(
            "grbl_line_timeout_s = 10\ngrbl_homing_timeout_s = 300\ngrbl_jog_timeout_s = 90\n",
        )
        .unwrap();
        let t = c.grbl_timeouts();
        assert_eq!(
            (t.line.as_secs(), t.homing.as_secs(), t.jog.as_secs()),
            (10, 300, 90)
        );
        assert!(parse("grbl_homing_timeout_s = 0\n").is_err());
        assert!(parse("grbl_jog_timeout_s = 99999\n").is_err());
        assert!(parse("grbl_line_timeout_s = fast\n").is_err());
    }

    #[test]
    fn the_margin_of_a_resumed_gcode_job_is_a_setting() {
        assert_eq!(parse("").unwrap().resume_margin_lines, 16);
        // an answer to a job names its question unless the file turns that off
        assert!(parse("").unwrap().answer_needs_question);
        assert!(
            !parse("answer_needs_question = false\n")
                .unwrap()
                .answer_needs_question
        );
        // the pause that stops the spindle is off unless the file asks for it
        assert!(parse("").unwrap().grbl_laser_pause_confirm);
        assert!(
            !parse("grbl_laser_pause_confirm = false\n")
                .unwrap()
                .grbl_laser_pause_confirm
        );
        assert!(parse("grbl_laser_pause_confirm = perhaps\n").is_err());
        // the jobs of a laser go to its real controller only when the file says so
        assert!(!parse("").unwrap().laser_grbl_jobs);
        assert!(parse("laser_grbl_jobs = true\n").unwrap().laser_grbl_jobs);
        assert!(parse("laser_grbl_jobs = perhaps\n").is_err());
        // the tabs and the perforation of a vector job, and the adjustment of a job that runs, are off unless the file says so, and the adjustment only lowers the power
        // and only raises the speed by default
        let d = parse("").unwrap();
        assert!(!d.laser_vector_bridges && !d.laser_live_adjust && !d.laser_vector_shape);
        assert!(
            parse("laser_vector_shape = true\n")
                .unwrap()
                .laser_vector_shape
        );
        assert_eq!(
            (
                d.laser_live_adjust_power_max_pct,
                d.laser_live_adjust_speed_min_pct
            ),
            (100, 100)
        );
        assert!(
            parse("laser_vector_bridges = true\n")
                .unwrap()
                .laser_vector_bridges
        );
        assert!(parse("laser_live_adjust = on\n").unwrap().laser_live_adjust);
        assert!(parse("laser_vector_bridges = perhaps\n").is_err());
        assert_eq!(
            parse("laser_live_adjust_power_max_pct = 150\n")
                .unwrap()
                .laser_live_adjust_power_max_pct,
            150
        );
        for bad in [
            "laser_live_adjust_power_max_pct = 99\n",
            "laser_live_adjust_power_max_pct = 201\n",
            "laser_live_adjust_speed_min_pct = 9\n",
            "laser_live_adjust_speed_min_pct = 101\n",
            "laser_live_adjust_speed_min_pct = fast\n",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert!(!parse("").unwrap().grbl_spindle_stop_on_pause);
        assert!(
            parse("grbl_spindle_stop_on_pause = on\n")
                .unwrap()
                .grbl_spindle_stop_on_pause
        );
        assert!(parse("grbl_spindle_stop_on_pause = perhaps\n").is_err());
        assert!(
            parse("answer_needs_question = true\n")
                .unwrap()
                .answer_needs_question
        );
        assert!(parse("answer_needs_question = perhaps\n").is_err());
        assert_eq!(
            parse("resume_margin_lines = 0\n")
                .unwrap()
                .resume_margin_lines,
            0
        );
        assert!(parse("resume_margin_lines = 5000\n").is_err());
    }

    #[test]
    fn the_stop_and_the_resume_of_a_machine_job_have_conservative_settings() {
        let c = parse("").unwrap();
        assert_eq!(
            (
                c.grbl_stop_wait_s,
                c.resume_safe_z_mm,
                c.resume_spindle_wait_s,
                c.resume_plunge_feed_mm_min,
                c.resume_position_tolerance_um
            ),
            (3, 5, 3, 100, 50)
        );
        let c = parse(
            "grbl_stop_wait_s = 8\nresume_safe_z_mm = 20\nresume_spindle_wait_s = 0\nresume_plunge_feed_mm_min = 60\nresume_position_tolerance_um = 500\n",
        )
        .unwrap();
        assert_eq!(
            (
                c.grbl_stop_wait_s,
                c.resume_safe_z_mm,
                c.resume_spindle_wait_s
            ),
            (8, 20, 0)
        );
        for bad in [
            "grbl_stop_wait_s = 0",
            "grbl_stop_wait_s = 61",
            "resume_safe_z_mm = -1",
            "resume_safe_z_mm = 501",
            "resume_spindle_wait_s = 121",
            "resume_plunge_feed_mm_min = 0",
            "resume_position_tolerance_um = 0",
        ] {
            assert!(parse(&format!("{bad}\n")).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_cookie_of_a_remembered_login_is_off_unless_asked_for() {
        assert!(!parse("").unwrap().auth_remember_cookie);
        assert!(!ServerConfig::default().auth_remember_cookie);
        assert!(
            parse("auth_remember_cookie = on\n")
                .unwrap()
                .auth_remember_cookie
        );
        assert!(parse("auth_remember_cookie = maybe\n").is_err());
    }

    #[test]
    fn the_token_in_the_address_is_off_unless_asked_for() {
        assert!(!parse("").unwrap().url_token);
        assert!(parse("url_token = yes\n").unwrap().url_token);
        assert!(parse("url_token = maybe\n").is_err());
    }

    #[test]
    fn the_new_switches_have_conservative_defaults() {
        let c = parse("").unwrap();
        assert!(c.exit_on_panic, "a panic stops the machines and restarts");
        assert!(!c.trust_forwarded_for, "the proxy header is not trusted");
        assert!(!c.persist_sessions && c.audit_file && c.job_log);
        assert_eq!(
            (c.token_default_days, c.events_ping_s, c.events_idle_s),
            (90, 30, 90)
        );
        assert!(c.auth_start_needs_station && c.plain_http_private_only && c.studio_csp);
        assert_eq!((c.phone_deadman_ms, c.phone_hold_max_s), (500, 60));
        assert_eq!(c.motion_unlock_s, 300);
        assert_eq!(parse("motion_unlock_s = 60\n").unwrap().motion_unlock_s, 60);
        assert!(parse("motion_unlock_s = 0\n").is_err());
        assert!(parse("motion_unlock_s = 1801\n").is_err());
        let c = parse(
            "auth_start_needs_station = false
plain_http_private_only = no
studio_csp = off
phone_deadman_ms = 250
phone_hold_max_s = 30
token_default_days = 0
",
        )
        .unwrap();
        assert!(!c.auth_start_needs_station && !c.plain_http_private_only && !c.studio_csp);
        assert_eq!(
            (c.phone_deadman_ms, c.phone_hold_max_s, c.token_default_days),
            (250, 30, 0)
        );
        for bad in [
            "phone_deadman_ms = 50\n",
            "phone_deadman_ms = 5000\n",
            "phone_hold_max_s = 1\n",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        let c = parse(
            "exit_on_panic = off
trust_forwarded_for = yes
persist_sessions = yes
audit_file = 0
job_log = false
token_default_days = 90
events_ping_s = 10
events_idle_s = 40
log_max_kb = 64
",
        )
        .unwrap();
        assert!(!c.exit_on_panic && c.trust_forwarded_for && c.persist_sessions);
        assert!(!c.audit_file && !c.job_log);
        assert_eq!(
            (
                c.token_default_days,
                c.events_ping_s,
                c.events_idle_s,
                c.log_max_kb
            ),
            (90, 10, 40, 64)
        );
        assert!(parse(
            "exit_on_panic = maybe
"
        )
        .is_err());
        assert!(parse(
            "token_default_days = 99999
"
        )
        .is_err());
        assert!(parse(
            "events_ping_s = 30
events_idle_s = 30
"
        )
        .is_err());
        assert!(parse(
            "log_max_kb = 1
"
        )
        .is_err());
    }

    #[test]
    fn the_task_settings_are_conservative_and_checked() {
        let c = parse("").unwrap();
        assert!(c.tasks_enabled && !c.tasks_selftest);
        assert_eq!(
            (c.max_tasks, c.keep_tasks, c.max_concurrent_tasks),
            (100, 200, 2)
        );
        assert_eq!(
            (c.task_timeout_s, c.tasks_per_user, c.task_params_kb),
            (600, 10, 64)
        );
        assert_eq!(c.idempotency_ttl_s, 86_400);
        let c = parse(
            "tasks_enabled = off\ntasks_selftest = on\nmax_concurrent_tasks = 4\ntask_timeout_s = 30\n",
        )
        .unwrap();
        assert!(!c.tasks_enabled && c.tasks_selftest);
        assert_eq!((c.max_concurrent_tasks, c.task_timeout_s), (4, 30));
        assert!(parse("max_concurrent_tasks = 0\n").is_err());
        assert!(parse("task_timeout_s = 0\n").is_err());
        assert!(parse("idempotency_ttl_s = 5\n").is_err());
        assert!(parse("tasks_selftest = perhaps\n").is_err());
    }

    #[test]
    fn the_artifact_settings_are_conservative_and_checked() {
        let c = parse("").unwrap();
        assert_eq!((c.artifact_store_gb, c.max_upload_mb), (4, 512));
        assert_eq!((c.upload_ttl_s, c.uploads_per_user), (86_400, 4));
        assert_eq!(c.artifact_unreferenced_days, 30);
        let c = parse(
            "artifact_store_gb = 1\nmax_upload_mb = 16\nupload_ttl_s = 600\nuploads_per_user = 2\nartifact_unreferenced_days = 0\n",
        )
        .unwrap();
        assert_eq!((c.artifact_store_gb, c.max_upload_mb), (1, 16));
        assert_eq!((c.upload_ttl_s, c.uploads_per_user), (600, 2));
        assert_eq!(c.artifact_unreferenced_days, 0, "0 keeps them for ever");
        assert!(c.shares_enabled || !parse("shares_enabled = off\n").unwrap().shares_enabled);
        assert!(parse("shares_enabled = sometimes\n").is_err());
        assert!(parse("artifact_store_gb = 0\n").is_err());
        assert!(parse("upload_ttl_s = 10\n").is_err());
        assert!(parse("uploads_per_user = 0\n").is_err());
        assert!(parse("max_upload_mb = lots\n").is_err());
    }

    #[test]
    fn the_most_places_of_a_rack_request_is_a_setting() {
        assert_eq!(parse("").unwrap().rack_max_slots, 14);
        assert_eq!(parse("rack_max_slots = 6\n").unwrap().rack_max_slots, 6);
        assert!(parse("rack_max_slots = 0\n").is_err());
        assert!(parse("rack_max_slots = 15\n").is_err());
        assert!(parse("rack_max_slots = many\n").is_err());
    }

    #[test]
    fn the_settings_of_the_project_store_are_conservative_and_checked() {
        let c = parse("").unwrap();
        assert_eq!(c.project_max_file_mb, 64);
        assert_eq!(c.project_max_mb, 512);
        assert_eq!(c.project_versions_kept, 50);
        assert_eq!(c.project_lock_ttl_s, 300);
        // a write over a file needs its tag, and the projects are their owners' only
        assert!(c.project_require_if_match);
        assert!(!c.project_shared);
        let set = parse(
            "project_max_file_mb = 8
project_max_mb = 64
project_max_files = 10
project_versions_kept = 0
project_shared = on
project_require_if_match = no
",
        )
        .unwrap();
        assert_eq!(set.project_max_file_mb, 8);
        assert_eq!(set.project_versions_kept, 0);
        assert!(set.project_shared && !set.project_require_if_match);
        assert!(parse(
            "project_max_file_mb = 0
"
        )
        .is_err());
        assert!(parse(
            "project_lock_ttl_s = 5
"
        )
        .is_err());
        assert!(parse(
            "project_max_files = lots
"
        )
        .is_err());
        assert!(parse(
            "project_shared = maybe
"
        )
        .is_err());
    }

    #[test]
    fn the_settings_of_the_catalogs_are_checked() {
        let c = parse("").unwrap();
        assert_eq!(
            (c.catalog_max_mb, c.catalog_max_items, c.catalog_page_max),
            (16, 100_000, 200)
        );
        let set = parse(
            "catalog_max_mb = 2
catalog_page_max = 10
",
        )
        .unwrap();
        assert_eq!((set.catalog_max_mb, set.catalog_page_max), (2, 10));
        assert!(parse(
            "catalog_max_mb = 0
"
        )
        .is_err());
        assert!(parse(
            "catalog_page_max = 0
"
        )
        .is_err());
        assert!(parse(
            "catalog_max_items = many
"
        )
        .is_err());
    }

    #[test]
    fn the_settings_of_the_queue_and_the_stream_are_checked() {
        let c = parse("").unwrap();
        assert_eq!(
            (
                c.work_queue_max,
                c.work_keep,
                c.events_clients_max,
                c.events_queue,
                c.notifications_keep
            ),
            (200, 500, 32, 256, 200)
        );
        let set = parse(
            "work_queue_max = 3
events_clients_max = 1
events_queue = 16
",
        )
        .unwrap();
        assert_eq!(
            (set.work_queue_max, set.events_clients_max, set.events_queue),
            (3, 1, 16)
        );
        assert!(parse(
            "work_queue_max = 0
"
        )
        .is_err());
        assert!(parse(
            "events_clients_max = 0
"
        )
        .is_err());
        assert!(parse(
            "events_queue = 8
"
        )
        .is_err());
        assert!(parse(
            "notifications_keep = many
"
        )
        .is_err());
    }

    #[test]
    fn the_settings_of_the_logins_are_checked() {
        let c = parse("").unwrap();
        assert!(c.auth_known_apps_only && c.auth_extra_apps.is_empty() && c.audit_denials);
        assert_eq!(
            (c.auth_max_sessions, c.auth_max_failures, c.auth_lockout_s),
            (20, 5, 30)
        );
        assert_eq!(
            (c.password_min_len, c.password_classes, c.password_deny_name),
            (8, 1, true)
        );
        let set = parse(
            "auth_extra_apps = my-tool, other-tool
password_min_len = 12
password_classes = 3
auth_known_apps_only = off
audit_denials = no
",
        )
        .unwrap();
        assert_eq!(set.auth_extra_apps, vec!["my-tool", "other-tool"]);
        assert_eq!((set.password_min_len, set.password_classes), (12, 3));
        assert!(!set.auth_known_apps_only && !set.audit_denials);
        assert!(parse(
            "auth_extra_apps = Bad Name
"
        )
        .is_err());
        assert!(parse(
            "password_min_len = 7
"
        )
        .is_err());
        assert!(parse(
            "password_classes = 5
"
        )
        .is_err());
        assert!(parse(
            "auth_max_failures = 0
"
        )
        .is_err());
        assert!(parse(
            "auth_lockout_s = 0
"
        )
        .is_err());
    }

    #[test]
    fn the_settings_of_the_voice_are_off_and_checked() {
        let c = parse("").unwrap();
        assert!(!c.voice_engine && c.voice_program.is_none() && c.voice_args.is_empty());
        assert_eq!(c.voice_timeout_s, 15);
        let program = std::env::temp_dir().join("speak");
        let set = parse(&format!(
            "voice_engine = on\nvoice_program = {}\nvoice_args = -v {{lang}} --stdout\nvoice_timeout_s = 30\n",
            program.display()
        ))
        .unwrap();
        assert!(set.voice_engine);
        assert_eq!(set.voice_program, Some(program));
        assert_eq!(set.voice_args, "-v {lang} --stdout");
        assert_eq!(set.voice_timeout_s, 30);
        // a bare name would be looked up in the search path of the system: refused
        assert!(parse("voice_program = espeak-ng").is_err());
        assert!(parse("voice_timeout_s = 0").is_err());
        assert!(parse("voice_timeout_s = 61").is_err());
        assert!(parse(&format!("voice_args = {}", "a".repeat(201))).is_err());
    }

    #[test]
    fn the_trusted_addresses_of_the_login_limit_are_none_and_must_be_addresses() {
        assert!(parse("").unwrap().login_ip_trusted.is_empty());
        let set = parse("login_ip_trusted = 127.0.0.1, ::1, 127.0.0.1\n").unwrap();
        assert_eq!(set.login_ip_trusted.len(), 2, "{:?}", set.login_ip_trusted);
        assert!(parse("login_ip_trusted = proxy.local").is_err());
        assert!(parse("login_ip_trusted = 10.0.0.0/8").is_err());
        let many: Vec<String> = (1..=17).map(|i| format!("10.0.0.{i}")).collect();
        assert!(parse(&format!("login_ip_trusted = {}", many.join(","))).is_err());
        assert!(parse(&format!("login_ip_trusted = {}", many[..16].join(","))).is_ok());
    }

    #[test]
    fn the_folder_of_the_projects_is_off_and_must_be_a_full_path() {
        assert!(parse("").unwrap().project_folder.is_none());
        assert!(parse("project_folder =").unwrap().project_folder.is_none());
        let folder = std::env::temp_dir().join("eh3d-projects");
        let set = parse(&format!("project_folder = {}\n", folder.display())).unwrap();
        assert_eq!(set.project_folder, Some(folder));
        // a relative path would depend on where the server was started: refused
        assert!(parse("project_folder = projects").is_err());
        assert!(parse("project_folder = ../projects").is_err());
    }

    #[test]
    fn the_settings_of_the_design_program_are_off_and_checked() {
        let c = parse("").unwrap();
        assert!(!c.design_run && c.design_program.is_none() && c.tls_cert_file.is_none());
        assert_eq!((c.design_timeout_s, c.design_max_output_kb), (120, 4096));
        let program = std::env::temp_dir().join("phoenix");
        let set = parse(&format!(
            "design_run = on
design_program = {}
design_timeout_s = 30
design_max_output_kb = 64
",
            program.display()
        ))
        .unwrap();
        assert!(set.design_run);
        assert_eq!(set.design_program, Some(program));
        assert_eq!((set.design_timeout_s, set.design_max_output_kb), (30, 64));
        // a bare name would be looked up in the search path of the system: refused
        assert!(parse(
            "design_program = phoenix
"
        )
        .is_err());
        assert!(parse(
            "design_timeout_s = 0
"
        )
        .is_err());
        assert!(parse(
            "design_max_output_kb = 0
"
        )
        .is_err());
        assert!(parse(
            "design_run = maybe
"
        )
        .is_err());
    }

    #[test]
    fn mistakes_are_errors_not_silent_defaults() {
        assert!(parse("lisen = 1.2.3.4:5\n")
            .unwrap_err()
            .contains("unknown key"));
        assert!(parse("listen = nowhere\n").is_err());
        assert!(parse("session_hours = 0\n").is_err());
        assert!(parse("max_body_mb = lots\n").is_err());
        assert!(parse("keep_jobs = 5\n").is_err());
        assert!(parse("just words\n").is_err());
        assert!(parse("data_dir =\n").is_err());
    }

    #[test]
    fn the_server_listens_on_this_computer_only_until_the_network_is_opened() {
        let c = parse("").unwrap();
        assert_eq!(c.bind_address(false), "127.0.0.1:18200".parse().unwrap());
        assert_eq!(c.bind_address(true), "0.0.0.0:18200".parse().unwrap());
        // the port the person chose is kept
        let other = parse("listen = 127.0.0.1:18300\n").unwrap();
        assert_eq!(other.bind_address(true), "0.0.0.0:18300".parse().unwrap());
        let v6 = parse("listen = [::1]:18400\n").unwrap();
        assert_eq!(v6.bind_address(false), "[::1]:18400".parse().unwrap());
        assert_eq!(v6.bind_address(true), "[::]:18400".parse().unwrap());
        // an address of the network that is written on purpose is never narrowed, with the switch or without it
        let wide = parse("listen = 0.0.0.0:18200\n").unwrap();
        assert_eq!(wide.bind_address(false), wide.listen);
        assert_eq!(wide.bind_address(true), wide.listen);
        let lan = parse("listen = 10.20.30.40:18200\n").unwrap();
        assert_eq!(lan.bind_address(true), lan.listen);
    }

    #[test]
    fn the_first_administrator_is_local_by_itself_once_the_network_is_open() {
        let plain = parse("").unwrap();
        assert!(
            !plain.local_until_setup_in_force(false),
            "this computer only: nothing to restrict"
        );
        assert!(
            plain.local_until_setup_in_force(true),
            "network_open turns it on"
        );
        let lan = parse("listen = 10.20.30.40:18200\n").unwrap();
        assert!(
            lan.local_until_setup_in_force(false),
            "a listen address of the network turns it on"
        );
        let off = parse("network_open = on\nlocal_until_setup = false\n").unwrap();
        assert!(
            !off.local_until_setup_in_force(true),
            "the switch can still be turned off on purpose"
        );
        let on = parse("local_until_setup = true\n").unwrap();
        assert!(on.local_until_setup_in_force(false));
    }

    #[test]
    fn the_switch_to_open_the_network_is_read_and_checked() {
        assert!(parse("network_open = on\n").unwrap().network_open);
        assert!(!parse("network_open = no\n").unwrap().network_open);
        assert!(parse("network_open = maybe\n").is_err());
    }

    #[test]
    fn the_updates_ask_for_a_signature_unless_the_switch_allows_the_hash_alone() {
        assert!(!parse("").unwrap().update_allow_unsigned);
        assert!(
            parse("update_allow_unsigned = yes\n")
                .unwrap()
                .update_allow_unsigned
        );
        assert!(parse("update_allow_unsigned = sometimes\n").is_err());
    }
}
