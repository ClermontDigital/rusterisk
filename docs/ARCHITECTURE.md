# Architecture

This is the contract between the parts of Rusterisk. If code and this page disagree, fix one of them in the same change. New here? The [architecture guide](architecture/README.md) explains the same design with pictures, and why it is built like this.

> **The engine is being built.** This page says how Rusterisk works when it is finished. The [README](../README.md) says what works today, and the [backlog](BACKLOG.md) what comes later. Until an emergency call has been proven with a real phone line, nobody may rely on Rusterisk for one.

## What it is

Rusterisk is a phone system for one office: desk phones and mobile phones, lines to the outside, voicemail, and web pages to look after it all. It is written in Rust and has its own call engine. It contains no code of Asterisk or of any other phone system.

It is made of two programs. The **engine** makes the calls. The **server** has the pages, the accounts and the database, sends mail and wakes mobile phones. Pages, passwords and mail are most of the code and most of the reasons to update or to fail. In one program, a fault or an update there would end calls.

## Principles

1. **Calls do not depend on the server.** The engine keeps all it needs on its own disk. If the server, its database or the internet is down, calls inside the office go on, and so do calls through every line that still works.
2. **Emergency calls come first everywhere.** They have room of their own in every queue, in memory and on every line. No limit that is meant for ordinary calls applies to them.
3. **The rules are code, and the site only fills them in.** What happens to a call is decided by Rust code in a fixed order. The server sends typed data that is checked before it is used. Nothing that someone types becomes a rule, a command or a file name.
4. **Everything is denied by default.** No calls without signing in, except to emergency services. No default passwords. No order that lets the server dial, run a program or read a file on the engine.
5. **What comes from outside is measured before it is read.** Size, sender and limits come first, then the parser, and only then is anything remembered.
6. **A fault ends one call and not all of them.**

## What it does not do

The first release has none of these: phones that ring in turn, calls to overseas, satellite and premium numbers, SIP over TCP or TLS, encrypted desk phones, IPv6 for calls, apps on networks that block UDP, forwarding set on the phone, lamps that show who is on the phone, picking up a colleague's call, parking, queues, conferences, and fax.

## Layout

| Path | Contents |
|---|---|
| `crates/types` | Numbers, names, addresses, what the parts of the engine say to each other, and every limit |
| `crates/link` | What the engine and the server say to each other, the site, and the rules for it |
| `crates/calls` | All call logic |
| `crates/sip` | SIP, written from the RFCs |
| `crates/sound` | SDP, RTP, and the way of the sound from one phone to the other |
| `crates/messages` | Voicemail files and prompts |
| `crates/engine` | The program `rusterisk-engine`: sockets, clock, threads and disk for the crates above |
| `crates/office` | A whole office in one process, in fake time. Only for tests |
| `server/` | The program `rusterisk-server`: API, sign-in, database, pushes and mail |
| `web/` | The web pages, in TypeScript. Built into static files that the server image contains |
| `proxy/` | Image for the TLS proxy, which is nginx |
| `tests/` | Call tests with real softphones, and tests of the installation |
| `compose.production.yaml`, `rusterisk`, `host/` | The production setup, and the command that installs, updates and backs it up |

The mobile app lives in a separate repository.

## Containers

| Service | Network | User | Notes |
|---|---|---|---|
| `engine` | the host's | 10002 | Calls. The only one that phones and providers reach, apart from the proxy |
| `server` | `web` | 10001 | Pages and API on 8080. Published only by the proxy |
| `proxy` | `web` | 10003 | TLS on 443. Passes the pages to the server and the app to the engine |

The engine uses the host's network, because publishing hundreds of ports for sound through a bridge is slow and hides the addresses of callers.

All containers run without root, with a read-only file system, without capabilities, with `no-new-privileges` and with a memory limit. The Docker socket is never mounted.

| Volume | `engine` | `server` | `proxy` |
|---|---|---|---|
| Data of the server | | `/data` | |
| Data of the engine | `/var/lib/engine` | | |
| Socket for the server | `/run/engine`, with `engine.sock` | read only | |
| Socket for the app | read and write, with `ws.sock` | | read only |
| Voicemail | `/voicemail` | `/voicemail`, read only | |
| Certificate | | | `/data` |

Both sockets accept one user each, which the kernel vouches for: `engine.sock` the server, and `ws.sock` the proxy.

## Inside the engine

`calls`, `sip` and `sound` have no sockets, no clock, no threads and no async code. They are told what happened and when, and answer with what to do. So a test can run a whole office in fake time, with a network that loses, doubles and reorders packets.

| Thread | Owns |
|---|---|
| Network | The sockets for SIP, the connections of apps, and `Sip` |
| Exchange | `Exchange`: every call and all the rules |
| Sound | The sockets for sound, and `Sound` |
| Link | The connection of the server. Reads and checks a whole site without holding up a call |
| Disk, two | The site and the journal, and recordings |
| Watchdog | Looks once a second whether every other thread has moved on, and ends the process when one has missed five checks in a row. It counts checks and not seconds, so a machine that was paused loses no calls |

One thread owns all calls, because a transfer, a group, a limit and "an emergency call takes the place of another call" concern several calls at once. With one owner there are no locks.

**A leg** is one phone in one call. A call between two people has two, and a phone that rings has one. Each has an ID that is never used twice. After a leg has ended, whatever still arrives for it is ignored.

**Queues.** Between two threads there are two queues, one for emergency calls and one for all others, and a leg stays in the one it began in. Each keeps its own order and has a fixed size. The emergency queue overtakes the ordinary one, and there is no fixed order between the events of `sip` and those of `sound`. The last places of each queue are only for endings, so an ending always fits. When a queue is three quarters full, new ordinary calls get 503.

**A panic ends one call.** The calls that a step concerns are taken out of the table before it runs and put back when it is done. If it fails, what it wanted to do is thrown away, and its legs are ended. The phones hear of that at once: one that is calling gets 500, one that rings stops, and one in a call is hung up. A connected emergency call is the exception: it goes on as two legs with sound between them until one side hangs up. Numbers of calls are counted from the legs that exist, so they are right again at once.

**When a whole part fails or hangs,** the engine ends and starts again. Unless it is the network thread itself, each phone hears of it first, however young its call is: one that is calling gets 500, one that rings stops, and one in a call gets a `BYE`. Only a phone whose first reply or `ACK` is still on its way in that moment hears nothing. What gets lost of that is repeated for up to a second. If the exchange hangs, there is no time for that, and it goes out once.

**Memory.** Everything takes its share from a fixed budget before it exists. The engine also measures what it really uses. Above 300 MB there are no new recordings. Above 380 MB there are no new ordinary calls, and it restarts as soon as no call is up. It never ends an emergency call for that. The container ends at 512 MB.

## The link between engine and server

The engine listens on `/run/engine/engine.sock` and accepts user 10001 only. While one connection lives, a second one is closed at once. The engine speaks first. The server answers with `Hello`. If anything but `Alive` comes before that, or the `Hello` has another version, the engine closes the connection and says why in its log.

**Framing.** Each message is a length of 4 bytes, big endian, and then JSON. `Apply` may have 1 MB, everything else 256 KB. A length of 0 or above the limit closes the connection. Both sides send `Alive` every 2 seconds, and after 5 seconds without anything the other side counts as gone.

