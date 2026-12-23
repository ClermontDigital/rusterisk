# Rusterisk

A phone system (PBX) for small offices, written in Rust from the ground up. It has its own call engine and does what an office expects from a PBX such as Asterisk, without using Asterisk.

Desk phones, a mobile app, lines to the outside, voicemail by email, and web pages to look after it all.

> **Early development: not for real calls.** There is no line to the outside, so **000 and all other emergency numbers do not work**. Keep another phone for them. Nobody may rely on Rusterisk for emergency calls until that has been proven with a real phone line.

## The new engine is on its way

Rusterisk began as a management service for Asterisk, and **this branch still has that older version**. It gets no more work. The new one, with its own call engine, is on the branch [`feat/engine`](https://github.com/ClermontDigital/rusterisk/tree/feat/engine) and replaces it as soon as it has been tested and reviewed. [Pull request 1](https://github.com/ClermontDigital/rusterisk/pull/1) shows how far it is.

| Part | State |
|---|---|
| Call engine | Phones sign in, call each other, talk and hang up. An extension can have several phones |
| Hold, transfer, voicemail, lines to the outside, emergency calls | Designed, not built yet |
| Server: accounts, extensions, pairing, mail, pushes | Being moved to the new engine |
| Web pages | Work, and are tested without a server |
| Mobile app and SDK | In a repository of their own, not public yet |

To try the new engine with two softphones, you need Docker:

```sh
git clone --branch feat/engine https://github.com/ClermontDigital/rusterisk.git
cd rusterisk
tests/try.sh
```

## How it is made

- **The engine makes the calls and needs nobody for it.** It keeps everything on its own disk, so calls go on when the server stops or the internet is away.
- **The server does everything else:** web pages, accounts, the database (SQLite), mail, and waking mobile phones.
- **Emergency calls come first.** They have memory, ports and queues of their own, and will take a line from an ordinary call if they must.
- **All call logic can be tested in fake time,** with a whole office in one process and a network that loses packets.

The [architecture guide](https://github.com/ClermontDigital/rusterisk/blob/feat/engine/docs/architecture/README.md) explains the parts, how a call runs, security, and why it is built like this, with pictures. The files in [docs](docs) on this branch describe the older version.

## Planned for the first release

- Extensions, lines of phone providers, call routing, ring groups and business hours
- Emergency calls over every line that works, with a clear answer when none does
- Voicemail on the phone, in the browser, in the app and by email
- Mobile calling, with an SDK so that other apps can connect
- A single installation on a Linux machine, with containers

## Licence

Rusterisk is licensed under the [Apache License 2.0](LICENSE).

The older version on this branch builds a container image that also contains Asterisk, PJSIP and other software under their own licences, including the GPL version 2. It talks to Asterisk as a separate program, and this repository does not include the source code of Asterisk. The new engine does not need or contain any of it.

## Affiliation

This is an independent project. It is not affiliated with, endorsed by or sponsored by Sangoma Technologies, the Asterisk project or the Rust Foundation. Asterisk and Rust are trademarks of their owners.
