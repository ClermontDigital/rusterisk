# Architecture

This is the contract between the parts of Rusterisk. If code and this page disagree, fix one of them in the same change.

## Principles

1. **Calls do not depend on the management service.** Asterisk runs from files on its own disk. If the server or its database is down, calls keep working.
2. **Call routing is fixed; only data is generated.** The dialplan is written by hand and shipped in the image. The server never generates dialplan. User input reaches Asterisk only as typed, validated values in data files.
3. **Asterisk's control port is equivalent to root on the phone system.** AMI listens only on the private `control` network. ARI is not built. The Docker socket is never mounted.
4. **Everything is denied by default.** No anonymous SIP, no default passwords, no published SIP ports in the development setup.
5. **Emergency calls come first.** When trunks arrive, emergency numbers are matched before every limit, schedule and cut-off.

## Layout

| Path | Contents |
|---|---|
| `asterisk/` | Image, entrypoint and fixed configuration |
| `server/` | Management service in Rust: API, database, generated data, AMI client |
| `tests/` | End-to-end call tests |
| `compose.yaml` | Development setup |

The mobile app lives in a separate repository.

## Containers

| Service | Networks | Runs as (uid:gid) | Notes |
|---|---|---|---|
| `server` | `web`, `control` | 10001:10000 | API on 8080, published on `127.0.0.1` only |
| `asterisk` | `phones`, `control` | 10002:10000 | SIP on 5060/udp, WebSocket on 8088, AMI on 5038 (control network only) |

`control` is an internal network. On it, Asterisk has the alias `asterisk-control`. Asterisk's entrypoint resolves that alias and binds AMI to that address only. Setting `AMI_BIND` overrides the address, for use with host networking.

Both containers run with a read-only root filesystem, all capabilities dropped, `no-new-privileges`, and tmpfs for scratch space.

| Volume | `server` | `asterisk` |
|---|---|---|
| `server-data` | `/data` (rw) | not mounted |
| `generated` | `/generated` (rw) | `/etc/asterisk/generated` (ro) |
| `asterisk-lib` | not mounted | `/var/lib/asterisk` (rw) |
| `asterisk-spool` | not mounted yet | `/var/spool/asterisk` (rw) |

Both images create the `generated` directory as 10001:10000, mode 2750, so the volume gets the right owner whichever container starts first. Files in it are 0640.

## Generated files

The server writes each file to a temporary name in the same directory, then renames it. Asterisk's entrypoint waits until all three exist, and does not otherwise need the server.

**`manager_users.conf`**: one AMI user named `rusterisk`, with a random secret created on first start and kept in `/data/ami-secret` (mode 0600). It has `write = config` and no `read`, which is enough to reload and does not allow loading modules, adding dialplan or changing Asterisk's database. It could also read and rewrite Asterisk's configuration files, and only the read-only filesystem stops the rewriting. That filesystem must stay read-only. It also has `deny` for everyone. Asterisk's entrypoint adds `permit` for the network that AMI listens on, because only it knows that network at every start: Docker can pick another one, and Asterisk reads this file only when it starts. A later feature that needs more gets it only with a reason written here.

**`pjsip_devices.conf`**: three sections per device, all named after the device username.

```ini
[d3f9c2a81b7e4d605](endpoint-desk)
type=endpoint
auth=d3f9c2a81b7e4d605
aors=d3f9c2a81b7e4d605
callerid="Reception" <101>

[d3f9c2a81b7e4d605](auth-base)
type=auth
username=d3f9c2a81b7e4d605
realm=rusterisk
password_digest=MD5:<hex of md5(username:realm:password)>

[d3f9c2a81b7e4d605](aor-base)
type=aor
```

The templates `endpoint-desk`, `endpoint-mobile`, `auth-base` and `aor-base` are fixed and live in `asterisk/config/pjsip.conf`. Desk phones use `endpoint-desk` and the mobile app uses `endpoint-mobile` (WebRTC).

**`directory.conf`**: what the dialplan looks up with `AST_CONFIG`.