**The names in the JSON are those of the Rust types** in `crates/link`, such as `{"Seen":{"store":"Calls","seq":7}}` and `"Alive"`. In messages, a field that is not known is ignored. In a site, it is a mistake.

| From the server | Meaning |
|---|---|
| `Hello` | The version of the messages, the journal that it knows, and the last entry of each store that it has saved |
| `Alive` | |
| `Apply` | A whole site, and what it may remove |
| `Status` | Asks for the status |
| `Seen` | Every entry of a store up to this one is saved |

| From the engine | Meaning |
|---|---|
| `Hello` | The version of the messages, the formats of a site that it reads, the site that it uses, and its journal |
| `Alive` | |
| `Applied` | The site is in use. `saved` says whether it is on the disk as well |
| `Rejected` | The site broke a rule, with up to 100 of the rows that did. The one before stays in use |
| `Status` | Phones that are signed in, legs, memory, whether 000 can be reached, who was dropped, and warnings |
| `Done` | A request about voicemail was carried out, or why not |
| `Ring`, `RingOver` | An extension with sleeping phones rings, and how that ended |
| `Journal` | Something that happened, for the record |

There is no order to dial, to run something or to read a file.

### The site

The server always sends everything the engine has to know about the office at once: extensions with their phones, trunks, and the routes for emergency calls. [`crates/link/testdata/site.json`](../crates/link/testdata/site.json) is a small one with every field.

**Both sides run the same check,** `link::check`: the server before it saves a change, and the engine before it uses one.

| Part | Rule |
|---|---|
| The site | A known format and time zone. At most 500 extensions with 1,000 devices together, 10 trunks and 10 emergency routes |
| Extension | Its own number, and its own mailbox if it has one. At most 10 devices |
| Device | Its own ID. An app has its own connection key. A desk phone has none, and cannot be woken |
| Trunk | Its own ID. A host name or an IPv4 address, and a port that is not 0. 1 to 50 networks of the provider, each `/8` or smaller. 1 to 100 calls at once. An area code such as `07` |
| Emergency route | A trunk that exists and has no other route, a caller number of 8 to 15 digits, and an extension that exists for calls back |

**A site that breaks a rule is refused whole.** Three things also need a flag from the server, because they are usually an accident: a site without phones that replaces one with phones, a site from another database, and a site that removes the last route for 000. A site that never had a route is accepted, and the pages warn about it.

**One bad row must not block everything else,** such as removing a stolen phone. So the server leaves out the rows that `check` names, and warns about them on the pages.

**Versions.** An update of the engine waits for calls, so a new server with an older engine is normal. The engine says which formats it reads, and the server writes the newest of them that it knows. Both know the present format and the one before. Until the first release, the format is 1 and can still change.

### The journal

The engine writes down each call, each attempt to reach emergency services, each change of a trunk and each limit that was reached. There are two stores, `Calls` and `Emergency`, with 10,000 entries and a counter each. If one is full, its oldest entries go and are counted, so a flood of calls never pushes out an emergency attempt.

The server saves an entry and its number in one database transaction and then confirms it with `Seen`. An entry that it cannot read, for example from a newer engine, is kept as it is and confirmed, so that it cannot block the others. If the engine has lost its disk, its journal has a new ID, and the server starts counting again.

### What the engine keeps on its disk

| In `/var/lib/engine` | For |
|---|---|
| `lock`, `starts.json` | Only one engine can use the volume. How often it started within a minute |
| `sites/<format>/current.json`, `previous.json` | The last two good sites, with checksums. Written under a new name, saved and renamed |
| `emergency.json` | Only what 000 needs: the routes and their trunks |
| `registrations.json` | Where the desk phones are, and for how many seconds that is still good. Not until when, because the clock can be wrong after a power cut |
| `journal/`, `emergency/`, `journal-id` | The two stores |

**After a power cut** the engine reads the current site, or else the one before. If there is none, it starts without phones and says so. The last good site never runs out. The engine needs no server, no DNS and no right clock to start.

**If saved data makes the engine fail at every start,** it leaves out more each time: after three starts within a minute the registrations, then the current site, and then everything but `emergency.json`. Phones on local networks can then still call 000. What it left out is kept, and the status says what happened.

## Types

| Value | Rule |
|---|---|
| Extension number | 2 to 6 digits, and the first is not 0. A new one is not an emergency number and not six digits that start with 13, because those belong to businesses in Australia |
| Display name | 1 to 40 characters: letters of any script, digits, space, `.`, `'`, `-`. No space at either end, and at most 79 bytes. Accents typed separately are joined to their letter, and a curly apostrophe becomes a plain one |
| Device name | 1 to 64 characters on one line. Shown to the admin, never sent to the engine |
| Device ID, which is also its username | `d` and 16 random hex digits. Never derived from the extension |
| SIP password | 32 random characters, shown once. Only `md5(id:rusterisk:password)` is stored, because SIP needs it. It is a secret as well |
| Connection key of an app | 256 bits, stored hashed. The app shows it when it connects. Always replaced together with the password |
| Number that someone dials | See below |
| Call ID | A random UUID, version 4, in lower case. Never in a log |
| Voicemail message | 32 random hex digits. Also the name of its files |
| Mailbox | A number that is never used again for someone else |
| Mail address | One address in plain ASCII, at most 254 characters, without a name |
| Link key | 256 bits, works for 7 days, stored hashed. In a mail, to play one message or to confirm the address |
| Pairing code | 128 bits or more, single use, expires after 10 minutes, stored hashed |
| Device token | 256 bits, shown once, stored hashed |
| Account name | 1 to 32 characters: lower-case letters `a` to `z`, digits, `.`, `-`, `_` |
| Password | 12 to 128 characters of any kind, not one of the 3,000 most common ones, and not the account name. Stored with Argon2id |
| Setup code | 128 bits or more, single use, stored hashed. The first one is in `/data/setup-code` (mode 0600) and does not expire. Later ones expire after 24 hours |
| Recovery code | 80 bits or more, single use, stored hashed |
| Session | 256 bits in a cookie, stored hashed |

**A number that someone dials** is the user part of a `sip:` or `tel:` address. Percent signs are decoded, everything from the first `;` on is dropped, and so are spaces and `-.()`. What is left has 1 to 32 characters: digits, `*`, `#`, and a `+` only in front. So `000;phone-context=+61` is 000.

Secrets never print. In a log they are `(hidden)`.

## API

JSON over HTTP. Errors are `{"error": {"code": "...", "message": "..."}}`. Admin routes need a signed-in account, see "Signing in". Until the first account exists, they accept `Authorization: Bearer <admin token>` instead. That token is created on first start in `/data/admin-token` (mode 0600), and stops working for good when the first account is made. From then on it gets `401` with the code `admin_token_ended`.

A route must state who may call it. A route without a rule is refused.

