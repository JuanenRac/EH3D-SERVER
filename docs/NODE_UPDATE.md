# Updating the firmware of a node from the server

The server can send a signed firmware image to the drilling nodes (EH3D-NODE-BUNGARD and EH3D-NODE-BUNGARD-AUX). The screens and the pick-and-place nodes are not part of it. It is **off by default** (`node_update_enabled`) and it has only run against a node in memory: **nothing has run on a real node**. This document is the contract the nodes follow.

## What an administrator does

1. Switches `node_update_enabled` on (the security page or `server.cfg`; a token of a program can switch it off, not on).
2. Registers the node: `POST /api/v1/node-updates` `{"name", "kind": "bungard"|"aux", "board": "s3-eth"|"s3-wifi"|"p4-eth", "address": "host:port", "machine", "scheme": "http"|"https", "account_password", "code"}` (`http` when it is not sent; with no port, 80 or 443). The password of the login is typed again and, with the second step on, a code, as to send an image (step 5). The server makes a key of 32 random bytes and answers it as 64 hex digits **this one time**. For `https` the answer also has `certificate_shown`, the fingerprint the node showed (`null` when it did not answer): confirm it as below.
3. Pastes the key at the panel of the node (behind the password of the node) and switches the server updates on there.
4. Sends the image and the `.sig` of the release: `POST /api/v1/node-updates/{id}/image` `{"image": <base64>, "signature": <text>}`. Nothing is written on the node: the server checks the signature of the releases, the project, board and version of the image, the node itself and that the machine is still, and says what would change.
5. Confirms that very image: `POST /api/v1/node-updates/{id}/send` `{"sha256", "confirm": true, "account_password", "code"}`, the same person, within ten minutes, once. The password of the login is typed again and, with the second step on, a code (`403 account_password_required`, `account_code_required`, `wrong_password`, `totp_invalid`, `totp_used`, `429 throttled`; `docs/AUTH.md`).

`DELETE /api/v1/node-updates/{id}` revokes: the server forgets the key. Switch the updates off at the node or give it a new key too.

A token of a program neither registers a node nor updates one. While an image is being sent no job starts on the machine of the node. Every step is written in the audit (`node_update_add`, `node_update_checked`, `node_update_refused`, `node_update_send`, `node_update_result`, `node_update_revoke`, `node_update_certificate_confirmed`, `node_update_certificate_changed`), never with a key. The key is kept in `node-update.json` of the data folder (readable only by the account of the server on Linux; on Windows it has the permissions of the data folder, see `docs/DEPLOY.md`; inside the encrypted backup) and no answer or log shows it after the registration.

## HTTP or HTTPS

The panel of a node answers on plain HTTP, on HTTPS or on both, with a certificate it made for itself: no authority signs it and it has no name that could be checked. So an `https` node is trusted **by the SHA-256 fingerprint of its certificate**, which a person confirms once:

1. `GET /api/v1/node-updates/{id}/certificate` (administrator) makes only the TLS handshake and answers `shown_sha256`, the confirmed `certificate_sha256` and `matches`.
2. The person compares `shown_sha256` with the fingerprint of the panel of the node (`cert_sha256` in its settings).
3. `POST /api/v1/node-updates/{id}/certificate` `{"sha256", "confirm": true, "account_password", "code"}` (a person who is an administrator) keeps it. The fingerprint has to be the one the node shows at that moment.

With no confirmed fingerprint nothing is asked of the node nor sent to it (`409 node_certificate_unconfirmed`). When the node shows another certificate the TLS handshake is refused before any byte of a request is written: the answer is `409 node_certificate_changed`, the node in the list carries `certificate_changed` with the fingerprint that was shown, and the audit has `node_update_certificate_changed`. **A confirmed fingerprint is never replaced**: after a change that is yours (a factory reset makes a new certificate) revoke the node and register it again, which makes a new key too. The chain of authorities, the name and the dates of the certificate are not checked.

**The administrators are told**, once for each change: a notification `node.certificate_changed` (`data`: the node, its name and its machine) and, with `push_enabled` on, a message to their phones (`docs/API.md`). Neither carries a fingerprint, an address or a key. The change is noticed when the server talks to the node (`info`, `certificate`, `image` or `send`): no task asks the nodes by itself.

A node registered as `http` is reached over plain HTTP. A node in its HTTPS-only mode answers plain HTTP with a redirect (`308`), also on these two routes: the server says `409 node_update_disabled` with the reason that the node answers only over HTTPS. Revoke it and register it again with the scheme `https`. The scheme of a registered node cannot be edited: revoke it and register it again.

## The contract of the node: `eh3d-node-update/1`

The node speaks HTTP, or HTTPS, on its panel address. Its setting for server updates is off by default; the key is write-only there.

### `GET /api/v1/server-update` (no login)

```json
{"protocol": "eh3d-node-update/1", "product": "eh3d_node_bungard", "board": "s3-eth", "version": "0.1.0", "enabled": true, "nonce": "<32 hex>"}
```

`product` is the project name of the firmware (`eh3d_node_bungard`, `eh3d-node-bungard-aux`), `board` the one of its mark, `enabled` false while the setting is off or there is no key. `nonce` is new every time, is used once and lives 60 seconds (the node keeps at most four).

### `POST /api/v1/server-update/image`

Headers: `Content-Length`, `Content-Type: application/octet-stream`, `X-EH3D-Nonce`, `X-EH3D-Version` (the version of the image), `X-EH3D-Signature-Bytes` (n), `X-EH3D-Sha256` (of the whole body, hex) and `X-EH3D-Mac`. The body is the n bytes of the `.sig` text followed by the image.

`X-EH3D-Mac` is the hex of HMAC-SHA256 with the key (the 64 characters as text) over these lines, each ended by a line feed:

```
eh3d-node-update/1
<nonce>
<product of the node>
<board of the node>
<X-EH3D-Version>
<n>
<length of the image = Content-Length - n>
<X-EH3D-Sha256>
```

The node, in this order:

1. refuses while the setting is off, a move is running or armed, or another update is writing (`409`);
2. checks that the nonce is one it gave (and uses it up) and the MAC, comparing in constant time, **before it erases or writes anything**; wrong: `401 {"error": "bad_proof"}`, with the brake of wrong passwords;
3. writes the image to the other slot while it hashes; the slot cannot be started until everything is accepted;
4. accepts only if the hash of the body is the declared one, the `.sig` is the signature of the releases over the image, the project name and the board mark are its own and the version is newer (the same checks as its panel upload, never the bench setting that allows unsigned images);
5. sets the new slot to boot, answers `200 {"ok": true}` and restarts; the new firmware must mark itself valid or the boot loader goes back.

Any refusal is `{"error": "<lowercase_word>"}` with a 4xx or 5xx status. A connection cut in the middle, a wrong hash or a power cut leaves the node running what it ran.

The HMAC does not hide the image (it is public) and the answers of the node are not signed: after `200` the server only says `restarting`; ask `GET /api/v1/node-updates/{id}/info` once it is back to see the version it runs.