```ini
[101]
name=Reception
desk=PJSIP/d3f9c2a81b7e4d605
mobile=PJSIP/d0011223344556677

[d3f9c2a81b7e4d605]
extension=101
```


`desk` and `mobile` are lists separated by `&`. Either may be missing. An extension exists if it has a `name`, even when it has no devices: callers then get "no answer", not "unknown number".

Every device has its own section naming its extension. A device without one may call emergency numbers and nothing else. Asterisk reads this file on every call, so a revoked phone loses its calls as soon as the file is written, even if Asterisk cannot be told to reload.

**Never replace good files with empty ones.** If the server finds that its database is new (it has no tables) while `pjsip_devices.conf` already lists devices, it writes nothing and stops with a clear message. Starting afresh needs an explicit setting, `RUSTERISK_START_EMPTY=yes`. The three files are one set: any that are missing or different are written again.

**Adding files later.** Existing sites must keep taking calls while they upgrade. New generated files are included with `#tryinclude` and are never added to the list the entrypoint waits for.

## Types

| Value | Rule |
|---|---|
| Extension number | 2 to 6 digits, first digit 1 to 9, and not an emergency number (see below) |
| Display name | 1 to 40 characters: letters of any script, digits, space, `.`, `'`, `-`. No space at either end, and at most 79 bytes, because Asterisk cuts longer names. Accents typed separately are joined to their letter, and a curly apostrophe becomes a plain one |
| Device name | 1 to 64 characters on one line. Shown to the admin, never given to Asterisk |
| Device username | `d` plus 16 random hex characters. Never derived from the extension |
| SIP password | 32 random characters, shown once. Only the digest is stored |
| Pairing code | 128 bits or more, single use, expires after 10 minutes, stored hashed |
| Device token | 256 bits, shown once, stored hashed |

## API

JSON over HTTP. Errors are `{"error": {"code": "...", "message": "..."}}`. Admin routes need `Authorization: Bearer <admin token>`. The admin token is created on first start in `/data/admin-token` (mode 0600). It is a stopgap until the web GUI has proper sign-in.

A route must state who may call it. A route without a rule is refused.

| Route | Who | Result |
|---|---|---|
| `GET /healthz` | anyone | `200 {"status":"ok"}`, even when Asterisk is down |
| `GET /api/v1/status` | admin | `{"asterisk":"connected" or "unreachable","pending_changes":bool,"pending":{"since","reason"}}`. `pending` is null when nothing is waiting |
| `GET /api/v1/extensions` | admin | `[{"number","name","devices":[{"username","kind":"desk" or "mobile","name","platform","created_at"}]}]`, with no secrets. A desk device has null for `name` and `platform` |
| `POST /api/v1/extensions` | admin | Body `{"number","name"}`. `201` with one desk device: `{"number","name","device":{"username","password","realm"},"applied":bool}` |
| `DELETE /api/v1/extensions/{number}` | admin | `200 {"applied":bool}`. Removes its devices too |
| `PATCH /api/v1/extensions/{number}` | admin | Body `{"name"}`. `200 {"applied":bool}` |
| `POST /api/v1/extensions/{number}/devices` | admin | Adds a desk phone, for example to replace a lost password. `201 {"device":{"username","password","realm"},"applied":bool}` |
| `POST /api/v1/extensions/{number}/pairing` | admin | `201 {"code","expires_at"}` |
| `POST /api/v1/pair` | anyone holding a code, rate limited | Body `{"code","device_name","platform":"ios" or "android"}`. `201 {"device_token","extension","name","sip":{"username","password","realm","ws_url"},"applied":bool}` |
| `PUT /api/v1/device/push` | device | Body `{"provider":"apns" or "fcm","token","environment":"sandbox" or "production"}`. `204` |
| `DELETE /api/v1/device` | device | `200 {"applied":bool}`. Signs this phone out |
| `DELETE /api/v1/devices/{username}` | admin | `200 {"applied":bool}`. Revokes a lost phone |