| Route | Who | Result |
|---|---|---|
| `GET /healthz` | anyone | `200 {"status":"ok"}`, even when the engine is down |
| `GET /api/v1/status` | admin | `{"engine":"connected" or "unreachable","pending_changes":bool,"pending":{"since","reason"},"push":{"apns","fcm"},"mail","voicemail":{"state","bytes","limit"},"ignored_settings":[names],"certificate":{"expires_at","problem"}}`. `pending` is null when nothing is waiting, and `certificate` in development. `push` says if mobile phones can be woken: `ready`, `not_configured` or `failing`, and `mail` says the same of mail. The `state` of voicemail is `ready`, `full` or `unreadable`. `ignored_settings` names settings that are not valid, see "Network and settings" |
| `GET /api/v1/extensions` | admin | `[{"number","name","devices":[{"username","kind":"desk" or "mobile","name","platform","created_at"}],"nearly_full":bool}]`, with no secrets. A desk device has null for `name` and `platform`. `nearly_full` is about the mailbox, see "Voicemail" |
| `POST /api/v1/extensions` | admin | Body `{"number","name"}`. `201` with one desk device: `{"number","name","device":{"username","password","realm"},"applied":bool}` |
| `DELETE /api/v1/extensions/{number}` | admin | `200 {"applied":bool}`. Removes its devices too |
| `PATCH /api/v1/extensions/{number}` | admin | Body `{"name"}`. `200 {"applied":bool}` |
| `POST /api/v1/extensions/{number}/devices` | admin | Adds a desk phone, for example to replace a lost password. `201 {"device":{"username","password","realm"},"applied":bool}` |
| `POST /api/v1/extensions/{number}/pairing` | admin | `201 {"code","expires_at"}` |
| `DELETE /api/v1/extensions/{number}/pairing` | admin | Body `{"code"}`. `204`. The code stops working. `404` when it is not there any more, for example because a phone was faster |
| `POST /api/v1/extensions/{number}/new-person` | admin | Body `{"name"}`. `200 {"applied":bool}`. Gives the number to someone else, see "Voicemail" |
| `GET /api/v1/extensions/{number}/voicemail` | admin | `{"on":bool,"desk_listening":bool,"mail_to":text or null,"mail_confirmed":bool,"mail_recording":bool,"mail_link":bool,"nearly_full":bool,"can_play":bool,"messages":[message]}`. `can_play` says whether administrators may play messages at this site. A message is `{"id","left_at","seconds","from":{"number","name"},"heard":bool,"delete_on"}` |
| `PATCH /api/v1/extensions/{number}/voicemail` | admin | Body: any of `on`, `desk_listening`, `mail_to`, `mail_recording` and `mail_link`. `200 {"applied":bool}` |
| `POST /api/v1/extensions/{number}/voicemail/test-mail` | admin | `204` when the mail server has taken a test mail. Until the address is confirmed, it has the link for that. `409` with the code `no_mail_address` or `mail_not_configured`, `502 mail_failed`, or `429` |
| `GET /api/v1/voicemail/{id}/audio` | admin, if the site allows | `audio/wav`. `Range` works. `403 not_allowed` unless `RUSTERISK_ADMINS_PLAY_VOICEMAIL` is `yes`, 404 `message_not_found`, or `503 recording_unavailable` when the file cannot be read right now |
| `PUT /api/v1/voicemail/{id}/heard` | admin, if the site allows | `204`. The same errors |
| `DELETE /api/v1/voicemail/{id}` | admin | `204`, or 404 `message_not_found` |
| `GET /api/v1/device/voicemail` | device | `{"messages":[message]}`, for its own extension only |
| `GET /api/v1/device/voicemail/{id}/audio` | device | As for admins, always allowed |
| `PUT /api/v1/device/voicemail/{id}/heard` | device | As for admins, always allowed |
| `DELETE /api/v1/device/voicemail/{id}` | device | As for admins |
| `GET /api/v1/voicemail-link` | anyone holding a link, rate limited | The link key goes into `Authorization: Bearer`. `{"extension":{"number","name"},"message":message,"expires_at"}`. `403` with the code `link_expired`, or `invalid_link` for a key that is unknown or was ended |
| `GET /api/v1/voicemail-link/audio` | anyone holding a link, rate limited | `audio/wav`. `Range` works. The same errors |
| `PUT /api/v1/voicemail-link/heard` | anyone holding a link, rate limited | `204`. Marks the message of the link as heard. The same errors |
| `POST /api/v1/voicemail-link/renew` | anyone holding a link, rate limited | `204`. Mails a new link for the same message, to the confirmed address only. An expired key works here. `409` if mail is not possible now, as for a test mail |
| `POST /api/v1/voicemail-link/confirm` | anyone holding a link, rate limited | `204`. Confirms the address that the key was sent to |
| `POST /api/v1/pair` | anyone holding a code, rate limited | Body `{"code","device_name","platform":"ios" or "android"}`. `201 {"device_token","extension","name","sip":{"username","password","realm","ws_url","connection_key"},"applied":bool}` |
| `PUT /api/v1/device/push` | device | Body `{"provider":"apns" or "fcm","token","environment":"sandbox" or "production"}`. `204`, or `429` after 10 changes in a minute |
| `DELETE /api/v1/device` | device | `200 {"applied":bool}`. Signs this phone out |
| `DELETE /api/v1/devices/{username}` | admin | `200 {"applied":bool}`. Revokes a lost phone |
| `GET /api/v1/device/calls/{call_id}` | device | `{"state":"ringing", "answered" or "ended"}`, or 404 `call_not_found`. See "Waking a mobile phone" |
| `GET /api/v1/audit?before={id}&limit={1 to 100}` | admin | `{"entries":[{"id","at","refused","action","who":{"kind","name"},"address","extension","device","account","number"}],"more":bool}`, newest first, 50 unless `limit` says otherwise. The last four say what it was about: `account` is the account that was changed or tried, and `number` the emergency number that was called. `address` is null for what did not come over the network. `kind` is `account`, `admin-token`, `device`, `pairing-code`, `mail-link`, `command`, `system` or `unknown`, so that no account name can be mistaken for something else |
| `GET /api/v1/session` | anyone | `{"state":"setup", "signed_out" or "off"}`, or `{"state":"signed_in","account":{"name"},"expires_at"}` |
| `POST /api/v1/setup/start` | anyone holding the setup code, rate limited | Body `{"code","name","password"}`. `200 {"enrolment","totp_secret","totp_url"}`. Creates nothing yet |
| `POST /api/v1/setup/finish` | anyone holding the setup code, rate limited | Body `{"enrolment","totp"}`. `201 {"recovery_codes":[10 codes]}`, and signs in |
| `POST /api/v1/session` | anyone, rate limited | Body `{"name","password","totp"}` or `{"name","password","recovery_code"}`. `204` with the cookie, or `403` with the code `sign_in_failed`, whichever part was wrong |
| `DELETE /api/v1/session` | admin | `204`. Signs out |
| `GET /api/v1/accounts` | admin | `[{"name","created_at","last_sign_in_at"}]` |
| `POST /api/v1/accounts` | admin, confirmed | `201 {"setup_code","expires_at"}`. A setup code for one more person |
| `DELETE /api/v1/accounts/{name}` | admin, confirmed | `204`. Ends its sessions. The last account that can sign in stays: `409 last_account` |
| `POST /api/v1/account/authenticator/start` | admin, confirmed | `200 {"enrolment","totp_secret","totp_url"}`. The old authenticator still works |
| `POST /api/v1/account/authenticator/finish` | admin | Body `{"enrolment","totp"}`. `200 {"recovery_codes"}`. Replaces the authenticator and the recovery codes, and ends the account's other sessions |
| `PUT /api/v1/account/password` | admin, confirmed | Body `{"new_password"}`. `204`. Ends the account's other sessions |

