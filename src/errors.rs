// =============================================================================
// EH3D-SERVER - src/errors.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The catalog of the error codes of the API: every refusal is `{"error": "<code>", "detail": "..."}` and the code is one of these. The catalog is the one list: the
//! test `tests/errors.rs` reads the source of the server and fails when a code is used that is not here (or is here and no longer used), and writes
//! `docs/error-codes.json`, which the clients read in their own tests to be sure that each code reaches the person as a sentence of their language.
//!
//! The status is the one the code comes with in the usual case; a few codes arrive with another status where the situation is different (`bad_request` is 400 for a body
//! that does not read and 422 for a body that reads but does not fit). The description is for whoever reads the documentation, in English.

/// `(code, status, description)`.
pub const ALL: &[(&str, u16, &str)] = &[
    ("account_code_required", 403, "This action asks again for the second step of the person of the login: send code."),
    ("account_password_required", 403, "This action asks again for the password of the login: send account_password."),
    ("air_assist_off", 409, "The air assist input of the laser machine says off and the machine requires it on."),
    ("artifact_in_use", 409, "A task still works on this artifact or made it: remove the task first."),
    ("authorization_required", 409, "The server asks for the authorization of a job of this plugin before it starts (work_require_authorization) and the job has none for its present hash."),
    ("backup_busy", 409, "Another backup or restore is in progress."),
    ("backup_off", 409, "Backups are off: the switch backup_enabled (the security page or server.cfg)."),
    ("bad_address", 422, "The address of a machine or of its drill head node is missing or is not host:port."),
    ("bad_app", 422, "The name of the application is not one this server accepts (lower case letters, digits and hyphens, one of the known applications or of auth_extra_apps)."),
    ("bad_artifact", 422, "The description of an artifact does not fit (name, format, result_type, inputs or params)."),
    ("bad_axis", 422, "The axis of a jog is not one of x, y or z."),
    ("bad_backup", 422, "The backup to restore was not opened (wrong password, damaged or not a backup) or was made by a newer server."),
    ("bad_backup_password", 422, "The password of a new backup is shorter than 12 characters or longer than 1024 bytes."),
    ("bad_bgcode", 422, "A binary G-code file (.bgcode) cannot be read or written: it is cut, its checksum is wrong, a block is out of order, of a type or a compression the format does not have, or it is bigger than the limit."),
    ("bad_board", 422, "board_mm is not from 0 to 50."),
    ("bad_catalog", 422, "The dataset uploaded to a catalog does not fit: not JSON or CSV that reads, items that are not objects, an item without the field that names it (or repeated), a missing format, or more items than catalog_max_items."),
    ("bad_cfg", 422, "The tuning text of the machine does not read."),
    ("bad_container", 422, "The .eh3dproj container cannot be read or written: structure, names, sizes, integrity record, or the project has no project.json."),
    ("bad_credentials", 401, "The name or the password is wrong."),
    ("bad_days", 422, "The days a token lasts are not a number from 1 to 3650."),
    ("bad_dcf", 422, "The text of DRILLPRO.DCF or ROUTEPRO.RCF does not read."),
    ("bad_design_request", 422, "The request to run the design program does not fit: the kind is not one of check, bom, fabpack or panel, the board file is missing, or the options are not accepted for the kind."),
    ("bad_fabrication_file", 422, "The name in ?file= of a fabrication route is not an .eh3d file of the project."),
    ("bad_fabrication_signature", 422, "The signature of a package or of a lot does not verify with the public key."),
    ("bad_feed", 422, "The feed of a jog is not a number above 0 and up to jog_max_feed of the machine."),
    ("bad_filename", 422, "The name of a file is not safe: empty, absolute, with .. or a drive, with control characters, a reserved name of Windows, too long, or the same as another in other letter case."),
    ("bad_firmware_image", 422, "The file is not the application image of a node: no description, no version or not one board it is for."),
    ("bad_gcode", 422, "A line of the G-code program cannot be sent or cannot be judged (control characters, a command of the controller, a $ line that is not allowed, a line too long or one that cannot be read for certain)."),
    ("bad_gerber", 422, "A Gerber or Excellon file cannot be read: the format, a coordinate or a command is wrong, or the file holds no data."),
    ("bad_heater", 422, "The heater is not hotend, bed or chamber."),
    ("bad_hole", 422, "A hole has a coordinate that is not a number."),
    ("bad_id", 422, "The id of a machine is not made of lowercase letters, digits and hyphens (up to 32)."),
    ("bad_keepout", 422, "A keep-out box of the machine or of the job does not read (name x0 y0 z0 x1 y1 z1 in mm, a box with volume), there are more than 100, or their margin is not from 0 to 100 mm."),
    ("bad_light", 422, "The query of the ring of LEDs of the drill head is not valid."),
    ("bad_mesh", 422, "The mesh to slice is not a closed STL or 3MF the slicer can read, or has no closed outline."),
    ("bad_name", 422, "A name is empty, too long or has characters that are not allowed."),
    ("bad_ncd", 422, "The drilling file does not read."),
    ("bad_objects", 422, "The overrides of the objects of a laser job break a rule of the contract of the objects: the detail starts with its code (PHOENIX-LASER-OBJ-...) and names the object it failed for."),
    ("bad_operation", 422,"An operation of a vector job for a laser is not valid: its layer, its mode (cut or engrave), its power, its speed or its passes."),
    ("bad_params", 422, "The parameters of a task do not fit its engine, are not an object, or the idempotency key is not valid."),
    ("bad_path", 422, "A point of a path has a coordinate that is not a number."),
    ("bad_picture", 502, "The picture the camera of the drill head sent cannot be read."),
    ("bad_placement_list", 422, "A list of placements that came as an artifact cannot be read as JSON or as CSV with the columns ref, part, x and y."),
    ("bad_plugin_request", 422, "The request does not fit what the plugin of the machine takes, or the settings of a machine of a plugin are not valid."),
    ("bad_pnp_node", 422, "A node of a pick-and-place machine does not fit: its kind (feeder or head), its id, its name, its address (host:port), its token (no spaces or control characters) or its machine (a machine of the plugin pnp)."),
    ("bad_policy", 422, "The switch of security is not one that can change while the server runs, or its value is not of the right type or is out of range."),
    ("bad_printer", 422, "A printer of the list does not fit: its family (bambu_lan or moonraker), its link (sim or lan), its id, its name, its address (host or host:port), its serial, its fingerprint or its access code."),
    ("bad_profile", 422, "The inspection profile is not valid."),
    ("bad_rack", 422, "The rack of a job request of the second version does not fit: places that repeat, the test pin as a place, more places than rack_max_slots, a carry_slot without carry_in, or a place the machine does not define or reach."),
    ("bad_record", 422, "A process of a pick-and-place board or a result of a material test of a laser breaks a rule of its members."),
    ("bad_request", 400, "The body of the request does not read as the request needs."),
    ("bad_rules", 422, "The rules of a check are not an object of known rules with values inside their ranges."),
    ("bad_samples", 422, "The number of samples of a measurement is out of range."),
    ("bad_schedule_time", 422, "The time of a scheduled job is not in the future, is more than a year ahead, or the name of its time zone is not one."),
    ("bad_scope", 422, "A scope of a token is not one the server knows."),
    ("bad_setting", 422, "The key is not a setting of the server, or the value does not fit its type or range."),
    ("bad_setup", 403, "The set-up code is wrong, or the server already has a user."),
    ("bad_share", 422, "The sharing does not fit: give a user or a token, not the owner, with an access that exists for it."),
    ("bad_sorting", 422, "The sorting of the holes is not one the program knows."),
    ("bad_spindle", 422, "The spindle, the switch or the limits of a spindle are not valid."),
    ("bad_station", 422, "The station of a machine is not made of lowercase letters, digits and hyphens (up to 32)."),
    ("bad_template", 422, "The template of a token is not phoenix, cam, client or custom."),
    ("bad_tool", 422, "A tool has values out of range."),
    ("bad_update_file", 422, "The upload is not a file of a release of that component for this machine, is empty or did not arrive whole, or the files of another release are waiting."),
    ("bad_update_node", 422, "The registration of a node to update is not valid (id, name, kind, board, address or machine)."),
    ("bad_upload", 422, "The declaration of an upload or one of its parts does not fit (hash, empty part, a part past the declared size)."),
    ("bambu_certificate_changed", 502, "The printer shows another certificate than the one the server remembered the first time (the switch bambu_remember_certificate), so nothing was sent to it. When the printer was changed or reset on purpose, an administrator makes the server forget the old one."),
    ("bambu_confirm_required", 409, "An order to a Bambu Lab printer needs \"confirm\": true in its body."),
    ("bambu_file_not_found", 404, "The printer has no file of that name on its storage."),
    ("bambu_file_too_large", 413, "The file of the printer is larger than the limit (bambu_files_max_mb of the server); it is refused, never cut."),
    ("bambu_files_busy", 409, "Another file or list of a printer is being brought now (one at a time); try again when it ends."),
    ("bambu_files_failed", 502,"The files of the printer could not be read. The detail is one fixed word: bad_code, timeout, link_lost, refused or bad_reply."),
    ("bambu_files_off", 409, "The files of this printer are not read: the switch bambu_allow_files_read or bambu_read_enabled is off, or the machine is not enabled or its source is not network."),
    ("bambu_heat_too_long", 422,"The time asked for a heater is longer than the limit (bambu_write_heat_max_s of the server or heat_max_s of the machine)."),
    ("bambu_lan_off", 409, "The LAN link to a real Bambu Lab printer is off on this server (the switch bambu_lan_enabled of server.cfg), so only the simulated printer (host sim) is reached."),
    ("bambu_network_pending", 501, "The source of a machine of the plugin bambu is the real link to a printer, which only reads: orders to a real printer are not built and nothing is sent."),
    ("bambu_off", 409, "The machine of the plugin bambu cannot be read: the switch bambu_read_enabled of the security page is off or the setting enabled of the machine is false."),
    ("bambu_read_only", 405, "A machine of the plugin bambu takes no job: it starts, resumes and uploads nothing. Its few orders have routes of their own."),
    ("bambu_source", 502, "The source of the messages of a machine of the plugin bambu cannot be opened: no capture folder, a capture that is missing, too large or does not read, or no usable entry of the private file for the real link."),
    ("bambu_write_failed", 502, "The order could not be given to the printer."),
    ("bambu_write_no_link", 409, "The source of the machine is a capture: there is no printer to give an order to."),
    ("bambu_write_off", 409, "Orders to this printer are off: the switch bambu_write_enabled, the switch of the group or the setting enabled or write of the machine."),
    ("bgcode_unsupported", 422, "A binary G-code file uses something the server does not read: another version of the format, or G-code packed with MeatPack."),
    ("blob_damaged", 500, "The bytes of an artifact are missing or are not what their hash says."),
    ("both_sources", 422, "The job brings the work as data and as files; it must be one of them."),
    ("catalog_readonly", 409, "The catalog is built in and is not written, not even by an administrator."),
    ("compat_off", 404, "The routes of Moonraker and OctoPrint at the root of the address are off: the switch compat_api of the security page is not on."),
    ("compat_write_off", 404, "The write routes of Moonraker and OctoPrint are off: the switch compat_write of the security page is not on."),
    ("confirm_required", 409, "The request needs its confirmation word in confirm."),
    ("course_unknown", 422, "The machine has no configuration file that says its course, so a drilling or routing job of a real machine is not prepared."),
    ("cutter_does_not_fit", 422, "The cutter the machine declares (cutter_mm) does not fit in one of the paths of a routing job, so the whole job is refused."),
    ("design_run_unavailable", 501, "The server is not set up to run the design program: design_run is off or design_program is not set."),
    ("enclosure_open", 409, "The enclosure input of the laser machine says open and the machine requires it closed."),
    ("engine_missing", 422, "The kind of task is known but this build has no engine for it."),
    ("fabrication_file_exists", 409, "The project of the store has that .eh3d file already, so it is not made anew."),
    ("fabrication_lot_conflict", 409, "The project holds a lot of the return with other content: it is replaced only with replace=true."),
    ("fabrication_off", 409, "Fabrication is off: the switch fabrication_enabled (the security page or server.cfg)."),
    ("fabrication_other_project", 422, "The return of a factory is of another project and is never imported."),
    ("fabrication_refused", 422, "The .eh3d file or what was to be written in it was refused by the rules of the format: the detail starts with the EH3D-PKG code."),
    ("fabrication_results_unverified", 422, "No signature of the return of a factory verifies against a given key: send the key of the factory in pubkey; only an administrator may take it without one (accept_unsigned=true)."),
    ("farm_no_free_printer", 409, "No printer of the list is free, unlatched and able to take the job."),
    ("file_too_big", 413, "The file is bigger than project_max_file_mb."),
    ("firmware_not_newer", 409, "The image is not newer than the firmware the node runs."),
    ("firmware_unsigned", 422, "The image has no good signature of the releases."),
    ("firmware_wrong_node", 422, "The image or the node at the address is of another firmware or board than the node that was registered."),
    ("focus_not_checked", 409, "The focus input of the laser machine says the head is not focused and the machine requires it to be."),
    ("forbidden", 403, "The role of the caller is not enough for this request."),
    ("forbidden_scope", 403, "The token is limited to scopes that do not include this one, the request would give more than the token has (or outlive it), or a token of a design program was asked for a scope of the machines."),
    ("hand_motion_off", 409, "Moving by hand and the test fire are off: the switch hand_motion_enabled (the security page or server.cfg)."),
    ("hash_mismatch", 422, "The bytes of the upload do not have the SHA-256 that was declared; the upload is discarded."),
    ("head_refused", 502, "The node of the drill head answered with a refusal."),
    ("head_unreachable", 502, "The node of the drill head does not answer."),
    ("heater_timeout", 409, "A heater did not get to its target in heat_timeout_s: the job stops and the heaters go off."),
    ("hold_required", 403, "From a phone or from Studio a jog or a test fire needs a live hold-to-run of the same login and machine: asked for apart with a confirmation, beaten at least every phone_deadman_ms and named in `hold`."),
    ("https_required", 403, "The client is not on this computer nor on a private network and came over plain HTTP: it has to come through the HTTPS address of the server (plain_http_private_only)."),
    ("https_required_for_passwords", 403, "The passwords of the branches of a package are taken only through HTTPS or from the computer of the server."),
    ("idempotency_conflict", 409, "The idempotency key was already used by this caller for a request with another body."),
    ("input_too_large", 413, "The files of a job are bigger than max_input_mib of the worker."),
    ("internal", 500, "A task of the server failed; the server is still up."),
    ("job_active", 409, "The job is running: stop it first."),
    ("jog_while_running", 409, "A job is running or held on the machine: stop it before a jog."),
    ("keepout_crossed", 422, "A move of the G-code program goes through a keep-out box of the machine or of the job: the detail names the box and the line."),
    ("keepout_unchecked", 422, "With keep-out boxes set, a line of the G-code program cannot be tested against them (another work system, a shifted zero, a move to a stored place, an arc outside the XY plane): the detail names the line."),
    ("laser_adjust_limit", 422, "A live adjustment of a laser job asks for more power, or a slower or a faster head, than the server or the machine allows for that job."),
    ("laser_adjust_off", 409, "The adjustment of a laser job that runs is off: laser_live_adjust is not on in server.cfg."),
    ("laser_estop_latched", 409, "An emergency stop latched the laser machine: nothing is prepared or started on it until an administrator releases it."),
    ("laser_feed_limit", 422, "A line of the G-code program asks for a cutting feed over max_feed_mm_min of the laser machine."),
    ("laser_position_changed", 409, "The head of the laser machine is more than 0.1 mm from where the job was analysed: no line of the job is sent, the server takes the position the controller reports and the job has to be prepared again."),
    ("laser_power_limit", 422, "The job asks for more power (S) than the limit of the laser machine (power_limit_pct of max_s) and the machine is set to reject it."),
    ("last_admin", 409, "The last administrator cannot be deleted, disabled or demoted."),
    ("local_only", 403, "While the server has no user, only the computer it runs on may make the first administrator."),
    ("locked", 423, "Somebody else is editing the project (its lock has not expired)."),
    ("machine_alarm", 409, "The machine is latched by an emergency stop (or in alarm): nothing is prepared, started or jogged until an administrator releases it."),
    ("machine_busy", 409, "A job is running on the machine."),
    ("machine_exists", 409, "A machine with this id already exists."),
    ("machine_limit_looser", 422, "A limit of a machine can only be made stricter through the API, and the value asked is looser than the one in force; to loosen it, stop the server and edit the file of the machines in its data folder."),
    ("machines_busy", 409, "A job is running: the update would restart the server and stop it."),
    ("missing_layer", 422, "The job brings no file, or the check needs a copper layer and none of the files is one."),
    ("motion_locked", 403, "A login of Studio has to type its password again before it moves a machine by hand or test-fires (POST /api/v1/auth/motion-unlock): it was never typed, or motion_unlock_s passed without use."),
    ("no_app_release", 404, "The server offers no Android app: the switch app_update_offer is off or no app has been installed from an upload."),
    ("no_backup_upload", 404, "There is no uploaded backup to restore."),
    ("no_head", 404, "The machine has no node of the drill head."),
    ("no_hole", 409, "The picture of the drill head shows no hole to calibrate with."),
    ("no_inspection", 404, "No quality check has been made on this machine since the server started."),
    ("no_project", 422, "The artifact a task works on does not exist or cannot be seen."),
    ("no_restart_waiting", 409, "No restart of the server waits for a confirmation."),
    ("no_work", 422, "The job has no holes, no paths and no lines to run."),
    ("node_certificate_changed", 409, "The node shows another certificate than the confirmed one: nothing was sent to it."),
    ("node_certificate_unconfirmed", 409, "The certificate of the node has not been confirmed by a person."),
    ("node_unreachable", 502, "The node did not answer or the connection was cut while the image was sent; the node keeps the firmware it runs."),
    ("node_update_disabled", 409, "The node does not take updates from the server: its panel has it off, or its firmware has no such thing."),
    ("node_update_off", 409, "Updating the firmware of the nodes is off: the switch node_update_enabled (the security page or server.cfg)."),
    ("node_update_refused", 502, "The node refused the update and keeps the firmware it runs."),
    ("node_versions_off", 501, "The versions of the firmware of the nodes are not read on this server (node_versions_enabled)."),
    ("not_cancellable", 409, "The job is neither ready nor running."),
    ("not_in_state", 409, "A job is held while it runs and resumed while it is held."),
    ("not_locked", 409, "The project has no lock to release."),
    ("not_pausable", 409, "This job cannot be held."),
    ("not_ready", 409, "The job already ran or is running."),
    ("not_running", 409, "The job is not running."),
    ("not_stopped", 409, "Only a cancelled or failed job can be gone on from."),
    ("not_supported", 501, "The plugin of the machine does not support this operation (for example, holding a drilling job), or its machines are made elsewhere."),
    ("nothing_staged", 409, "There is no checked image of this person waiting for this confirmation."),
    ("out_of_table", 422, "A hole or a path is outside the table of the machine."),
    ("out_of_travel", 422, "A move of the program or of a jog goes outside the travel of the machine (the machine's switch is on reject)."),
    ("outside_course", 422, "The work goes past the course of an axis (the machine's switch is on reject)."),
    ("paths_changed", 422, "The paths of a ready routing job, or the way its tools cut them (feed, depth, passes, speed of the spindle), are not the ones it showed (the tuning of the machine changed since it was made): the job now shows the new ones and starts when asked again."),
    ("phone_file_off", 409, "A program file from a phone is not taken for this machine: the switch of its kind is off, the kind is not CNC or laser, the machine can start its queue by itself, or a CNC machine has not its three travels set and refused."),
    ("phone_file_refused", 422, "A program file from a phone is refused: its name, its size or something it holds is not on the short list a phone may send."),
    ("phone_start_refused", 403, "A phone sets no CNC, laser or Bungard machine going: its CNC and laser files wait held, its Bungard jobs are prepared only, and a person starts them at Studio or at a panel. With auth_start_needs_station on a login that was not made at a registered station counts as a phone, whatever application it names, and such a login switches no heater or fan of a printer on and starts no job of a 3D printer; switching off and stopping stay open."),
    ("plugin_failed", 502, "The plugin or the machine behind it failed while doing this."),
    ("pnp_feeder_short", 409, "A part of the placement job is in no feeder of the pick-and-place machine, or the feeders hold fewer than the job needs while the machine requires the stock."),
    ("pnp_head_check_missing", 409, "The server asks for a passed check of the head before a pick-and-place job (pnp_head_check_required), and this machine has none."),
    ("pnp_head_outputs_off", 501, "The dispenser, the actuators and the check of a head node are switched off on this server (pnp_head_outputs_enabled)."),
    ("pnp_node_busy", 409, "A job runs on the machine of this head node, so nothing else is switched on."),
    ("pnp_node_disabled", 409,"The node of the pick-and-place machine is switched off, so it is not asked."),
    ("pnp_node_exists", 409, "A node with this id or this address is already registered."),
    ("pnp_node_not_ready", 409, "A node of this pick-and-place machine is silent, refuses the token, says it is safe or fails its own check, so the job does not start."),
    ("pnp_node_refused", 409, "The head node refused the order; the detail has the word it gave."),
    ("pnp_node_unreachable", 502, "The head node did not answer the order: look at the machine."),
    ("pnp_nodes_full", 409,"The list of the nodes of the pick-and-place machines is full (pnp_nodes_max)."),
    ("pnp_nodes_off", 501, "The nodes of the pick-and-place machines are switched off on this server (pnp_nodes_enabled)."),
    ("precondition_failed", 412, "The If-Match tag is not the one of the current version: read the file again before writing."),
    ("precondition_required", 428, "A write over an existing file needs If-Match with the tag (SHA-256) of the version it was made from."),
    ("printer_disconnected", 502, "The printer does not answer."),
    ("printer_exists", 409, "A printer with this id, this address or this serial is already registered."),
    ("printer_is_machine", 409, "This entry of the list of the printers is a machine of a plugin: it is changed and removed with the machines, not with the list."),
    ("printer_lan_off", 409, "The orders to Klipper and OctoPrint printers are off on this server (the switch printer3d_lan_enabled of server.cfg): their state is read and only pause, cancel, heaters off and the emergency stop are sent."),
    ("printer_latched", 409, "An emergency stop or a fault of a heater latched the printer: nothing is prepared, started or heated on it until an administrator releases it."),
    ("printer_untrusted", 502, "The certificate of the printer is not the pinned one, or none is pinned: the connection is refused."),
    ("printers_full", 409, "The list of the printers is full (printers_max)."),
    ("printers_off", 501, "The list of the printers is switched off on this server (printers_enabled)."),
    ("production_by_import", 422, "The branch production is written only by importing the return of a factory."),
    ("program_over_limit", 422, "A program for a 3D printer asks for a temperature or a feed over a limit of the machine, so the whole program is refused."),
    ("project_folder_off", 409, "The server lists no project files: the setting project_folder of server.cfg is empty."),
    ("project_folder_unreadable", 500, "The folder of the project files (project_folder) cannot be read."),
    ("project_quota", 507, "The project, the application or the store would pass its limit (project_max_mb, project_max_files, project_max_projects)."),
    ("question_changed", 409, "The question named in the answer is not the one the job asks now: read the job again."),
    ("question_required", 409, "The answer to a job names no question and the setting answer_needs_question asks for it."),
    ("queue_full", 429, "As many tasks are waiting or running as the server accepts (max_tasks)."),
    ("quota", 429, "The caller already has as many tasks waiting or running as one user may (tasks_per_user)."),
    ("record_conflict", 409, "The process changed since it was read, or the change touches a phase that has begun."),
    ("restart_changed", 409, "The restart to confirm is another one, or a job runs that was not shown: read GET /updates again."),
    ("revision_withdrawn", 409,"The file belongs to a withdrawn revision of a project: nothing new is made from it until the revision is restored."),
    ("schedule_off", 409, "Scheduled jobs are off: the switch job_schedule_enabled (the security page or server.cfg)."),
    ("sensor_fault", 409, "A heater reads below min_temp_c, which is a broken sensor: the printer was stopped and the machine is latched until an administrator releases it."),
    ("setting_not_stricter", 422, "This setting is a limit that a client may only make stricter (lower), and the value asked is higher than the one in force; raise it in server.cfg."),
    ("setting_not_writable", 422, "This setting is changed only in server.cfg or on the security page, not by the settings route."),
    ("settings_file", 409, "The file of the settings cannot be read, does not read as it stands, or cannot be written."),
    ("settings_write_off", 501, "Changing settings from a client is off: the switch settings_write of server.cfg, or a server not started from a file."),
    ("shares_off", 501, "Sharing is switched off on this server (shares_enabled)."),
    ("slice_failed", 502, "The program that slices did not give a result."),
    ("slice_limit", 422, "The object or the profile goes past a limit of the printer or of the slicer; nothing is cut down to fit."),
    ("slice_off", 404, "Slicing on the server is off: the switch slice of the security page is not on."),
    ("sources_admin_only", 403, "The file holds source code: only an administrator downloads it."),
    ("spindle_limit", 422, "The job asks for more than the spindle of the machine gives (the machine's switch is on reject)."),
    ("stale_authorization", 409, "The hash a person authorised, or the one a start names, is not the hash of the job as it is now, so nothing starts."),
    ("stale_parent", 409, "The revision does not follow the last one of the project: look at what changed first."),
    ("station_limit", 409, "The server already keeps as many registered stations as it may (256): remove one first."),
    ("storage", 500, "The data folder could not be written."),
    ("store", 500, "The inspection profile could not be saved."),
    ("store_full", 507, "The artifact store would pass artifact_store_gb."),
    ("task_active", 409, "The task has not finished: cancel it first."),
    ("tasks_off", 501, "The computing tasks are switched off on this server (tasks_enabled)."),
    ("temperature_over_limit", 422, "A target of temperature is over the limit of the heater (the profile of the model of the printer, or the limit set for the machine)."),
    ("test_fire_refused", 422, "A test fire asks for more power than test_fire_max_pct of the laser machine."),
    ("thermal_runaway", 409, "A heater is far from its target for too long or is past its limit: the printer was stopped and the machine is latched until an administrator releases it."),
    ("throttled", 429, "Too many wrong passwords, or too many tickets waiting: try again later."),
    ("token_needed", 422, "A node was given a new address without its token: the kept token is not sent to another address."),
    ("too_big", 422, "The request or the work is bigger than the server accepts (413 for a body over max_body_mb)."),
    ("too_many_clients", 429, "As many clients listen to the stream of events as events_clients_max allows."),
    ("too_many_holes", 422, "More holes than one inspection takes."),
    ("totp_already_enabled", 409, "Two-step sign-in is already on for this person."),
    ("totp_invalid", 401, "The code of the authenticator app, or the recovery code, is not right (403 on the routes of the account)."),
    ("totp_no_setup", 409, "There is no set-up of two-step sign-in waiting for its first code: it ran out after 10 minutes or was never started."),
    ("totp_not_enabled", 409, "Two-step sign-in is not on for this person."),
    ("totp_required", 401, "The password is right and this person signs in with a second step: send the login again with code."),
    ("totp_used", 401, "That code was used already: wait for the next one (403 on the routes of the account)."),
    ("unauthorized", 401, "The token is missing, not valid or has expired."),
    ("unit_unknown", 422, "A Gerber or Excellon file uses coordinates before it says its units."),
    ("unknown_artifact", 404, "There is no artifact with this id, or it belongs to somebody else."),
    ("unknown_catalog", 404, "There is no catalog with this name."),
    ("unknown_fabrication_branch", 404, "The name is not one of the six branches of manufacture."),
    ("unknown_fabrication_export", 404, "No package waits for its signature with this identifier (it expired, or is of somebody else)."),
    ("unknown_file", 404, "The project has no such file."),
    ("unknown_item", 404, "The catalog has no item with this name."),
    ("unknown_job", 404, "There is no job with this id."),
    ("unknown_kind", 422, "There is no such kind of task."),
    ("unknown_machine", 404, "There is no machine with this id."),
    ("unknown_plugin", 422, "There is no plugin of this kind."),
    ("unknown_pnp_node", 404, "There is no node of a pick-and-place machine with this id."),
    ("unknown_printer", 404, "There is no printer with this id in the list."),
    ("unknown_project", 404, "There is no project with this id, or it belongs to somebody else."),
    ("unknown_record", 404, "There is no process or material test with this id."),
    ("unknown_revision", 404,"There is no revision with this number in the project."),
    ("unknown_schedule", 404, "There is no scheduled job with that identifier (or it is somebody else's)."),
    ("unknown_session", 404, "There is no open login with this id, or it is not the caller's, or the login cannot be renewed any more."),
    ("unknown_station", 404, "There is no registered station with this id."),
    ("unknown_task", 404, "There is no task with this id, or it belongs to somebody else."),
    ("unknown_token", 404, "There is no token with this id."),
    ("unknown_tool", 422, "The job uses a tool that it does not describe."),
    ("unknown_update_node", 404, "There is no node to update with this id."),
    ("unknown_upload", 404, "There is no upload with this id, or it belongs to somebody else."),
    ("unknown_user", 404, "There is no user with this name."),
    ("unknown_version", 404, "The file has no such version (or it was dropped past project_versions_kept)."),
    ("update_node_exists", 409, "A node with this id or address is already registered, or the list of nodes to update is full."),
    ("update_pending", 409, "An update that restarts the server is waiting or running: no job is prepared, resumed or started until it ends, because the restart would stop it."),
    ("update_refused", 409, "The update helper refused the request."),
    ("update_upload_off", 409, "Uploading the files of a release is off: the switch update_allow_upload of the security page."),
    ("updates_off", 501, "The updates are not set up on this server (updates_dir)."),
    ("upload_conflict", 409, "A part carries other bytes than the ones already received at the same place."),
    ("upload_incomplete", 409, "Parts are still missing: the upload cannot be completed."),
    ("user_exists", 409, "A user with this name already exists."),
    ("voice_failed", 502, "The voice program of the server did not start, took longer than voice_timeout_s, failed or did not write a WAV file."),
    ("voice_off", 409, "The server has no voice: the switch voice_engine is off or voice_program is not set."),
    ("weak_confirm_required", 409, "The new value of the switch of security is looser than recommended: send confirm_weak: true to apply it."),
    ("weak_password", 422, "The password is not from 8 to 128 characters."),
    ("wrong_machine", 422, "The job is of a kind the machine does not take."),
    ("wrong_password", 403, "The password typed again in a login is not the one of its person; the login stays."),
];