`applied` is false when the change is saved but Asterisk could not be told yet. The server keeps retrying. Until then a revoked phone may still be able to sign in, so whoever revoked it must be told. It cannot call other people, and does not ring, once `directory.conf` is written. Revoking a phone does not end a call it is already in.

`expires_at` is UTC, such as `2026-01-31T09:30:00Z`. A value that breaks a rule gets `400`, a number that is taken gets `409`, and a pairing code that is unknown, used or expired gets `403` with the code `invalid_code`. An extension has at most 10 devices, and pairing one more gets `409`.

In `GET /api/v1/status`, `since` is when the oldest change that is still waiting was made, and `reason` is a sentence for the admin.

### Protecting the API

- **Audit record.** Creating, deleting, pairing, revoking and refused sign-ins are recorded with who, what and from where. The record is kept in the database, apart from request logs, so that a flood of requests cannot push it out. The newest 10,000 changes and the newest 1,000 refusals are kept. A refusal is recorded once a minute for each address, and 60 times a minute in all. Until the GUI shows the record, it is the table `audit` in `/data/rusterisk.db`.
- **Behind a proxy.** The forwarded client address is used only when the request comes from an address in `RUSTERISK_TRUSTED_PROXIES`. Only failed pairing attempts count towards the limit.
- **Encryption.** The address given to mobile apps must be `wss://`. Plain `ws://` is accepted only for this machine, for development. The address is `RUSTERISK_WS_URL`. Without it, pairing gets `409` with the code `no_app_address`.
- **Slow or many connections.** The server limits open connections and the time a client may take to send its headers.
- **The admin token** is for command-line use on the same machine. It must never be entered in a browser. The web GUI needs named accounts without default passwords, Argon2id, a second factor, throttling, secure cookies with CSRF protection, expiry and sign-out. The token is retired when that exists.

## Emergency calls

The numbers are 000, 0000 (for people used to dialling 0 for a line), 106, 110, 111, 112, 117, 118, 119, 911, 933 and 999.

1. They are matched before everything else, and are exempt from every limit, schedule, block and cut-off. That includes limits outside the dialplan: total calls, audio ports, silence timeouts and overload protection must all leave room for one.
2. Any call time limit is cleared when a call reaches emergency routing, including by transfer.
3. Every attempt leaves a lasting record, connected or not: a call record on the `asterisk-spool` volume with `emergency-` and the number in its account field, and an AMI `UserEvent` named `EmergencyCall` with `Number`, `Endpoint` and `Result` (`no-trunk` until there are trunks). The server's AMI user cannot read events yet.
4. If no trunk can take the call, the phone gets 503 at once, so that it can try another way. No recording may suggest that the caller misdialled.
5. With trunks: the call shows a real outside number that belongs to the site, never an internal extension. If the first trunk fails, the next is tried. A callback to that number rings through, whatever the schedule.
6. The mobile app hands emergency numbers to the phone's own dialler, which knows where the caller is.

**Known limit:** an attended transfer joins two existing calls without running the dialplan, so the time limit of the first call still applies.

## Transfers and trunks

- **A failed transfer comes back.** If a call is transferred to a number that does not exist, is busy or does not answer, it rings the person who transferred it. If that person is busy or does not answer either, the call ends, because there is no voicemail yet. A transfer by a removed phone is refused.
- **Trunks stay apart.** Each trunk has its own context for incoming calls, which reaches extensions only, and may not transfer calls (`allow_transfer = no`). Routes out through a trunk are never included in the contexts for transfers and forwards. Every `Dial` keeps the options that ignore forwarding and limit the call's length, except on emergency routes. The build checks what it can of this.
- **Known limit.** A device can take over a call without running the dialplan (`INVITE` with `Replaces`), so the check for removed phones does not run. It would need the identifiers of a live call. As with revoking, calls in progress are not protected from a phone that is already in them.

## Limits on calls

| Limit | Applies to |
|---|---|
| 4 calls at once per device | Calls a device starts. Never calls arriving from a trunk |
| Trunk capacity | Each trunk, set when it is added |
| Total calls and audio ports | Sized by call legs, since every ringing phone uses one |
| Longest call, 4 hours | All calls except emergency calls |