The GUI is one page that shows what belongs to its address. Anyone may load it, because it holds no data.

| Route | Who | Result |
|---|---|---|
| `GET /` | anyone | The GUI, which shows the extensions |
| `GET /setup` | anyone | The same page, which asks for a setup code |
| `GET /extensions/{number}` | anyone | The same page, for one extension |
| `GET /activity` | anyone | The same page, with the audit record |
| `GET /account` | anyone | The same page, with the accounts |
| `GET /pair` | anyone | The same page. The address in a pairing QR code, for a phone without the app |
| `GET /voicemail` | anyone | The same page. The address in a mail, to play one message or to confirm an address |
| `GET /icon.svg` | anyone | The icon |
| `GET /assets/{file}` | anyone | Scripts and styles. Their names change with their contents, so browsers may keep them |

`applied` is false when the change is saved but the engine does not have it yet. The server keeps trying. Until then a removed phone still works, so whoever removed it must be told. Once it is applied, the phone cannot sign in, and its calls end within 5 seconds, except an emergency call.

`expires_at` is UTC, such as `2026-01-31T09:30:00Z`. A value that breaks a rule gets `400`, a number that is taken gets `409`, and a pairing code that is unknown, used or expired gets `403` with the code `invalid_code`. An extension has at most 10 devices, and pairing one more gets `409`.

In `GET /api/v1/status`, `since` is when the oldest change that is still waiting was made, and `reason` is a sentence for the admin.

In a message, `left_at` is UTC, and `delete_on` is the day on which the message will be deleted, in the time zone of the site, such as `2027-03-24`. `number` is null when the caller hid it, and can be faked by a caller from outside. `name` is null unless one of our own phones called.

### What the GUI has to say

- **Emergencies first.** While no phone line exists, the first words of every page are that these phones cannot call emergency services, and to use a mobile phone. That includes pages that are loading, that have a fault, or that nobody has signed in to.
- **Only what is known.** When the server does not answer, a page says that it cannot tell whether calls work, and to try one. It keeps the last warning about the engine. "Now rings", "removed" and "cancelled" are said only when the server has confirmed them. A new mobile phone "now rings" only if the server can also wake it. Otherwise the page says that it rings while the app is open. After a sign-out, the page says that a change was not done only if it knows that.
- **Shown once, never lost.** The password of a desk phone, a setup code and recovery codes stay on the screen until someone says that they are safe, even when the page changes or the session ends. If the answer that had them is lost, the page says what to do.
- **What goes and what stays.** Before a message is deleted or a number is given to a new person, the page says what will be gone for good. Where recordings are sent by mail, it says that they stay in the mail account.
- **Who else can see and hear it.** Above the messages of an extension, one sentence says who else sees who called, and who can play the messages.
- **A message is not lost by looking after it.** When an administrator plays a message, it stays new for the person that it is for. A button marks it as heard.
- **A link is for strangers.** The page behind a link in a mail does not ask who is signed in. It explains itself, and each of its ends says what to do next. An address is confirmed by a button and not by opening the link, because programs that check mails open every link in them.
- **The end of a certificate, in time.** Every page says when the certificate has a `problem`, or ends within 10 days, because after its end nobody can open the page that says so.
- **A pairing code works only while it is on the screen.** The GUI cancels it when the dialog is closed.

### Protecting the API

- **Audit record.** Every change, sign-in, refusal and emergency attempt is recorded with who, what and from where. The record is kept in the database, apart from request logs, so that a flood of requests cannot push it out. The newest 10,000 changes, 10,000 entries about messages, 1,000 sign-ins, 1,000 refusals and 1,000 emergency attempts are kept, each counted on its own. A refusal is recorded once a minute for each address, a token that does not work once an hour, and all of them together at most 60 times a minute. A sign-in with the right password and a wrong second factor is recorded as `second_factor`, because someone else may know that password. The answer does not say so. A link from a mail that does not work is recorded as `voicemail_link`. The GUI shows the record on the page "Activity".
- **What let someone in is checked again** when all of the request has arrived and its turn has come, because that can take half a minute, and a session, the admin token or a phone can be removed in that time. Changes made by people check it once more, inside the change itself.
- **Behind a proxy.** The forwarded client address is used only when the request comes from an address in `RUSTERISK_TRUSTED_PROXIES`. The limits for each address then apply to the client behind the proxy.
- **Guessing pairing codes and link keys.** After 10 failed attempts from one address in a minute, more get `429` with the code `too_many_attempts`. Attempts that work do not count.
- **Encryption.** If `RUSTERISK_URL` is `https://`, every answer has `Strict-Transport-Security` for a year. The address given to mobile apps must be `wss://`. Plain `ws://` is accepted only for this machine, for development. The address is `RUSTERISK_WS_URL`. Without it, pairing gets `409` with the code `no_app_address`.
- **Slow or many connections.** The server limits open connections and the time a client may take to send its headers. One address can have 32 of the 256 connections, unless it is a trusted proxy. When an address reaches that limit, the log says so, because it may be a proxy that `RUSTERISK_TRUSTED_PROXIES` does not name. One client can have 32 requests that are still arriving, also through a trusted proxy, and gets `429` with the code `too_many_requests` for one more. Admins, phones and pairing each have their own places for requests, and signing in and setup have places for checking passwords. A request takes one only when all of it has arrived.
- **The admin token** is for command-line use on the same machine, before the first account exists. It must never be entered in a browser.

### Signing in

People sign in to the web GUI with a named account, a password and a code from an authenticator app (TOTP). There is no default account or password, and no way to turn the second factor off.

**Nothing here stops the phones.** At its start the server first connects to the engine, and only then looks at `RUSTERISK_URL`, `/data/totp-key`, `/data/setup-code` and the keys for pushes. If the address is missing or wrong, or a file is damaged or cannot be read or written, the log says which. The server carries on without signing in: `GET /api/v1/session` says `off`, the GUI explains it, and everything that checks a password answers `503 sign_in_off`. Phones, the admin token and people who are signed in already carry on. Without an address, those people can only look, because the server cannot tell its own pages from those of another site. A damaged `/data/admin-token` stops only that token, and a damaged account only that account.