/// The languages of the sentences of the warnings, in the order of the files of the suite.
pub const WARNING_LANGUAGES: &[&str] = &["en", "es", "de", "fr", "it", "ja", "zh", "pt-PT"];

/// A warning: its code and its sentence in each of `WARNING_LANGUAGES`.
pub struct Warn(pub &'static str, pub &'static [&'static str]);

/// The warnings of a routing or drilling view (`view.warnings[].code`), each with its sentence in the eight languages in the order of `WARNING_LANGUAGES`.
/// A warning is not a refusal: the job is planned, and the client shows the sentence. `tests/warnings.rs` reads the source of the plan and fails when a
/// warning is used that is not here or is here and no longer used, and writes `docs/warning-codes.json`.
pub const WARNINGS: &[Warn] = &[
    Warn("compensate_without_cutter", &[
        "The request asked to move the paths by the radius of the cutter, but the machine declares no cutter for them: nothing was moved and the paths are cut as sent.",
        "La petición pidió mover las trayectorias por el radio de la fresa, pero la máquina no declara fresa para ellas: no se movió nada y se cortan como se enviaron.",
        "Die Anfrage verlangte, die Bahnen um den Fräserradius zu versetzen, aber die Maschine gibt dafür keinen Fräser an: Nichts wurde versetzt, die Bahnen werden wie gesendet gefräst.",
        "La requête demandait de décaler les trajectoires du rayon de la fraise, mais la machine ne déclare pas de fraise pour elles : rien n'a été décalé et elles sont usinées telles qu'envoyées.",
        "La richiesta chiedeva di spostare i percorsi del raggio della fresa, ma la macchina non dichiara una fresa per essi: nulla è stato spostato e i percorsi sono fresati come inviati.",
        "リクエストはパスをカッターの半径だけずらすよう求めましたが、マシンにはそのカッターが宣言されていません。何もずらされず、パスは送信されたとおりに切削されます。",
        "请求要求按刀具半径偏移路径，但机器没有为其声明刀具：未做任何偏移，路径按发送的原样加工。",
        "O pedido solicitou deslocar as trajetórias pelo raio da fresa, mas a máquina não declara fresa para elas: nada foi deslocado e as trajetórias são cortadas como foram enviadas.",
    ]),
    Warn("cutter_paths_as_sent", &[
        "The machine declares a cutter, but the paths of the request were taken as sent and were not moved by its radius.",
        "La máquina declara una fresa, pero las trayectorias de la petición se tomaron como se enviaron y no se movieron por su radio.",
        "Die Maschine gibt einen Fräser an, aber die Bahnen der Anfrage wurden wie gesendet übernommen und nicht um seinen Radius versetzt.",
        "La machine déclare une fraise, mais les trajectoires de la requête ont été prises telles qu'envoyées et n'ont pas été décalées de son rayon.",
        "La macchina dichiara una fresa, ma i percorsi della richiesta sono stati presi come inviati e non spostati del suo raggio.",
        "マシンにはカッターが宣言されていますが、リクエストのパスは送信されたまま使われ、その半径ぶんのずらしは行われていません。",
        "机器声明了刀具，但请求中的路径按发送的原样使用，没有按其半径偏移。",
        "A máquina declara uma fresa, mas as trajetórias do pedido foram tomadas como enviadas e não foram deslocadas pelo seu raio.",
    ]),
    Warn("far", &[
        "The work lies far from the corner of the table.",
        "El trabajo está lejos de la esquina de la mesa.",
        "Die Arbeit liegt weit von der Ecke des Tisches entfernt.",
        "Le travail est loin du coin de la table.",
        "Il lavoro si trova lontano dall'angolo del piano.",
        "作業はテーブルの隅から遠く離れています。",
        "工件离工作台的角很远。",
        "O trabalho está longe do canto da mesa.",
    ]),
    Warn("out_of_course", &[
        "The work goes past the course of an axis.",
        "El trabajo sobrepasa el recorrido de un eje.",
        "Die Arbeit überschreitet den Verfahrweg einer Achse.",
        "Le travail dépasse la course d'un axe.",
        "Il lavoro supera la corsa di un asse.",
        "作業が軸のストロークを超えています。",
        "工件超出了某个轴的行程。",
        "O trabalho ultrapassa o curso de um eixo.",
    ]),
    Warn("rack_needs_v2", &[
        "A rack was sent without request_version 2, so it was left out.",
        "Se envió un almacén de herramientas sin request_version 2, así que se omitió.",
        "Ein Werkzeugmagazin wurde ohne request_version 2 gesendet und deshalb weggelassen.",
        "Un magasin d'outils a été envoyé sans request_version 2 ; il a été ignoré.",
        "Un magazzino utensili è stato inviato senza request_version 2 ed è stato omesso.",
        "request_version 2 なしでラックが送信されたため、無視されました。",
        "发送刀库时未带 request_version 2，因此已忽略。",
        "Foi enviado um armazém de ferramentas sem request_version 2, por isso foi ignorado.",
    ]),
    Warn("rack_no_changer", &[
        "The machine has no automatic tool changer, so the rack was left out.",
        "La máquina no tiene cambiador automático de herramientas, así que se omitió el almacén.",
        "Die Maschine hat keinen automatischen Werkzeugwechsler, deshalb wurde das Magazin weggelassen.",
        "La machine n'a pas de changeur d'outils automatique ; le magasin a été ignoré.",
        "La macchina non ha un cambio utensile automatico, quindi il magazzino è stato omesso.",
        "マシンに自動工具交換装置がないため、ラックは無視されました。",
        "机器没有自动换刀装置，因此已忽略刀库。",
        "A máquina não tem trocador automático de ferramentas, por isso o armazém foi ignorado.",
    ]),
    Warn("rack_unknown_field", &[
        "The rack has a field this server does not know, so it was left out (the name is in detail).",
        "El almacén tiene un campo que este servidor no conoce, así que se omitió (el nombre está en detail).",
        "Das Magazin hat ein Feld, das dieser Server nicht kennt, und wurde weggelassen (der Name steht in detail).",
        "Le magasin a un champ que ce serveur ne connaît pas ; il a été ignoré (le nom est dans detail).",
        "Il magazzino ha un campo che questo server non conosce, quindi è stato omesso (il nome è in detail).",
        "ラックにこのサーバーが知らないフィールドがあるため無視されました(名前は detail にあります)。",
        "刀库含有本服务器不认识的字段，因此已忽略(名称见 detail)。",
        "O armazém tem um campo que este servidor não conhece, por isso foi ignorado (o nome está em detail).",
    ]),
    Warn("request_version_newer", &[
        "The request is of a newer version than this server knows: what it does not know was left out.",
        "La petición es de una versión más nueva que la que conoce este servidor: lo que no conoce se omitió.",
        "Die Anfrage hat eine neuere Version, als dieser Server kennt: Unbekanntes wurde weggelassen.",
        "La requête est d'une version plus récente que celle que ce serveur connaît : ce qu'il ne connaît pas a été ignoré.",
        "La richiesta è di una versione più recente di quella che questo server conosce: ciò che non conosce è stato omesso.",
        "リクエストはこのサーバーが知っているより新しいバージョンです。未対応の部分は無視されました。",
        "请求的版本比本服务器所知的更新：不认识的部分已忽略。",
        "O pedido é de uma versão mais recente do que este servidor conhece: o que não conhece foi ignorado.",
    ]),
    Warn("scale", &[
        "The work looks scaled by an unusual factor.",
        "El trabajo parece tener una escala poco habitual.",
        "Die Arbeit scheint mit einem ungewöhnlichen Faktor skaliert zu sein.",
        "Le travail semble avoir une échelle inhabituelle.",
        "Il lavoro sembra avere una scala insolita.",
        "作業が通常でない倍率で拡大縮小されているようです。",
        "工件的缩放比例似乎不寻常。",
        "O trabalho parece ter uma escala pouco habitual.",
    ]),
    Warn("tiny", &[
        "The work is very small: check the unit and the scale.",
        "El trabajo es muy pequeño: revisa la unidad y la escala.",
        "Die Arbeit ist sehr klein: Einheit und Maßstab prüfen.",
        "Le travail est très petit : vérifiez l'unité et l'échelle.",
        "Il lavoro è molto piccolo: controlla l'unità e la scala.",
        "作業が非常に小さいです。単位と倍率を確認してください。",
        "工件非常小：请检查单位和比例。",
        "O trabalho é muito pequeno: verifique a unidade e a escala.",
    ]),
    Warn("too_big", &[
        "The work is bigger than the table of the machine.",
        "El trabajo es más grande que la mesa de la máquina.",
        "Die Arbeit ist größer als der Tisch der Maschine.",
        "Le travail est plus grand que la table de la machine.",
        "Il lavoro è più grande del piano della macchina.",
        "作業がマシンのテーブルより大きいです。",
        "工件比机器的工作台大。",
        "O trabalho é maior do que a mesa da máquina.",
    ]),
    Warn("units_supposed", &[
        "The drill file does not say its unit: its numbers were read with the chosen format.",
        "El archivo de taladrado no indica su unidad: sus números se leyeron con el formato elegido.",
        "Die Bohrdatei nennt ihre Einheit nicht: Ihre Zahlen wurden im gewählten Format gelesen.",
        "Le fichier de perçage n'indique pas son unité : ses nombres ont été lus dans le format choisi.",
        "Il file di foratura non indica la sua unità: i numeri sono stati letti con il formato scelto.",
        "ドリルファイルに単位が記載されていないため、数値は選択した形式で読み取られました。",
        "钻孔文件未注明单位：其数值按所选格式读取。",
        "O ficheiro de furação não indica a sua unidade: os números foram lidos no formato escolhido.",
    ]),
];

/// The warnings as the clients read them: a list of `{code, message: {en, es, ...}}` in the order of the codes.
pub fn warnings_json() -> serde_json::Value {
    serde_json::Value::Array(
        WARNINGS
            .iter()
            .map(|Warn(code, sentences)| {
                let message: serde_json::Map<String, serde_json::Value> = WARNING_LANGUAGES
                    .iter()
                    .zip(sentences.iter())
                    .map(|(lang, text)| ((*lang).to_string(), serde_json::json!(text)))
                    .collect();
                serde_json::json!({ "code": code, "message": message })
            })
            .collect(),
    )
}

/// Whether `code` is a warning of the catalog.
pub fn known_warning(code: &str) -> bool {
    WARNINGS.iter().any(|Warn(c, _)| *c == code)
}

/// Whether `code` is in the catalog.
pub fn known(code: &str) -> bool {
    ALL.iter().any(|(c, _, _)| *c == code)
}

/// The catalog as the clients read it: a list of `{code, status, description}` in the order of the codes.
pub fn json() -> serde_json::Value {
    serde_json::Value::Array(
        ALL.iter()
            .map(|(code, status, description)| {
                serde_json::json!({ "code": code, "status": status, "description": description })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_supposed_unit_is_not_told_as_one_format() {
        let all = warnings_json().to_string();
        for named in ["read as mils", "milésimas de pulgada", "als Mil "] {
            assert!(!all.contains(named), "{named}");
        }
    }

    #[test]
    fn the_codes_are_sorted_and_not_repeated() {
        for pair in ALL.windows(2) {
            assert!(pair[0].0 < pair[1].0, "{} before {}", pair[0].0, pair[1].0);
        }
        for (code, status, description) in ALL {
            assert!(code.chars().all(|c| c.is_ascii_lowercase() || c == '_'));
            assert!((400..600).contains(status), "{code}");
            assert!(description.ends_with('.'), "{code}");
        }
        assert!(known("unauthorized") && !known("made_up"));
    }
}