## Running on a real network

Production is a Linux host. Asterisk uses the host's network, because publishing thousands of audio ports through a container bridge is slow and hides callers' addresses. The server and the TLS proxy stay on bridge networks.

| Setting | Meaning |
|---|---|
| `RUSTERISK_EXTERNAL_ADDRESS` | Public address or name of the site. Empty on a network without NAT |
| `RUSTERISK_LOCAL_NETS` | Networks that reach Asterisk directly, separated by commas. By default, the network that Asterisk is on |
| `RUSTERISK_TRUSTED_PROXIES` | For the server: addresses of the proxy in front of the API, so that limits apply to each client and not to the proxy. Name the proxy only, never its whole network |
| `RUSTERISK_TIMEZONE` | Site time zone, such as `Australia/Brisbane`. Used for schedules, voicemail times and call records |
| `AMI_BIND` | Address for AMI with host networking: the host's own address on the Docker bridge that the server is on. Only that bridge may connect. An address that is not on a Docker bridge is refused |
| `WS_BIND` | Address for port 8088 with host networking. A public address is refused |
| `WS_PERMIT` | Networks that may use port 8088, separated by commas. By default, only `127.0.0.1` with host networking, and otherwise the network that phones are on |

**A side service never stops the phones.** If the address for AMI or for port 8088 is missing or wrong, Asterisk logs an error, keeps that service on `127.0.0.1`, and carries on taking calls. A public address is still refused in the same way. With host networking, these are addresses on Docker bridges, so production pins the subnets, and `WS_PERMIT` must name the proxy. Without it, only `127.0.0.1` is permitted.

**Overload.** Asterisk drops new calls only when its SIP queues are overloaded, not when any other queue is. Its own documentation urges caution with this setting. It is chosen because the default would also drop emergency calls when, for example, call records are slow to write.

A TLS proxy accepts `wss://` connections from mobile apps and passes them to port 8088. Port 8088 itself is never public: the entrypoint binds it to a private address, and Asterisk accepts it only from the proxy. The proxy passes on only `/ws` with the `sip` subprotocol, and limits connections per address.

Desk phones use plain SIP and RTP, so they belong on a trusted local network or a VPN, never on the open internet. Encrypted desk phones are planned.

## Waking a mobile phone

A phone in a pocket has no open connection, so it has to be woken before it can ring. This is built after the first call works.

1. The dialplan finds that the extension has a `mobile` list. Desk phones start ringing at once. The mobile leg runs beside them on its own channel, so waiting for it delays nothing.
2. The mobile leg sends a non-blocking AMI `UserEvent` with a new call ID, a random lower-case UUID that says nothing about the caller.
3. The server sends a push that contains only `call_id`: at the top level for Apple, and inside `data` for Google. The Google message is data-only and high priority.
4. The app shows the system call screen, connects and registers.
5. The dialplan waits a limited time for a **new** registration, even if an old one is on file, because a suspended phone can look connected. Then it rings the phone. The INVITE carries the same ID in `X-PBX-Call-ID`.
6. If the phone does not appear in time, the leg ends, and the call follows the no-answer path.

If the server is down, only the push is lost. Desk phones still ring.

| Case | Behaviour |
|---|---|
| Caller hangs up before the phone connects | The app asks `GET /api/v1/device/calls/{call_id}` (device only) and gets `{"state":"ringing" or "ended"}`, or 404 `call_not_found` |
| Answered on another phone | The CANCEL carries `Reason: SIP;cause=200`, so the app does not show a missed call |
| Phone drops off the network in a call | Mobile devices use an audio timeout of 120 seconds. Their emergency calls never come through here, so this cannot cut one off |

**Pairing QR code:** `<server URL>/pair#code=<code>`. The code is after the `#`, so it is never sent in a web request or written to a proxy log. `ws_url` must be a `wss://` address that phones can reach.

**Feature codes** must never be `*` or `#` followed by an emergency number, such as `*112`.
