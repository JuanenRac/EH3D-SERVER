# The state on MQTT

The server can publish its state on an MQTT broker of your own, so that other systems of the workshop (for example HYDRA-UMC or A.R.M.O.R.) can show it. It is **off** by
default. The server **only publishes**: it never subscribes to a topic, and nothing the broker sends can order it to do anything. It is tried against a broker in memory that
the tests make; it has not been tried against a broker product.

## Settings

| Key of `server.cfg` | Default | What it is |
|---|---|---|
| `mqtt_publish_enabled` | `false` | The switch. It is also a switch of the security page of Studio and takes effect at once; turning it on needs the confirmation of a looser value. |
| `mqtt_host` | empty | Name or address of the broker. Empty, nothing is published. |
| `mqtt_port` | `1883` | Port of the broker (8883 is usual with TLS). |
| `mqtt_tls` | `false` | TLS with the certificate of the broker pinned. |
| `mqtt_tls_fingerprint` | empty | SHA-256 fingerprint of that certificate (64 hexadecimal digits). With TLS on and no fingerprint the server connects to nothing. |
| `mqtt_user` | empty | User of the broker. Empty, neither a user nor a password is sent. |
| `mqtt_password_file` | `mqtt-password.txt` | File on the computer of the server whose content is the password of that user. |
| `mqtt_topic_prefix` | empty (`eh3d`) | First part of every topic. |
| `mqtt_interval_s` | `10` | Every how many seconds (2 to 3600) the state is looked at. |

Everything but the switch is read when the server starts.

With `mqtt_tls` off the server only connects to a broker on the same computer or on a local network (private and link-local addresses), and the password crosses that
network as it is: use TLS when the network is shared.

## Topics

Every message is sent with quality of service 0 and **retained**, so a new subscriber gets the last state. Only what changed is sent again; after a new connection everything
is sent. `<prefix>` is `mqtt_topic_prefix`, or `eh3d`.

### `<prefix>/status`

```json
{"online":true,"schema":1}
```

`online` is `false` when the switch is turned off, and also when the server ends or is lost: that is the last will the server gives the broker.

### `<prefix>/server`

```json
{"jobs":{"ready":0,"running":1,"waiting_operator":0},"machines":2,"schema":1,"version":"0.4.5"}
```

`running` counts the jobs that are connecting or running. The machines of the plugins and their jobs are counted too: a queued job counts as `ready`, a paused one as `waiting_operator`.

### `<prefix>/machines/<id>`

`<id>` is the identifier of the machine (`a` to `z`, digits and `-`).

```json
{"kind":"node","progress_pct":42,"schema":1,"state":"running"}
```

| Field | Values |
|---|---|
| `kind` | `demo`, `node`, `grbl`, or the plugin of the machine (`laser`, `printer3d`, `pnp` and the rest) |
| `state` | `idle`, `connecting`, `running`, `waiting_operator` |
| `progress_pct` | 0 to 100 of the job the machine is on; 0 when idle |

When a machine is removed, or when the switch is turned off, an empty retained message takes its topic away from the broker.

## What is never published

Names of jobs, files, machines or people; addresses, serial ports, tokens and passwords; the text of errors. A new field would be added with the same `schema` when old
readers can ignore it; a change that breaks them would raise it.

## When the broker is not there

The server tries again after 1, 2, 4... seconds, up to one minute, and writes the reason on its console once. Jobs and machines are not affected: the publisher has its own
thread and only reads.