- **First account.** While there is no account, the GUI shows the setup page. It asks for the code in `/data/setup-code`, which only someone with access to the machine can read. The file is deleted when it has been used. Nothing is saved until the person has shown that their authenticator works. The `enrolment` from the first step is a 256-bit secret that lasts 10 minutes and allows five wrong codes. Deleting or resetting an account also cancels the setup codes it made, and so does changing its password or authenticator, because someone else may have made them.
- **Every account is an administrator** in the first release. An audit entry names the account. A refused sign-in is recorded with the name only if that account exists, because people type passwords into the name field by mistake.
- **Stored secrets.** Authenticator secrets are encrypted with the key in `/data/totp-key` (mode 0600), so that a copy of the database alone does not reveal them. Each is tied to its account. `rusterisk backup` saves it with the database, encrypted to a key that is not on the machine. Any other copy must keep the two apart. Without it the authenticators stop working, but recovery codes still do.
- **Lost authenticator or password.** A recovery code replaces the authenticator code once. To replace the authenticator for good, a signed-in person uses the account page. Someone with access to the machine can also run `rusterisk-server reset-account <name>`. It keeps the name, cancels the password, authenticator, recovery codes and sessions, and prints a setup code that works for that name only. It can be repeated, it is audited, and it works while the server runs.
- **Damaged accounts.** If the stored name or ID of an account makes no sense, nobody can sign in to it or reset it. The others still work, and such an account does not count when someone wants to delete the last one that can sign in. If all accounts are damaged, the way back in is `reset-account`, with any name. It shows their names, asks for a `yes`, and then removes them, which is audited. When the server starts the next time, it offers a setup code as it did the first time. Extensions and phones stay. This never happens by itself or over the network, because otherwise someone who can damage an account could make a new one.
- **Cookie.** `__Host-rusterisk`, with `Secure`, `HttpOnly`, `SameSite=Strict` and `Path=/`. A session ends after 30 minutes without use, and after 12 hours in any case. One that was last used in the future ends too, because the clock was wrong. Requests that a page sends by itself carry `X-Rusterisk-Background: 1` and do not count as use, and neither does `GET /api/v1/session`. The session ID changes at every sign-in.
- **Requests from other sites.** `RUSTERISK_URL` is the address of the site, `https://` except on this machine. Every changing request without a bearer token, including setup and sign-in, must have `Content-Type: application/json` and exactly that `Origin`. Anything else gets 403. `Host` and forwarded headers are never used for this, because a proxy can change them. Pairing is exempt, because the app sends no `Origin` and uses no cookie. Without the setting nobody can sign in.
- **Confirmed routes** also need `confirm` in the body, with `{"password","totp"}` or `{"password","recovery_code"}`, however recent the sign-in is. A wrong confirmation counts as a wrong sign-in, and five of them end the session.
- **Guessing.** A TOTP code works once, and only for the current half minute and its neighbours. Wrong attempts slow down further attempts for that name and for that address, up to a minute. An account is never locked. So that a stranger cannot keep the owner waiting either, a browser that has signed in before keeps a random `HttpOnly` cookie, stored hashed. It gives that browser its own delay and its own place for password hashing, and never any access. An unknown name is delayed in the same way and takes as long as a wrong password. Only a few password hashes run at once, with separate places for confirmations and for known browsers.
- **Page protection.** The server sends the GUI with a content security policy that allows only its own files: no inline script or style, no other sites, no framing. Recordings are played from the memory of the page, for which it has `media-src blob:`. They are never in the browser's cache. No secret is kept in the browser's storage, in an address or in a log.

## Calls

What someone dials is looked at in this order. The first that fits decides.

1. An emergency number, in any form. See "Emergency calls".
2. A feature code, such as `*97` for voicemail.
3. An extension.
4. An outside number, if the site allows its kind.

Nothing else is a number, and the phone gets 404.

**An extension rings on all its phones at once.** The first that answers has the call, and the others stop with the reason "answered elsewhere", so they show no missed call. That holds for a phone that answers at the same moment as well.

| What happens | The phone gets |
|---|---|
| The number does not exist | 404 |
| Everyone is busy or declines | 486 |
| Nobody answers, or no phone is signed in | 480 |
| There is no room, or no line | 503 |
| The phone may not call this number | 403 |
| The two sides have no codec in common | 488 |

With voicemail, the caller can leave a message instead of getting 486 or 480.

- **A call in progress can change.** Either side can put it on hold, go on or change its address with a new offer. Whoever does that agrees on it with the engine alone. The other phone is asked only if a codec that it may send is to go, or if packets need another length. If both make an offer at once, one of the two is made again a moment later.
- **A change can fail.** One that the other phone refuses is still made for the phone that asked, if the sound of both still fits. Otherwise that phone hears 488, and what was agreed before stays.
- **A failed transfer comes back.** If a call is transferred to a number that does not exist, is busy or does not answer, it rings the person who transferred it.
- **A transfer may never do more** than the phone behind it, and a caller number gives nobody any right.
- **Phones cannot forward calls** (302). Forwarding belongs to the site, where the limits hold.
- **Lines stay apart.** A call that comes in through a trunk reaches what the site says for its number, and never another line. Calls from a trunk are accepted only from its `networks`.
- **A removed phone** loses its registration and its calls within 5 seconds, except an emergency call. So does a phone with a new password, because someone else may have the old one.

## Emergency calls

The numbers are 000, 0000 (for people used to dialling 0 for a line), 106, 110, 111, 112, 117, 118, 119, 911, 933 and 999.

They are part of the program. No setting can add or remove one. `+61` in front of one of them is ignored. A trunk is sent 106 for 106, and 000 for all others, because 112 does not work from fixed lines.

**Who may call them.** Every phone that is signed in. A phone on a local network whose sign-in fails may as well, once it has answered one challenge with anything, because that proves its address. `RUSTERISK_EMERGENCY_WITHOUT_SIGN_IN` is on by default.

No limit for ordinary calls applies, on number, time or money. These are the only ones, so that one phone cannot use up what is kept free for all:

| | Signed in | Not signed in |
|---|---|---|
| At once | 2 for a device. A third ends the oldest one of that device | 1 for an address. A new one replaces it. 4 in all |
| When the trunk is full | Ends the newest ordinary call there | The same, once a minute |
| Transfer | Yes | No |

Ports, legs and memory for 20 emergency calls are always kept free.

**Trying the lines.** The routes of the site are tried in their order. The caller number is the one in the route: a real outside number of the site and never an extension.

- No reply for 2 seconds: the next trunk is tried as well. "100 Trying" is a reply, but after 5 seconds without ringing, sound or an answer the next one is tried all the same. A refusal: the next one at once.
- At most two are tried at the same time. The first answer wins, and the other one ends.
- A full trunk loses its newest ordinary call, and 000 is tried there again.

**When no line is left,** or there is none, the app gets 503 at once and hands over to the mobile's own dialler. A desk phone hears a sentence, again and again: "This phone cannot reach emergency services. Hang up, and use a mobile phone." If that cannot start within 200 ms, the phone gets 503. If the lines have replied but none rings for 15 seconds, the caller hears the sentence while the attempts go on, and is connected if one is answered after all.

**A transfer to 000** has no time limit any more. If it fails, the call goes back to the phone that transferred it. It never reaches voicemail.

**Every attempt leaves a record,** connected or not, on the disk of the engine and then in the audit record of the server. Writing it never delays the call.

**When 000 calls back.** For 24 hours after an attempt, every call to the number in the route rings the phone that dialled and the extension in `callback`, whatever the hours. After that it goes its normal way.

**The app never sends an emergency call here first.** It hands these numbers to the mobile's own dialler, which knows where the caller is.

**Until there is a line,** every emergency call is refused, and every web page says so in its first words.

## SIP

The engine speaks SIP over UDP with desk phones and trunks, and over a WebSocket behind the proxy with the app. It understands `REGISTER`, `INVITE`, `ACK`, `CANCEL`, `BYE`, `OPTIONS`, `REFER`, `NOTIFY`, and `SUBSCRIBE` for the lamp that shows new messages. `Allow` and `Supported` name only what works, and a message that needs more gets 420 or 405.

