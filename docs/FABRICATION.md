# Fabrication

The server side of the branches of manufacture of EH3D-SPEC 1.1 (`code`, `firmware`, `assembly`, `test`, `production`, `product`), of the package for a factory (chapter 10) and of the return of a lot. The formats and their rules are those of the crate `eh3d-project` of EH3D-COMMON; the server does not check them a second way. The server builds, runs, programs and moves nothing. The routes are under the `store` tag of `docs/openapi.yaml`, with the schemas named `Fabrication...`.

Tried in the tests only, with files made by the tests: no factory, chip or instrument has taken part.

## The switch

Everything here answers `409 fabrication_off` until `fabrication_enabled` is on (off by default; `server.cfg` or `PUT /auth/policy` with `{"key":"fabrication_enabled","value":true,"confirm_weak":true}`).

## Where the files are

A project of the store (`docs/PROJECT_STORE.md`) holds an `.eh3d` file like any other file: with versions, `If-Match`, the editing lock, the quota and the audit. The routes are under `/api/v1/apps/{app}/projects/{id}/fabrication` and take `?file=<name>.eh3d`. The `tag` of every answer (also the `ETag`) is the SHA-256 of the version read; a write sends it in `If-Match` (`428 precondition_required`, `412 precondition_failed`). A file that exists already is uploaded with the store (`PUT .../files/content`); an empty one is made with `POST .../fabrication?file=product.eh3d` and `{"name":"panel"}`.

## Who may do what

| Request | Role | Scope |
|---|---|---|
| overview, read a branch, download a file of it, `export/plan` | viewer | `projects:read` |
| make a file, write a branch, `export/prepare`, `export/sign`, results | operator | `projects:write` |
| the profile `developer`, or `mark` with `code`, `cad` or `origin` | administrator | (the one of the request) |

The sources are for an administrator: they leave a package only for one, only one downloads the whole `.eh3d` file of the store that holds them (`403 sources_admin_only`, `docs/PROJECT_STORE.md`), and only one reads the files of the branch `code` or under `origin/` with `.../content`.

## Branches

`GET .../fabrication?file=` gives `{file, tag, project_id, name, units, signed, branches:[{id, manufacture, files, bytes, encrypted, sealed, record, inventory, lots}], findings:[{level, code, detail, branch}], profiles:[{profile, branches}]}`.

`GET .../branches/{branch}?file=` gives `{branch, tag, exists, encrypted, files:[{name, size, sha256}], record, warnings}`; for `production` also `lots: {<lot>: {record, units, issues}}`. `record` is the JSON of `<branch>/<branch>.json` as the specification defines it, `null` when there is none or the branch is encrypted. `GET .../branches/{branch}/content?file=&name=src/fw/main.c` gives one file.

`PUT .../branches/{branch}?file=` with `If-Match` and:

```json
{"record": {"schema": 1, "projects": []}, "files": {"src/fw/main.c": "<base64>"}, "remove": ["src/fw/old.c"]}
```

`record` replaces the record (left out: it stays), `files` adds or replaces, `remove` takes out; every other file of the branch stays. The record goes in `record` and never in `files`; `branch.json` is written by the server. The answer is the branch as `GET` gives it, plus `signature_removed` (a write drops the signature of the project). A branch that the rules refuse (a record that does not fit, a file the record names that is not there, a private key, an encrypted branch) is `422 fabrication_refused` with the `EH3D-PKG` code first in `detail`, and nothing is written. `production` is not written here (`422 production_by_import`).

A step of `firmware` that cannot be undone (`irreversible`, or `kind` `fuse` without `irreversible: false`) needs the confirmation of a person on every unit: that is for the program that programs chips, and the server programs none.

## The package for a factory

1. `POST .../export/plan?file=` with `{"profile":"ems"}` (also `include`, `exclude`, `mark`, `revision`, `created`; `profile` may be an edited profile `{"profile":"mine","branches":["manufacturing","pnp"]}`) gives `{files:[{name,size}], left_out, warnings}` and writes nothing. Show the list of files that leave and the warnings (licences, copyleft) to the person before going on.
2. `POST .../export/prepare?file=` with the same body plus `public_key` (the Ed25519 public key of the owner, 64 hexadecimal digits) and optionally `encrypt` (`{"pcb":"a password of 12 characters or more"}`; not `common`, `firmware` or `production`) gives `{export_id, algorithm:"ed25519", key_id, to_sign, expires_s, files, left_out, warnings}`.
3. The client decodes `to_sign` (base64) and signs those bytes with Ed25519 (RFC 8032, PureEdDSA) with the key of the owner. **The private key is never sent to the server.** A key file of the suite holds the 32 byte seed in hexadecimal; one protected by a password is opened on the computer of the owner.
4. `POST .../export/sign` with `{export_id, signature}` (128 hexadecimal digits) checks the signature and gives the package (`application/zip`, `<name>-<profile>.eh3d`). A wrong signature is `422 bad_fabrication_signature` and the package keeps waiting; after ten minutes, or once given, it is `404 unknown_fabrication_export`. Only who prepared it may sign it.

**The passwords of `encrypt` travel in the request**, so they are taken only through HTTPS or from the computer of the server (`403 https_required_for_passwords`): a connection from this computer with no proxy headers, or through a proxy of this computer that sends `X-Forwarded-Proto: https` (Caddy does, `docs/DEPLOY.md`; with another proxy, make it send that header and `X-Forwarded-For`). Without `encrypt` the connection does not matter.

Nothing unsigned leaves the server. Branches that lose their own signature on the way are named in the warnings; the server does not sign them again (`eh3d-project export --sign-branches` does it on the computer of the owner, where the whole export can also be done).

## The return of a factory

`POST .../results/inspect?file=&pubkey=` with the bytes of the factory's `.eh3d` gives `{tag, lots:[{lot, units, failed, notes, signature, present, conflict}], verified, note_warning}` and writes nothing. `POST .../results?file=&pubkey=&replace=` with the same bytes and `If-Match` imports the lots and adds `imported` and `signature_removed`.

**The results have to be signed.** `pubkey` is the key of the factory: the signature of the file, or else the signature of every lot, has to verify against it. Otherwise both routes answer `422 fabrication_results_unverified`. An administrator, and only an administrator (`403 forbidden` for anyone else), may add `accept_unsigned=true`, after asking the person; the answer then says `verified: false` and the audit records `fabrication_unsigned_accepted`. It is off unless it is in the request.

* A return of **another project** is always refused (`422 fabrication_other_project`); there is no way to force it.
* A lot that is there with other content is `409 fabrication_lot_conflict`: ask the person, then send `replace=true`. A lot that is there byte for byte is left.
* A signature that is wrong for `pubkey` is `422 bad_fabrication_signature`, with `accept_unsigned` too.
* Personal data in `production` is refused. Show `notes` and `note_warning` to the person.

## Errors

`fabrication_off`, `bad_fabrication_file`, `fabrication_file_exists`, `unknown_fabrication_branch`, `fabrication_refused`, `production_by_import`, `fabrication_other_project`, `fabrication_results_unverified`, `fabrication_lot_conflict`, `bad_fabrication_signature`, `unknown_fabrication_export`, and those of the store (`unknown_project`, `unknown_file`, `precondition_required`, `precondition_failed`, `locked`, `file_too_big`, `project_quota`) and `queue_full` (three requests work on files at once; four packages wait at most). `docs/error-codes.json` has their statuses.
