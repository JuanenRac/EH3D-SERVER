# Running the server

## Build

The server uses the libraries of EH3D-COMMON, EH3D-CORE-LIBS, EH3D-DRILLPRO and EH3D-ROUTEPRO, so the five repositories sit next to each other (`Cargo.toml` names the paths; the commit of each that a release is built with is in `.github/workflows/release-binaries.yml`):

```text
EH3D-COMMON/
EH3D-CORE-LIBS/
EH3D-DRILLPRO/
EH3D-ROUTEPRO/
EH3D-SERVER/
```

`build.bat` (Windows) or `./build.sh` (Linux) runs `cargo build --release`; the program is `target/release/eh3d-server`. `cargo test` runs the unit tests and the tests of the interface, which use the simulator. On a CM5 (aarch64 Linux) build it on the machine itself, or cross-compile with the target `aarch64-unknown-linux-gnu`; nothing needs the serial-port library to be built with system packages.

## Settings

`server.cfg` (or the file given with `--config`) holds `listen` (by default `127.0.0.1:18200`: this computer only, see "Reaching the server from the network" below), `network_open`, `data_dir`, `session_hours`, `max_body_mb`, `keep_jobs` and the settings of G-code jobs (`gcode_finish_wait_s`, `grbl_line_timeout_s`, `grbl_homing_timeout_s`, `grbl_jog_timeout_s`), `resume_margin_lines` (16), the settings of a stop and of going on after it (`grbl_stop_wait_s` 3, `resume_safe_z_mm` 5, `resume_spindle_wait_s` 3, `resume_plunge_feed_mm_min` 100, `resume_position_tolerance_um` 50), `grbl_spindle_stop_on_pause` (off: with it on, a pause of a GRBL machine also stops the spindle and the coolant with the safety door byte `0x84` until the job goes on; not tried on a real machine), `grbl_laser_pause_confirm` (on: on a machine with `tool_head: "laser"` the end of an operator's pause takes a second, named confirmation before the beam goes on again; `docs/API.md`; tried on the simulator only), `answer_needs_question` (on: a `confirm` or `resume` of a job has to name the question it answers, `docs/API.md`; turn it off only for a program of an earlier version), `laser_vector_bridges` (off: with it on, a cut operation of a vector job of a laser may leave tabs or a perforation whole, `docs/MACHINE_PLUGINS.md`), `laser_vector_shape` (off: with it on, a vector job of a laser may ask for a kerf in its cuts and a hatch in its engravings, `docs/MACHINE_PLUGINS.md`; not tried on a machine), `laser_live_adjust` (off: with it on, a person may change the power and the speed of a laser job that runs through `POST /api/v1/work/machines/{id}/laser/adjust`, never past `laser_live_adjust_power_max_pct`, 100 to 200, 100 by default so that it only lowers, nor past the limits of the machine, and never under `laser_live_adjust_speed_min_pct`, 10 to 100, 100 by default so that it only raises; neither was tried on a machine), `local_until_setup` (off: with it on, a server that has no user yet answers only 127.0.0.1, so the first administrator is made from the computer itself), `url_token` (off) and `login_ip_limit` (10, 0 turns it off; behind a reverse proxy see `trust_forwarded_for` below); the switches `exit_on_panic` (on: a thread that panics stops the machines and the server exits, so that systemd starts it again), `trust_forwarded_for` (off), `persist_sessions` (off), `token_default_days` (90: a token of a program made without `days` expires after 90 days; 0 for no expiry), `auth_start_needs_station` (on; with it on, only a login made at a registered station or a token of a program with the scope by name sets a machine that moves going, `docs/AUTH.md`), `phone_deadman_ms` (500, 100 to 2000) and `phone_hold_max_s` (60, 5 to 600) for moving a machine by hand from a phone or from Studio, `docs/MACHINE_PLUGINS.md`, `motion_unlock_s` (300, 30 to 1800: how long the password Studio asks for before it moves a machine lasts without use, `docs/AUTH.md`), `plain_http_private_only` (on: without HTTPS the server answers only addresses of the local network, see "HTTPS" below), `studio_csp` (on: the pages of Studio are served with a Content-Security-Policy), `events_ping_s` (30) and `events_idle_s` (90) for the websocket, and `audit_file` and `job_log` (on) with `log_max_kb` (1024) for the records described under "What the server records"; see `server.cfg.example`. The default port is **18200**, which is not one of ARMOR's (18080 to 18090) nor HYDRA-UMC's, so the three servers can share the CM5.

## Reaching the server from the network

By default the server listens on `127.0.0.1:18200`, this computer only: nothing else on the network can reach it, and so a fresh install is not exposed. The nodes, the programs and the apps of other computers, and the browser of another computer need it to listen on the network. Do one of these:

* write `listen = 0.0.0.0:18200` in `server.cfg` (every address of the computer; or the address of one network card, such as `listen = 192.0.2.10:18200`). An address written on purpose is never narrowed. A CM5 that serves the nodes of a workshop needs this line, or the switch below, in its `server.cfg`: a server that had no `listen` line and was reached from the network before must have one now.
* or turn on the switch `network_open` of the security page of Studio (`PUT /api/v1/auth/policy`, `{"key": "network_open", "value": true, "confirm_weak": true}`; or `network_open = true` in `server.cfg`). While `listen` is an address of this computer, the server then listens on every address of the computer with the same port. The change is kept in `policy.json` and read when the server starts, so restart the service after it (`GET /api/v1/auth/policy` lists it in `restart_required`). Reached from the network without HTTPS the logins travel in clear text: see "HTTPS" below.

Before the first start on a computer that is reached from the network, make the first administrator from that computer itself (while there is no user the server answers only 127.0.0.1 by itself as soon as `network_open` is on or `listen` is a network address; `local_until_setup = true` applies it always and `local_until_setup = false` turns it off on purpose).

## Finding the server on the network

The programs and the apps of the workshop can find the server by name instead of by address if the server announces itself on the local network (mDNS, the service `_eh3d._tcp`). It is **off by default** and nothing is announced until you turn it on:

* the switch `mdns_announce` of the security page of Studio (`PUT /api/v1/auth/policy`, `{"key": "mdns_announce", "value": true, "confirm_weak": true}`), or `mdns_announce = true` in `server.cfg`. It takes effect at once, in both directions; turning it off sends a goodbye so that the others forget the server. `mdns_name` is the name of the instance (up to 63 characters, no dots; empty: `EH3D Server` and the name of the computer).
* **only HTTPS is announced**: it needs the proxy of "HTTPS" below, `tls_cert_file` naming its certificate and `mdns_https_port` its port (443 by default, 0 announces nothing). The plain HTTP port of `listen` is never announced, so no password goes in clear text because of a server that was found. The server may then listen on this computer only, which is what HTTPS asks for. The announcement says `scheme=https`, and the phone apps fill in an `https://` address from it. A desktop program that does not read it gets `address:443` and needs `https://` written in front.
* what is announced is only what the server knows: the port of the proxy, the version, the path of the interface (`/api/v1`) and the IPv4 address of this computer when one can be told (the address named in `listen`, or the one the system uses to reach the local network). A computer with no address that can be told announces none. The server answers the questions about `_eh3d._tcp.local`, about its own instance and about its host name, at most twenty answers a second, to packets of at most 1500 bytes; everything else is ignored.
* the server answers with plain `std` sockets on UDP port 5353 and does not take the port from another program. If Avahi (or another responder) owns it, the server says so in its log and tries again every half minute; publish the same service with Avahi instead: copy `deploy/eh3d-server.avahi.service` to `/etc/avahi/services/eh3d-server.service` once the HTTPS proxy is in place, change the port if the proxy uses another than 443, and leave `mdns_announce` off. Avahi reads the file by itself.
* the CM5 is not touched by this change: the switch stays off until an administrator turns it on.

## First start

The server prints a set-up code on its console while it has no user:

```text
SETUP: this server has no user yet. Make the administrator with POST /api/v1/setup and the set-up code 12345678
```

```bash
curl -X POST http://cm5:18200/api/v1/setup -H 'content-type: application/json' \
     -d '{"code":"12345678","name":"juan","password":"a-long-password"}'
```

Then log in, add the machine (`docs/API.md`) with the address and the token of its node, and make a token for each program that will send jobs.

## On the CM5, as a service

One command does the whole installation from an unpacked release (verify it first, see "The first installation by hand") or from a build of your own:

```bash
sudo python3 deploy/eh3d-install.py install                          # from a build: --binary target/release/eh3d-server
```

It makes the account and the folders, copies the program, the units and the scripts of the nightly copy and of the updates, writes `server.cfg` only when there is none, turns them on, installs `unattended-upgrades` so that the security updates of the system are applied by themselves (the computer never restarts by itself; `--no-security-updates` leaves the system as it is) and waits for `GET /api/v1/health` to answer. The firewall is off unless you ask: `--firewall` (or a yes to the question at a terminal) installs `ufw`, allows SSH (port 22), 443, 18200 and 5353/udp (mDNS) and turns it on; `uninstall` leaves it on (`sudo ufw disable` turns it off). It can be run again; a server that is running is not restarted, because a restart stops the machines. The name of your file of signers, the HTTPS proxy and the passphrase of the copies stay yours to set up. `sudo python3 deploy/eh3d-install.py uninstall` removes the program and the units and keeps the data, the settings and the copies. The script is tried by `tests/test_deploy_files.py` with stand-ins; it has not been run on a real computer.

A server that hangs without ending is not started again unless the two `Watchdog` lines of `eh3d-server.service` are turned on (`sudo systemctl edit eh3d-server`, or take out the `#` and reload). They are off from the factory: a program that is stuck may not be able to stop its machines, so decide it for your own machines. With `WatchdogSec` alone systemd ends a silent server with `SIGABRT`, which stops no machine. No software stops the machines of a server that was killed, crashed or lost its power: that takes the button of the machine and the time limits of the nodes.

The same by hand:

```bash
sudo useradd --system --home /var/lib/eh3d-server eh3d
sudo install -d -o eh3d /var/lib/eh3d-server /etc/eh3d-server /opt/eh3d-server
# the unit names this folder in ReadWritePaths: systemd does not start the service while it is missing
sudo install -d -o eh3d /var/lib/eh3d-updates
sudo install target/release/eh3d-server /opt/eh3d-server/
sudo install -m 600 -o eh3d server.cfg /etc/eh3d-server/server.cfg     # with data_dir = /var/lib/eh3d-server
sudo install deploy/eh3d-server.service /etc/systemd/system/
sudo systemctl enable --now eh3d-server
```

The unit stops the running jobs when the service stops (`systemctl stop` sends SIGTERM and the server stops the machines first, as it does on Ctrl-C; it has 90 seconds, more than the longest `grbl_stop_wait_s`): drilling, G-code, laser, CNC and the other jobs of the machine plugins, but **not a 3D printer, which goes on with its print**. From that moment nothing is started or resumed. The unit also restarts the server if it dies, and keeps it from writing anywhere but its data folder, the folder of the updates and the folder of its settings (`/etc/eh3d-server`, so that a client can change a setting of `server.cfg`, see below). It is also hardened: the files it writes can be read by its user only (`UMask=0077`), it belongs to the group `dialout` so it can open the serial ports of GRBL controllers, it cannot see the home folders, change the kernel, take new privileges or open sockets other than IP and unix ones. `PrivateDevices` is left off on purpose, because a controller on `/dev/ttyUSB0` is a device. If your system has no group `dialout`, change `SupplementaryGroups` to the group that owns the serial ports. A panic of one thread does not leave the server half dead: a lock that the panic left poisoned is taken over again and `GET /api/v1/health` says `degraded` from then on, which is the signal to look at the journal and restart.

### Changing settings from a client

`PUT /api/v1/settings/values` (`docs/API.md`) writes `server.cfg`, so the account of the server has to be able to write the file and its folder (a temporary file and the copy `server.cfg.bak` are made next to it). The unit of this repository allows it with `ReadWritePaths=/var/lib/eh3d-server /var/lib/eh3d-updates /etc/eh3d-server` and nothing else of the system is opened (`ProtectSystem=strict`, `ProtectHome`, `NoNewPrivileges` and the rest stay as they are). The folder and the file have to belong to the account of the server, as the commands above make them (`install -d -o eh3d ...` and `install -m 600 -o eh3d server.cfg ...`); a file that belongs to root is refused with `409 settings_file` and nothing is changed.

A service installed with an older copy of the unit (one that has `ReadWritePaths` without `/etc/eh3d-server`) is brought up to date with:

```bash
sudo install -d -o eh3d /var/lib/eh3d-updates
sudo install deploy/eh3d-server.service /etc/systemd/system/
sudo chown eh3d /etc/eh3d-server /etc/eh3d-server/server.cfg
sudo systemctl daemon-reload
sudo systemctl restart eh3d-server
```

If you want to keep the old unit as it is, the same thing is a drop-in made with `sudo systemctl edit eh3d-server`: a line `ReadWritePaths=/etc/eh3d-server` under `[Service]` adds the folder to the ones the unit has. This lets the process of the server rewrite its own settings, so keep `settings_write = false` in `server.cfg` if you do not want the clients to change them (the route then answers `501 settings_write_off`). A change takes effect at the next restart of the service.

A client can change only a few settings: the harmless ones, and the limits, only to a stricter value (a lower ceiling than the one in force; a looser one is refused with `422 setting_not_stricter`). Loosening a limit is done by hand in `server.cfg`, as before.

## HTTPS

The server does not terminate TLS: put Caddy in front of it, with a fixed certificate of its own. It needs no domain and no internet, which fits a machine in a workshop. The file to copy is `deploy/Caddyfile.example` and the certificate is made by `deploy/eh3d-cert.sh` (it needs `openssl`).

The certificate is self-signed, ECDSA P-256, valid 825 days, and every renewal uses the same key. The devices pin it instead of trusting an authority: a certificate that changes by itself (such as the 12 hour one of Caddy's `tls internal`) breaks every pairing.

1. In `server.cfg` make the server listen only on this computer, so that the only door from the network is the proxy: `listen = 127.0.0.1:18200` (the default; do not write `0.0.0.0` and keep `network_open` off).
2. Install Caddy (`sudo apt install caddy`) and make the certificate with the name and the fixed address the devices will type: `sudo sh deploy/eh3d-cert.sh cm5.local 192.0.2.10`. It writes `/etc/caddy/eh3d.key` and `/etc/caddy/eh3d.crt` and a copy in `/etc/eh3d-server/eh3d.crt`, and prints the fingerprint, the pin of the key and the text of the pairing code (`eh3d-pin:...`). Keep a private copy of `eh3d.key`.
3. Copy `deploy/Caddyfile.example` to `/etc/caddy/Caddyfile`, put the same name and address, and `sudo systemctl reload caddy`. Write `tls_cert_file = /etc/eh3d-server/eh3d.crt` in `server.cfg` and restart the server.
4. Pair each device:
   * **Phones:** in Studio, page Security, "Keys", show the QR code and scan it from the app (on its first screen, once the `https://` address is written, or under More).
   * **Screens of the machines:** `server_tls = on`, `server_port = 443` and `server_pin` with the pin of the key.
   * **Watch and desktop programs:** `server_address = https://...` and `server_tls_pin` with the fingerprint.
   * **A browser:** open `https://cm5.local/` and add `eh3d.crt` to the trusted certificates of that computer, or accept the warning after comparing the fingerprint. A self-signed certificate that is not an authority cannot be given full trust on every phone browser; the apps do not need it.
5. Close the old port to the network (the line of step 1 does it) and change the address in the programs and the apps from `http://cm5:18200` to `https://cm5.local`.

**Renewal** (before the 825 days end; `GET /auth/keys` and the script tell the fingerprint): run the same command of step 2 again and `sudo systemctl reload caddy`. The key stays, so phones and screens need nothing; the watch and the desktop programs need the new fingerprint. A lost or leaked key means a new one (move `eh3d.key` and `eh3d.crt` away, run the script, pair everything again).

None of this has been tried on a real installation or a real device: the script is checked by the tests, and the way each app accepts the certificate is still to be seen on a phone.

With `plain_http_private_only` on (the default) the server answers plain HTTP only to this computer and to the addresses of a private network (10/8, 172.16/12, 192.168/16, 100.64/10 of a VPN, link-local, and their IPv6 equivalents); any other address gets `403 https_required`, because its password and its token would travel in the clear. Through the proxy every connection comes from this computer, so it is always answered. Every answer carries `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY` and `Referrer-Policy: no-referrer`; the pages of Studio also carry a Content-Security-Policy that admits only what comes from the server itself (`studio_csp`, on).

Behind the proxy every connection reaches the server from `127.0.0.1`, so `login_ip_limit` (wrong passwords counted by address) would count all the people together. Either set `login_ip_limit = 0` (the slowdown of wrong passwords by name stays) or set `trust_forwarded_for = true`: then, and only on a connection that comes from `127.0.0.1`, the address that the proxy put last in `X-Forwarded-For` is the address of the client for the limit and for the audit (Caddy sets the header itself; what a client writes before it is ignored). A connection from any other address is never believed, whatever the header says. The configuration is written down and checked by `tests/test_deploy_files.py`, but it has not been run on the CM5: nothing of this has been tested on a real installation.

## Backups

The data folder is the whole memory of the server. A systemd timer copies it every night to `/var/backups/eh3d-server` as one `.tar.gz` (readable by its owner only, checked by reading it back, the files that are being written left out) and keeps the newest 14:

```bash
sudo install -d -o eh3d -m 700 /var/backups/eh3d-server
sudo install -d /usr/local/lib/eh3d
sudo install deploy/eh3d-backup.py /usr/local/lib/eh3d/
sudo install -m 644 deploy/backup.cfg.example /etc/eh3d-server/backup.cfg      # source, dest, keep
sudo install deploy/eh3d-backup.service deploy/eh3d-backup.timer /etc/systemd/system/
sudo systemctl daemon-reload && sudo systemctl enable --now eh3d-backup.timer
sudo systemctl start eh3d-backup.service && ls -l /var/backups/eh3d-server       # one now, to see it works
```

To restore: stop the server (`sudo systemctl stop eh3d-server`), run `sudo /usr/local/lib/eh3d/eh3d-backup.py --config /etc/eh3d-server/backup.cfg --restore /var/backups/eh3d-server/eh3d-data-....tar.gz --server-stopped` and start the server. The copy is unpacked whole first, so a damaged one changes nothing; the data there was is moved aside (`eh3d-server.before-restore-<date>`), never removed, and the restored files are given to the owner of the old folder. Not tried on a server. **Encrypt the copies.** They hold the password hashes, the tokens of the nodes and the secrets of the second step. With `passphrase_file = /etc/eh3d-server/backup.passphrase` in `backup.cfg` each copy is encrypted with `gpg` (AES-256, `.tar.gz.gpg`) and no copy in clear is left; without it each run says the copy is not encrypted. Make the file with `sudo sh -c 'umask 077; openssl rand -base64 32 > /etc/eh3d-server/backup.passphrase'` and `sudo chown eh3d /etc/eh3d-server/backup.passphrase`, and keep the passphrase somewhere else too: without it a copy cannot be restored. The same command restores an encrypted copy. Keep the copies as private as the data. A copy on the same disk does not protect against the disk: copy them elsewhere too. `python3 -I tests/test_backup.py` tests the script without systemd.

**A copy that stops being made is said.** When the newest copy is more than 48 hours old, `GET /api/v1/system/health` warns with `backup_old` (`journalctl -u eh3d-backup` says why).

**Building the computer again.** Only the programs of EH3D can be put back to the version before; the system itself cannot. If an update of the system leaves the computer not starting, write a new card or disk with Debian, install the server (above), stop it, restore the newest copy and start it. So the copies, and their passphrase, have to be somewhere else than this computer.

**The disk is not encrypted.** Whoever takes the computer or its disk can read the users, the tokens of the nodes and the jobs: keep it where only you reach it, and encrypt every copy that leaves it.

**SSH.** Nothing of EH3D changes how SSH is set up. To let in only keys: put your key on the computer (`ssh-copy-id`), check that you get in with it, then write `PasswordAuthentication no` and `PermitRootLogin no` in `/etc/ssh/sshd_config.d/10-keys-only.conf` and run `sudo systemctl reload ssh`. Keep one session open until a new one has worked.

**An encrypted copy from Studio.** With the switch `backup_enabled` on (the security page of Studio, an administrator, or `backup_enabled = true` in `server.cfg`) an administrator can also download an encrypted backup of the data folder and restore it, without a shell (see `docs/API.md`). The copy of the timer above is encrypted only with `passphrase_file` (above). A restore takes effect at the next start: `sudo systemctl restart eh3d-server`.

### Who can read the data folder

The data folder holds password hashes, tokens and keys. On Linux the files that the server writes are readable only by its account. On Windows the files take the permissions of the folder: a data folder that the server creates is closed to every account but its owner, the system and the administrators. A folder that already existed (also one made by an earlier version) is not changed; to close it, stop the server and run, in a console of an administrator, with the path of your folder:

```bat
icacls C:\eh3d\data /reset /T
icacls C:\eh3d\data /inheritance:r /grant:r *S-1-3-4:(OI)(CI)F *S-1-5-18:(OI)(CI)F *S-1-5-32-544:(OI)(CI)F
```

`S-1-3-4` is the owner of each file: if the server runs as a service under an account that does not own the files of the folder, add that account to the second command.

## The pages of Studio

`studio_dir = /opt/eh3d-studio` in `server.cfg` makes the server serve the built pages of EH3D-STUDIO (the contents of its release package, or the folder `build/web` of a build of your own) at `/` of the same address, so the configuration panel opens at `http://cm5:18200/` with no other server and no cross-origin setting. The API stays under `/api/v1/`.

## Safety of the deployment

- The server is for the house or a VPN into it. It does not terminate TLS: put the proxy of the HTTPS section in front before anything outside the network reaches it.
- The limits of a machine can only be made stricter through the API, also after deleting it and making it again. To loosen one, stop the server (`systemctl stop`), edit `machines.json` or `work-machines.json` of the data folder (for a deleted machine, remove its entry from `removed-machine-limits.json`) and start it again.
- The data folder holds the users (Argon2 hashes), the tokens (SHA-256 hashes), the machines with the tokens of their nodes, and the jobs. Back it up (see Backups) and keep it private.
- A job never starts by itself, and the node stops on its own when its link goes quiet (unless its setting for finishing a held job is on), so a crashed server does not leave a machine moving.

## What the server records

Three records, all in the data folder or the journal, and none of them holds a password, a token or a part of one:

- **The audit** is a line for each thing somebody did: `event=login who=ana role=operator ip=10.0.0.7`, `login_failed`, `setup`, `logout`, `password_changed`, `job_create`, `job_start`, `job_confirm`, `job_pause`, `job_resume`, `job_cancel`, `job_delete`, `job_end` (how it ended and who stopped it), `machine_stop`, `machine_add`, `machine_update`, `machine_delete`, `spindle_update`, `user_add`, `user_update`, `user_delete`, `token_add`, `token_delete`, `update_check`, `update_apply`, `update_undo`, `update_restart`, `update_clear_history` and `panic`. It goes to the console, so `journalctl -u eh3d-server | grep event=job_` is the history of the workshop, and, with `audit_file = true`, to `audit.jsonl` (one JSON object per line, with the time in `t`).
- **The log of the jobs**, `eh3d-jobs.log`, has a line when a job starts (the job, its machine and how it is reached, who asked for it and who started it, a short hash and the size of the request so that two runs of the same file can be told from two different files, the holes or paths, the items, the estimate) and a line when it ends (`result`, `message`, how far it got, who stopped it, and the real duration against the estimate). It is plain text for whoever has to find out why a job failed.
- **Who started and who stopped a job** are `started_by` and `stopped_by` in the job itself (`GET /api/v1/jobs`), so the Studio and the apps show them.

`audit.jsonl` and `eh3d-jobs.log` are set aside as `<name>.1` at `log_max_kb` kilobytes, so they cannot fill the card: the job log keeps that one older copy, the audit four. The data folder backup (below) includes them.

## Health check

`GET /api/v1/health` needs no login and says the name, the version, `api_revision` (the revision of the interface of `docs/API.md`) and `status`: `ok`, or `degraded` when the data folder does not take a file (a full or read-only disk) or a thread panicked while it held a lock. Whoever is logged in also gets `uptime_s`, `storage`, `recovered_locks` and `features` (serial port support, the Studio, the updates, `url_token`, `local_until_setup`, `trust_forwarded_for`, `exit_on_panic`, `persist_sessions`). A monitor can poll it and alert on anything but `ok`.

## Updates from GitHub

With `updates_dir` in `server.cfg` the Studio (Updates page, for an administrator) checks the releases of GitHub for newer versions of the server and of the Studio and updates them. The server does not talk to GitHub and does not replace itself: it leaves a request in a shared folder, and a small helper started by systemd does the rest.

```bash
sudo install -d -o eh3d /var/lib/eh3d-updates                      # the shared folder: updates_dir = /var/lib/eh3d-updates
sudo install -d /usr/local/lib/eh3d
sudo install deploy/eh3d-update.py /usr/local/lib/eh3d/
sudo install deploy/eh3d-update.service deploy/eh3d-update.path deploy/eh3d-update-recover.service /etc/systemd/system/
sudo systemctl daemon-reload && sudo systemctl enable --now eh3d-update.path
```

Before it replaces the server, the helper copies the data with `/usr/local/lib/eh3d/eh3d-backup.py` (installed above with the daily copies) as the user `eh3d`; a copy that fails stops the update with nothing changed. Without that script no copy is made, and the log of the update says so. `{"settings": {"backup_before_update": false}}` in the file of `--config` turns it off. Putting the version before back does not restore the data.

The helper runs as root (it replaces `/opt/eh3d-server` and `/opt/eh3d-studio` and restarts the service), takes the file of the release (`eh3d-server-VERSION-linux-ARCH.tar.gz`, `eh3d-studio-VERSION.tar.gz`), checks it against the SHA-256 that the release publishes beside it, refuses an archive with names outside its folder, and keeps the old folder as `.previous` so that a bad update can be put back by hand. After the restart of the server the helper asks a few times whether the service is up: a version that does not stay up is moved aside (`.failed`), the one before is put back and started, and the status says so. A power cut in the middle of the change can leave `/opt/eh3d-server` missing: `eh3d-update-recover.service`, which `eh3d-server.service` asks for, puts `.previous` back once at each start of the machine, before the server. A server installed before this has to copy that unit and the new `eh3d-server.service` once by hand. It has not been tried with a real power cut. `python3 -I tests/test_update_helper.py` tests it without network or systemd.

**A restart never stops a job.** While a request that restarts the server waits or runs, the server starts no job (`409 update_pending`), and every half second it writes `jobs.json` in the shared folder (`{"active": n, "at": <unix seconds>}`, how many jobs are open). Just before the restart, the helper reads it once more (a job may have begun after the request was made): if one is open it waits up to two minutes for it to end, and if one still is it does not restart the service: the new version is installed and says so in the status, and runs at the next restart. The helper reads at most 4 KiB, never follows a link and trusts no mark that is damaged, older than half a minute or dated in the future. Such a mark does not tell that no job runs (the server may be stuck with a machine moving): the helper waits the same two minutes for a good one and, without it, does not restart the service; it leaves `restart-pending.json` and a person confirms the restart in Studio or the app, seeing what is stopped (`docs/API.md`). With no `jobs.json` at all the restart goes on. If the server does not answer at all, restart it by hand: `sudo systemctl restart eh3d-server`.

## Installing a release without GitHub

An administrator can also install a release from its files, with no network on the server: on the Updates page of Studio, choose (or drop) the files of the folder of the release, upload them and confirm the installation. It needs the setup of the section above (`updates_dir` and the helper), the file of signers (`/etc/eh3d-update.signers`, see "Who made the update") and the switch `update_allow_upload` of the security page, which is **off by default** (or `update_allow_upload = true` in `server.cfg`).

The five files of a release are `eh3d-release.json`, `eh3d-release.json.sig`, the package (`eh3d-server-VERSION-linux-ARCH.tar.gz` for the server, `eh3d-studio-VERSION.tar.gz` for Studio) and the `.sha256` and `.sig` of the package. Studio picks them out of everything you choose. The server keeps them in `inbox/` of the shared folder and installs nothing itself: the helper copies them to a folder only root can write, never through a link, and makes the same checks as with a download (the record, the SHA-256, the architecture, the version inside, no going back, the earlier version kept for "put back"). **For an uploaded release the signature is always required**: `update_allow_unsigned`, `require_signature` and `--allow-unsigned` do not apply. `update_upload_max_mb` (64 by default) limits the size of the package; an upload that nobody installs is removed after a day. The audit has `update_upload`, `update_upload_apply` and `update_upload_discard`.

### The Android app from the server

### The project files of a folder (optional, off by default)

`project_folder` in `server.cfg` (the full path of a folder; empty is off, a setting of the file only) makes `GET /api/v1/folder-projects` and `GET /api/v1/folder-projects/{id}/branches` list the `.eh3d` files directly in that folder with their branches, for the programs and the apps to show (`docs/API.md`). The account of the server needs to read the folder and nothing more: the server never writes in it, follows no link and gives no path of the disk and no content of any file.

These files have no owner and no sharing: **every login that may read projects (a viewer too, and a program with the scope `projects:read`) sees the names, identifiers, branches and notes of all of them**, unlike the projects of `/api/v1/projects`. Put in that folder only what everybody who can sign in may see.

The link to a 3D printer (Moonraker, OctoPrint) reaches only private networks (10/8, 172.16/12, 192.168/16, fc00::/7), a VPN that uses 100.64/10, and this computer. `printer_public_addresses = true` in `server.cfg` (off by default, a setting of the file only, read when the server starts) lets it reach an address on the Internet too; the key of the printer and the programs then cross the Internet with no encryption, so a VPN is the better way. A link-local address is never accepted.

### A voice for the notices of a printer (optional, off by default)

`GET /api/v1/printers/{id}/access` already gives the sound to play and the text to show or read. For a voice made by the server itself, install a speech program on the computer of the server, write its full path in `voice_program` and its arguments in `voice_args` (`{lang}` becomes `en`, `es`, `de`, `fr`, `it`, `ja`, `zh` or `pt-pt`) and turn on the switch `voice_engine` of the security page. The program has to read the text on its standard input and write a WAV to its standard output. The server holds no speech engine and links no library for it; which engine is installed, and under which licence, is the choice of the person who installs the server. For a small one with a permissive licence, Piper (MIT; each voice model carries its own licence, to be read before it is installed) writes a WAV with `--output_file -`; a program under a copyleft licence such as eSpeak NG is run as a separate program and nothing of it is linked. The route answers `409 voice_off` while the switch is off or no program is set, `204` while the printer has nothing urgent to say, and `502 voice_failed` when the program does not start, takes longer than `voice_timeout_s`, fails or does not write a WAV. Nothing of this has been tried with a real speech engine.

The same upload takes the Android app: with `update_allow_upload` on, choose the files of its release on the Updates page of Studio and confirm. The update helper checks the signature and the hash and leaves the app in `/opt/eh3d-android` (`app_update_dir` of `server.cfg`; a helper with another folder says it with `{"settings": {"app_dir": "..."}}` in the file of `--config`). Then turn on the switch `app_update_offer` of the security page, **off by default**: the phones that are signed in are told of the new version when the app is opened, and install it only when their user accepts. It works only for a phone whose installed app is signed with the same key. These steps have not been run on a CM5 or a phone yet.

### The first installation by hand

A server and a helper installed before this feature cannot receive uploads, so the first release that has it goes in by hand, once. Copy the files of the release of the server and, to another folder, the files of the release of Studio (both have an `eh3d-release.json`) to the CM5, for example with `scp -r` into `~/eh3d-release/server` and `~/eh3d-release/studio`. Then, on the CM5, check them and install the server with its helper (write the version after `V=`):

```bash
cd ~/eh3d-release/server
V=X.Y.Z
P=eh3d-server-$V-linux-aarch64
ssh-keygen -Y verify -f /etc/eh3d-update.signers -I eh3d-release -n eh3d-release -s eh3d-release.json.sig < eh3d-release.json
ssh-keygen -Y verify -f /etc/eh3d-update.signers -I eh3d-release -n eh3d-release -s $P.tar.gz.sig < $P.tar.gz
sha256sum -c $P.tar.gz.sha256
```

Go on only if the two signatures say `Good "eh3d-release" signature` and the hash says `OK`. A machine that has no `/etc/eh3d-update.signers` yet needs it first (see "Who made the update").

```bash
tar -xzf $P.tar.gz
sudo systemctl stop eh3d-server
sudo rm -rf /opt/eh3d-server.previous && sudo cp -a /opt/eh3d-server /opt/eh3d-server.previous
sudo install -m 755 $P/eh3d-server /opt/eh3d-server/
echo $V | sudo tee /opt/eh3d-server/.eh3d-version
sudo install -d -o eh3d /var/lib/eh3d-updates
sudo install -d /usr/local/lib/eh3d
sudo install $P/deploy/eh3d-update.py /usr/local/lib/eh3d/
sudo install -m 644 $P/deploy/eh3d-update.service $P/deploy/eh3d-update.path $P/deploy/eh3d-update-recover.service /etc/systemd/system/
```

In `/etc/eh3d-server/server.cfg` make sure of `updates_dir = /var/lib/eh3d-updates` and `studio_dir = /opt/eh3d-studio`. Then the pages of Studio (again with its own version after `W=`), and start:

```bash
cd ~/eh3d-release/studio
W=X.Y.Z
ssh-keygen -Y verify -f /etc/eh3d-update.signers -I eh3d-release -n eh3d-release -s eh3d-studio-$W.tar.gz.sig < eh3d-studio-$W.tar.gz
sha256sum -c eh3d-studio-$W.tar.gz.sha256
sudo rm -rf /opt/eh3d-studio.previous && sudo mv /opt/eh3d-studio /opt/eh3d-studio.previous
sudo install -d /opt/eh3d-studio && sudo tar -xzf eh3d-studio-$W.tar.gz -C /opt/eh3d-studio
sudo systemctl daemon-reload && sudo systemctl enable --now eh3d-update.path && sudo systemctl start eh3d-server
```

(If `/opt/eh3d-studio` does not exist yet, leave out its `mv`.) Open Studio, turn on `update_allow_upload` on the security page, and the next releases go in from the Updates page. These steps have not been run on a CM5 yet.

## The packages of a release and the system they need

The Linux packages are built on Ubuntu 22.04, so they run on a system with glibc 2.35 or newer (Raspberry Pi OS and Debian 12 "bookworm" have 2.36, and newer ones more). `ldd --version` says which one a computer has; an older one builds the server itself.

## A GRBL controller on a serial port

A machine of the kind `grbl` (`{"kind":"grbl","port":"/dev/ttyUSB0","baud":115200}`) takes free G-code jobs through a serial port of the computer the server runs on. The Linux and Windows packages of a release are built with serial port support. A build of your own has it only with the feature `serial`:

```bash
cargo build --release --features serial
```

The user the service runs as must be allowed to open the port (on Linux the group `dialout`). Without the feature a G-code job for a `grbl` machine is marked failed when it starts, with a message that says so. `gcode_finish_wait_s` in `server.cfg` is how long a job waits for the machine to be still after its last line.

A GRBL machine answers an ordinary line at once, but a homing cycle (`$H`) and a jog (`$J=...`) answer only when the machine has finished moving, so each kind of line has its own wait in `server.cfg`: `grbl_line_timeout_s` (5 seconds by default), `grbl_homing_timeout_s` (120) and `grbl_jog_timeout_s` (60), each from 1 to 3600. Give the homing more than your machine takes. When a line does not end in time the machine is stopped (a homing cycle is reset, a jog is cancelled, anything else is held, and the job then stops the controller) and the job is marked `failed` with the line that did not end; the machine is never left moving.

## Who made the update

The update helper checks every download against the SHA-256 that the release publishes, which proves the file arrived whole. Because the hash is published in the same place as the file, whoever can replace the file can replace the hash too. To also know who made it, give the machine a file of allowed signers and sign the releases:

1. The owner makes a key pair that is only for releases (`ssh-keygen -t ed25519 -f eh3d-release`) and keeps the private half off the servers.
2. On the machine, `/etc/eh3d-update.signers` holds one line: `eh3d-release <the contents of eh3d-release.pub>`.
3. For every file of a release, the owner signs it (`ssh-keygen -Y sign -f eh3d-release -n eh3d-release FILE.tar.gz`) and publishes `FILE.tar.gz.sig` next to it.
4. The owner also publishes the record of the release, `eh3d-release.json`, and signs it the same way (`eh3d-release.json.sig`).

The helper demands the signature by default. It installs only a release that has the `.sig` and whose signature verifies with `ssh-keygen -Y verify`; a release without it, or signed by another key, is refused and nothing is replaced. **A machine without the signers file installs nothing**: the error says so and names the file.

The installation checked by the hash alone has to be allowed on purpose, in one of three places, and then it is said in the log that the files are not checked for who made them:

* the switch `update_allow_unsigned` of the security page of Studio (`PUT /api/v1/auth/policy`, off by default, it needs the confirmation of a looser value; or `update_allow_unsigned = true` in `server.cfg`). The server writes it as `"allow_unsigned"` in each request to apply an update, so it takes effect at once;
* the setting of the helper: in the file of `--config` (for example `/etc/eh3d-update.json`) the key `{"settings": {"require_signature": false}}` next to the components;
* the option `--allow-unsigned` in the `ExecStart` of `eh3d-update.service`.

The restart of an update of the server ends the logins unless `persist_sessions` is on. The switch `update_keep_logins` of the security page (`PUT /api/v1/auth/policy`, off by default, it needs the confirmation of a looser value; or `update_keep_logins = true` in `server.cfg`) keeps them for that restart only: the server writes the SHA-256 of each login to `sessions-update.json` of its data folder when an update of the server is asked for, and the server that starts takes them up only if it starts within `update_keep_logins_s` seconds (300 by default, 30 to 900); the file is used once and removed in every case.

The helper also refuses a release whose version is lower than the installed one (a signed old release published again as the latest would otherwise be installed): the key `{"settings": {"allow_downgrade": true}}` in the file of `--config`, or the option `--allow-downgrade`, allows going back on purpose. The same or a newer version, and an installed version that cannot be read, are installed as before. A signature covers the bytes of a package, not the release it is published under, so the helper also asks the package itself: its `version.json` (the pages), or else the name of the one folder it holds (`eh3d-server-VERSION-linux-ARCH`), must say the version the release announces, and a package that says another one, or none, is not installed. The releases published so far have it. A component of your own in `--config` needs the same in its packages.

Even with the hash alone allowed, a `.sig` that the release does publish must verify: a signature by another key is refused. Only a release that publishes no `.sig` (or a machine with no signers file) falls back to the hash, and only for a version that does not have to publish its record (see below): a later version with no record is refused whatever the switch says.

## The record of a release

A signature of a file does not say what the file is, and the programs of the suite are signed with the same key. The record says it, and is signed too:

```json
{"format": "eh3d-release", "format_version": 1, "repository": "JuanenRac/EH3D-SERVER", "version": "X.Y.Z",
 "files": [{"name": "eh3d-server-X.Y.Z-linux-aarch64.tar.gz", "arch": "linux-aarch64", "size": 0, "sha256": "..."}]}
```

`arch` is the system and processor of the file, the board of a firmware image, `android`, or `any`. The helper decides by the version whether a release needs it:

| The release | What the helper does |
|---|---|
| later than the last one published without a record (EH3D-SERVER 0.2.5, EH3D-STUDIO 0.2.0) | demands `eh3d-release.json` and its `.sig`; taking them away does not help, the version decides |
| any version that publishes the record or its signature | demands both and checks them |
| that version or an earlier one, publishing neither | the `.sig` of the file is enough, as before |

A record that is demanded must be signed by an allowed signer and name the repository of the component, the version the release announces and the downloaded file with its SHA-256 and an architecture that fits the machine; otherwise nothing is installed. A component of your own in `--config` is asked for a record only when it publishes one. With the hash alone allowed, a release with no signature at all is installed as before; one that signs its files or publishes a record must still agree with it.