- **Signing in.** Every `REGISTER` and `INVITE` is challenged: Digest with MD5, because that is what desk phones know, `qop=auth`, and the realm `rusterisk`. A challenge is good for 5 minutes and for the address it was sent to, and an answer works once. An unknown device and a wrong password look alike.
- **Nothing is remembered** of a UDP sender that has not answered a challenge. It gets one reply, at most twice as large as its request, and only if it is on a local network.
- **Who may change a call.** Later requests must come from the same device, by its address, its connection or a new sign-in. The identifiers of a call prove nothing.
- **Where messages go.** To the address that the phone signed in from, never to one that a message names. For trunks, `Contact` and `Route` are followed within `networks`. Names in a message are never looked up.
- **One phone, one place.** A new registration replaces the old one. It lasts as long as the phone asks, from 1 minute to 1 hour.
- Every 30 seconds the engine asks each phone whether it is there. One that does not answer is not rung until it signs in again or answers the next time.

## Sound

Each packet is passed on when it arrives, and converted only if the two sides have no codec in common. Nothing is stored, except a message that someone leaves. A lost packet stays a gap with its number, so that the phone can hide it as usual.

| Codec | For |
|---|---|
| G.711 A and u | Everyone. Always the fallback |
| G.722 | Desk phones and trunks |
| Opus | The app |

An answer names every codec that both phones can do, the one in use first, because each side may send any of them. Sound in a codec that the other phone has given up is not passed on.

Keypad digits follow RFC 4733. The app encrypts its sound (DTLS-SRTP), and its certificate has to match what it said over its connection. Desk phones do not encrypt, so they belong on a local network or a VPN.

**Sound goes only to an address that has been proven:**

- **Desk phone:** at once to the address that it signed in from. To another one only after sound has come from there, and only on a local network.
- **Trunk:** only to its `networks`. When we call, at once. When the trunk calls, nothing before its ACK, because a forged call could aim our sound at someone. For an emergency call we also send to the address that the provider names in its answer, unless that is on a local network: the call must not stay silent because a list is incomplete.
- **App:** the addresses that it offers are ignored. We answer only connection checks that are signed with the password of this call, and then check that address ourselves. Until it answers, it gets at most 10 packets.

Sound of a desk phone is accepted only from its own addresses. The first packet of a round fixes address and port until the next one. The place that the phone named in its SDP can still take over until a second has passed and 50 packets have come from the first one.

## Limits

[`crates/types/src/limits.rs`](../crates/types/src/limits.rs) has every number, and no other file repeats one.

| What | Limit |
|---|---|
| Legs in all | 200, which is 100 calls between two people. 60 more are only for emergency calls |
| One leg | 512 KB of memory |
| Calls that a device starts | 4 at once. 2 of them to the outside |
| Phones that ring for one call | 32 |
| Longest call | 4 hours |
| Call without sound | After 60 seconds the engine asks the phone, and ends the call only if it does not reply. An emergency call ends only when both ends could not be reached for 10 minutes |
| SIP message | 8 KB over UDP, 32 KB from the app, 100 headers, 16 KB of SDP |
| Requests of a device | 20 a second. `BYE` and `CANCEL` are not counted |
| Offers in one call | 20 waiting |
| Failed sign-ins | After 10 in a minute, that device gets one answer in 5 seconds at that address. An emergency call is not held up by this |
| What is left of a call after its end | 4 KB for 32 seconds, and 500 of them in all |
| Sound | 1,500 bytes for a packet, 150 packets a second for a leg |
| Apps connected | 200, and at most 3 for each. A new connection closes the older ones once it has signed in |
| Connections without a valid key | 10 for an address, 100 in all, 10 seconds, 8 KB of headers |
| Number sent to a trunk | 20 digits and a `+` |
| Voicemail | See "Voicemail" |

## Network and settings

| Port | For | From |
|---|---|---|
| UDP 5060, on the office address only | Desk phones | Local networks. Everyone else is dropped unread and shown in the status |
| UDP 5062 and up, one for each trunk | Trunks | The `networks` of that trunk |
| UDP 10000 to 10519 | Sound of desk phones and trunks | Local networks and providers |
| UDP 3478 | Sound of all apps | The internet |
| TCP 443 | Pages and apps, through the proxy | The internet |

All ports for sound are opened at the start, so none can be missing for 000. The router of the office forwards two ports to the machine, TCP 443 and UDP 3478, and none at all if no app is used outside. Signalling is marked cs3 and sound ef.

If the office address does not exist yet when the engine starts, it tries again every second.

### Settings of the engine

| Setting | Meaning |
|---|---|
| `RUSTERISK_ADDRESS` | The office address: the one that phones know, written into messages. By default the address of the default route |
| `RUSTERISK_LISTEN` | The address to listen on, if it is not the office address, for example behind Docker's own network |
| `RUSTERISK_LOCAL_NETS` | The networks that desk phones can be on, separated by commas, each `/8` or smaller. By default all private ranges: `10.0.0.0/8`, `172.16.0.0/12` and `192.168.0.0/16` |
| `RUSTERISK_EMERGENCY_WITHOUT_SIGN_IN` | `yes` or `no`. Whether phones on local networks can call emergency services when their sign-in fails. By default `yes` |
| `RUSTERISK_SITE_FILE` | Reads the site from this file and not from the server. For trying things out. Without it, a new engine has no phones until the server sends a site. If the file is missing or wrong, the engine does not start |
| `RUSTERISK_LOG` | How much is logged, such as `info` or `debug` |

These are for tests only, and an engine in an office has none of them:

| Setting | Meaning |
|---|---|
| `RUSTERISK_TEST_RING_SECONDS` | How long an extension rings, in place of 30 seconds |
| `RUSTERISK_TEST_MAX_CALL_SECONDS` | The longest call, in whole seconds, in place of 4 hours |
| `RUSTERISK_TEST_SOUND_PORTS` | Other ports for sound |
| `RUSTERISK_TEST_PHONE_PORT` | Another port for desk phones |
| `RUSTERISK_TEST_SOCKET` | Another place for `engine.sock` |

### Settings of the site

| Setting | Meaning |
|---|---|
| `RUSTERISK_NAME` | The one name of the site, such as `pbx.example`. `compose.production.yaml` makes the next two from it |
| `RUSTERISK_URL` | The address people use for the web pages, such as `https://pbx.example`. Without it nobody can sign in |
| `RUSTERISK_WS_URL` | The address that the app connects to, such as `wss://pbx.example/ws`. Without it no mobile phone can be paired |
| `RUSTERISK_TRUSTED_PROXIES` | Addresses of the proxy in front of the API, so that limits apply to each client and not to the proxy. Name the proxy only, never its whole network |
| `RUSTERISK_TIMEZONE` | The time zone of the site, such as `Australia/Brisbane` |
| `RUSTERISK_EXTERNAL_ADDRESS` | The public address of the site. Empty if no phone is used outside |
| `RUSTERISK_CERTIFICATE` | `automatic` (Let's Encrypt, over port 443 only) or `own` (`fullchain.pem` and `key.pem` in `/etc/rusterisk/certificate`) |
| `RUSTERISK_PHONES_PER_ADDRESS` | Connections of apps from one address, for the proxy. Raise it if the router makes a whole office look like one address |
| `RUSTERISK_BRIDGE` | First three numbers of the Docker network that the proxy and the server are on. Default `172.30.77` |

The server does not stop when one of its settings is not valid. It logs the reason, carries on as if the setting were not there, and names it in `ignored_settings` of the status and on the web pages.

### The proxy

nginx passes `/ws` to the engine only with `Upgrade: websocket` and the subprotocol `sip`, and everything else to the server. It overwrites the header with the address of the client. The engine believes that address only because `ws.sock` accepts nobody but the proxy. The log has the time, address, kind of request, status, duration and limit, and never the address of a page, a call ID or a header.

It answers only for the name of the site. A connection that asks for another name in TLS, or for none, is refused before a certificate is shown.

With `automatic`, nginx's own module gets the certificate from Let's Encrypt and renews it. A renewed certificate does not touch open connections. A restart of the proxy closes them all, and calls in progress keep their sound, because that never passes the proxy.

## The app and the engine

- **It shows its key first.** The app sends its connection key in the `Authorization` header when it opens the WebSocket. Without a valid one it gets 401, and no SIP is read. The connection can then sign in only as the device of that key.
- **A 401 is no reason to forget the key.** An engine with an older site would otherwise force everyone to pair again. The key does not stop a stolen phone. Removing the phone does.
- **After every change of network** the app connects again, registers, and restarts ICE with a new offer for the call that it is in. Without that, sound comes back only after seconds.

## Waking a mobile phone

A phone in a pocket has no open connection, so it has to be woken before it can ring.

1. Someone calls an extension. Its desk phones ring at once.
2. If the extension has an app that a push can wake, the engine sends `Ring` with a new call ID and the extension. All phones of the extension get the same ID, and within a group each extension gets its own.
3. The server sends a push to every mobile phone of that extension that has a push token. It contains only `call_id`: at the top level for Apple, and inside `data` for Google. The Google message is data-only and high priority.
4. The app shows the system call screen, connects and registers.
5. The engine rings it with an INVITE that carries the same ID in `X-PBX-Call-ID`.
6. When the ringing ends, the engine sends `RingOver` with `answered`.

**Which registration counts.** For the first two thirds of the ringing time, only one that is newer than the call, because a suspended phone can look connected. After that, or if no push can come, any does. If the server is gone, an open app rings after 5 seconds at most.

**When a phone rings again.** After 503 or a lost connection, also while it rings, on its next registration. Busy or declined is final. A second INVITE with the same `X-PBX-Call-ID` replaces the first.

| Case | Behaviour |
|---|---|
| The caller hangs up before the phone connects | The app asks `GET /api/v1/device/calls/{call_id}` and gets `{"state":"ringing", "answered" or "ended"}`, or 404 `call_not_found` |
| Answered on another phone | The CANCEL carries `Reason: SIP;cause=200`, so the app shows no missed call |

The server keeps call IDs in memory only, for at most two minutes, and at most 1,000 of them. A phone gets an answer only for calls to its own extension.

### Sending pushes

Apple and Google tie the keys to the app, and a key can reach every phone that has the app. Push keys therefore stay with the app's publisher, on servers that the publisher runs. Anyone else who runs Rusterisk needs a build of the app under their own name, with their own keys. A relay, so that many sites can share one app without sharing its keys, is not in the first release.

| Setting | Meaning |
|---|---|
| `RUSTERISK_APNS_KEY_FILE`, `RUSTERISK_APNS_KEY_ID`, `RUSTERISK_APNS_TEAM_ID` | Apple's `.p8` key and the two IDs that belong to it |
| `RUSTERISK_APNS_APP_ID` | The app's identifier. Pushes go to `<identifier>.voip` |
| `RUSTERISK_FCM_KEY_FILE` | Google's service account file, limited to sending messages |

The two files are paths inside the container. A key itself never goes into a variable, because anyone who can look at the container can read those. Mount each file as a secret, which is read-only, with a `compose.override.yaml` beside `compose.yaml`:

```yaml
services:
  server:
    secrets: [apns-key, fcm-key]
secrets:
  apns-key:
    file: /etc/rusterisk/apns-key.p8
  fcm-key:
    file: /etc/rusterisk/fcm-key.json
```

The settings are then `RUSTERISK_APNS_KEY_FILE=/run/secrets/apns-key` and `RUSTERISK_FCM_KEY_FILE=/run/secrets/fcm-key`. On the host, the files belong to user 10001 with mode 0400, because that is who reads them in the container. They must be regular files. Anything else is refused, and so is one that cannot be read within 5 seconds, so that a drive that does not answer cannot hold up the start.

- A missing or wrong push setting is reported in the log and in `GET /api/v1/status`, as `"push":{"apns","fcm"}` with `ready`, `not_configured` or `failing`. It never stops the server. The GUI says so when something is `failing`, and when a phone is paired that nothing can wake. The keys are read at the start. The server then asks Google whether it accepts the key. With Apple, only the first push shows that. `failing` is about every phone. When Apple or Google refuses only one, for example because its token belongs to another app, that is in the log and not in the status.
- A push is worth sending only while the phone could still answer, so it expires 20 seconds after the call began, which leaves the phone 10 seconds to ring, and is tried again at most once. When there is no answer, the second attempt starts 6 seconds after the first with Apple, and 10 with Google, on a new connection.
- When Apple or Google says that a token is no longer valid, the server forgets it, unless the phone has sent a new one since.
- Keys, tokens and call IDs are never logged.
- A phone gets at most 10 pushes a minute, so that repeated calls cannot flood it. Desk phones still ring.
- For pushes, the server connects only to Apple's and Google's fixed addresses, over TLS. It never follows a redirect. The only other address that it connects to is the mail server in its settings.

In production, put the key files in `/etc/rusterisk/push`, owned by 10001 with mode 0400, and set `RUSTERISK_APNS_KEY_FILE=/push/apns-key.p8` and `RUSTERISK_FCM_KEY_FILE=/push/fcm-key.json` in `site.env`. `compose.override.yaml` is not read there.

**Pairing QR code:** `<server URL>/pair#code=<code>`. The code is after the `#`, so it is never sent in a web request or written to a proxy log. `ws_url` must be a `wss://` address that phones can reach.

**Feature codes** must never be `*` or `#` followed by an emergency number, such as `*112`.

## Voicemail

The engine takes messages, plays them on `*97` and is the only one that writes or deletes them. The server reads the files and asks for changes by the ID of a message. Whatever is wrong with voicemail or mail never stops a call.

**An emergency call never reaches voicemail,** not even when it was transferred and comes back.

### Taking a message

- A message is taken only when the extension has voicemail and nobody answered, everyone was busy, or no phone was connected.
- After a failed transfer, the person who made it is rung first.
- The caller can press only `#`, which ends the message. There is no way from here to any other number.
- What a caller sends as a name is thrown away. Of the number, at most 20 digits and a `+` are kept.

| Limit | |
|---|---|
| Length of a message | 3 minutes |
| Messages in a mailbox | 50 new and 50 heard |
| One caller | 10 messages an hour, and at most half of a mailbox. All callers without a number count as one |
| At the same time | 2 for a mailbox, 2 from a caller, 20 in all |
| Space | 2 GB in all, but a mailbox under 20 MB may go beyond that. 1 GB of the disk always stays free |

A full disk stops voicemail and never a call.

### Listening

`*97` opens the mailbox of the extension without a PIN, because whoever holds the phone can already call as its owner. It works only on our own phones, never by transfer or from outside. The keys are 1 again, 2 next, 3 delete and 9 for the greeting. It says "new message" or "old message", and nothing about who or when. That is on the page, in the app and in the mail.

**Shared desks.** Desk phones of an extension can be kept from listening. They then have no lamp either.

### Files

```
/voicemail/<mailbox>/greeting.wav
/voicemail/<mailbox>/<message>.wav    16 bit, 8 or 16 kHz
/voicemail/<mailbox>/<message>.json   left_at, seconds, number, device, heard
```

A recording grows as `<message>.part`. At the end it is saved and renamed, then the `.json` is written, and only then does the message exist. Parts that are left over from a crash are deleted.

The engine confirms each request to change or delete a message with `Done`, and the server repeats it until then. That a message was left is in the journal, but only as a hint to look at the folder now. The server also looks once an hour. A mail goes out once for each message.

**Prompts** are recordings of our own, and `prompts/` names the speaker, the date and the licence of each. A program that is released has no others.

### In the app and on the web pages

- Playing does not mark a message as heard. The app does that with `PUT .../heard`. For administrators, the pages have a button for it, because a message that only they have played is still new to the person it is for. The page of a link does it once the person has started to play the message, and never because the page was opened.
- `heard` and a deletion show at once. The server asks the engine, and repeats it until the engine has confirmed it.
- Messages are deleted after `RUSTERISK_VOICEMAIL_DAYS`, heard or not. There is room for 50 heard ones, so from 40 on the oldest of those go earlier.
- New messages have room for 50 too. From 40 on, the server marks the oldest ones as heard whose recording it has sent by mail. It never does that to a message that nobody has received. With 45 or more new messages, `nearly_full` is true, and the pages tell the administrator.
- Voicemail is on for new extensions. It is off for extensions from before it existed, until an administrator switches it on.
- Administrators see who left a message and can delete it. They can play it only if the site allows that.
- Everything is in the audit record: `play_voicemail`, `mark_voicemail`, `delete_voicemail`, `change_voicemail` (the settings), `confirm_mail`, `new_person`, and `listen_voicemail` for `*97`.

**A new person.** `new-person` gives the number a new name and a new mailbox. Messages, greetings, the mail address, links, mobile phones and pairing codes of the person before go. Desk phones stay, with their passwords.

### Mail

```
Subject: Voicemail for Reception (101) from 0412345678

Left: 24 Dec 2026, 09:31
Length: 0:42
Listen: https://pbx.example/voicemail#key=...
The link works for 7 days for anyone who has it.
```

- **Only to a confirmed address.** After a new address is saved, nothing goes to it but a test mail, which has the link `/voicemail#confirm=<key>`. If the old address was confirmed, it is told of the change.
- **Plain text.** Our own callers are named. A name that a caller sends never appears. With `mail_recording`, the recording is attached. Without `mail_link`, the last two lines are missing.
- **The link** is for people without the app. The page takes the key out of the address at once, and plays only after a click. The link can mark its message as heard, but can neither delete it nor open anything else. It ends when the message or the extension goes, the address changes, voicemail or `mail_link` is switched off, or a new person comes. When it has expired, the page offers to send a new one, which goes only to the confirmed address.
- **Limits.** 10 mails an hour for a mailbox and 100 for the site. For what is beyond that, one mail says how many messages there are. A mail that fails is tried again for 24 hours. A message older than 3 days is not mailed.
- **Always encrypted.** The server checks the certificate of the mail server, and sends nothing without TLS.

| Setting | Meaning |
|---|---|
| `RUSTERISK_SMTP_SERVER` | The mail server and its port, such as `mail.example:587`. Without it there is no mail |
| `RUSTERISK_SMTP_TLS` | `starttls` (default), or `tls` for a server that starts with TLS, usually on port 465 |
| `RUSTERISK_SMTP_USER`, `RUSTERISK_SMTP_PASSWORD_FILE` | How to sign in there, if needed. The password is a secret file, mounted like the keys for pushes |
| `RUSTERISK_SMTP_CA_FILE` | The authority of a private mail server, in PEM form. It is then the only one that counts |
| `RUSTERISK_MAIL_FROM` | The address that mail comes from |
| `RUSTERISK_ADMINS_PLAY_VOICEMAIL` | `yes` lets administrators play messages. Default `no` |
| `RUSTERISK_VOICEMAIL_DAYS` | How long messages are kept, from 1 to 3650. Default 90 |
| `RUSTERISK_VOICEMAIL_MB` | Space for all messages, in units of 1,000,000 bytes, from 10. Default 2000 |

Mail also needs `RUSTERISK_URL`, for its links. `mail` in the status is `failing` when a setting for it is missing or wrong, or when the mail server refused the last mail or could not be reached.

## The command `rusterisk`

It runs as root on the only phone system of an office, so a stop at any moment must leave what was there before, or what was going to be there. `tests/command/test.py` stops each command after every single step.

- **One set of volumes holds all the data.** Its name is in `RUSTERISK_DATA`. `/etc/rusterisk/state` says which release runs with which set, and which pair was there before. `update`, `restore` and `back` get another pair ready, stop all containers, and replace that file with one rename. `rusterisk start`, which the machine runs at every boot, starts what the file says. If a new pair does not start, the command goes back by itself.
- **A set that the file does not name is a leftover.** The next `backup`, `update` or `restore` deletes it. Nothing else deletes data.
- **What it needs from the server's image:**

| Command | Runs in | Must |
|---|---|---|
| `rusterisk-server snapshot` | `server`, or `database` while the server is down | Write a whole copy of the database to `/data/snapshot/rusterisk.db` with mode 0600, in the place of one that is there, and save it to disk |
| `rusterisk-server check-database` | `database`, on a set that is not in use | Fail if `/data/rusterisk.db` is damaged, or was changed by a newer release. A database of an older release is good |
| `rusterisk-server check` | `server` | Print each problem as `PROBLEM: what`, and in the next line `  To do: what`. Fail if there is one |
| `age`, `age-keygen` | `backup`, `restore` | Lock and open backups |

`backup`, `restore` and `database` in `compose.production.yaml` have no network, and Docker keeps nothing of what they print. A new volume with data has to be in the first two. Then backups and updates include it.

**Updates and calls.** An update of the server or the proxy touches no call. One of the engine ends the calls that are up. So the command gets the new engine ready, waits until no call is up while new calls still work, and then swaps the two. Then two test phones call each other. If they do not hear each other within 60 seconds, the old engine comes back, but never during an emergency call.

## Known limits

- Nothing protects a call from a phone that is already in it. Removing a phone ends its calls, but what was said before was heard.
- The sound of desk phones is not encrypted. Whoever can listen on the office network can hear it.
- A phone without any sign-in cannot answer a challenge, so it cannot call emergency services. Some phones refuse to dial at all then.
- A backup brings back messages that were erased and phones that were removed after it was made.
- An administrator can pair a phone with an extension or change its mail address, and so get at its messages. Both are in the audit record.
