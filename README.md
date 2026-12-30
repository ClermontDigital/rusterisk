# Rusterisk

A phone system (PBX) for small offices, written in Rust from the ground up. It has its own call engine, and is designed for how an office works today. It does not use Asterisk, and is not a copy of it.

Desk phones, a mobile app, lines to the outside, voicemail by email, and web pages to look after it all.

> **Early development: not for real calls yet.** Phones can call each other through the engine. It can call the outside over the line of a phone provider as well, and nobody has tried that with a real provider yet. So take it that **000 and all other emergency numbers do not work**, and keep another phone for them. Nobody may rely on Rusterisk for emergency calls until that has been proven with a real phone line.

## Where it stands

| Part | State |
|---|---|
| Call engine | Phones sign in, call each other, talk and hang up. An extension can have several phones, and the first that answers has the call. Groups ring all their members, and a call that nobody takes goes on to a colleague or a group. A phone can put a call on hold, and the other one hears music. It can transfer a call, with or without asking first, and one that nobody takes comes back |
| How much the engine withstands | Hostile messages, lost packets, too much to do, and faults of its own: one that breaks a call ends that call and no other. Tested with 100 calls at once |
| Voicemail | A call that nobody takes ends in a message, after a tone, unless somebody has switched that off or sends such calls on. People listen to it on the web pages, or get it by mail. Another system that an office works in can let its people hear their messages on its own pages, and nobody else's. There is no greeting yet |
| Lines to the outside, with numbers, opening hours, limits for what they cost, and emergency calls | Built, from the engine to the web pages, and tested with made-up providers. No line has been tried with a real provider yet |
| Calls in a browser, for the pages of another system | Built. Somebody who is signed in to another system makes and takes calls on its pages, with a headset, and the sound is encrypted. The phone in a page talks in one call at a time, and the others wait. Two pages in Chrome call each other through the real server, the program in front and the engine, on one machine. Firefox, Safari, and a network with a router between the browser and Rusterisk have not been tried yet. See [browser/README.md](browser/README.md) |
| Desk phones outside the office | Designed, not built yet |
| Server: accounts, extensions, pairing, mail, pushes | Works with the new engine, and both are tested together. The engine says whose apps a push has to wake, and rings an app once it has signed in. The server's pushes are tested against a stand-in for the engine: nobody has tried the two together in this yet, or with a real mobile phone |
| The program in front, which encrypts the web pages and the connections of desk phones outside the office | Built, and tested by itself with stand-ins for the engine and the server behind it. Only the compose file for an installation starts it, and that is not for use yet |
| Web pages | Work, and are tested without a server |
| Installation, updates and backups | The scripts for updates and the compose file for an installation are built and tested, and not for use yet. [A guide](deploy/GUIDE.md) for a machine in Google Cloud or in an office is written, and nobody has gone through it on a real machine. Backups are not there |
| Mobile app and SDK | In a repository of their own, not public yet. The app cannot connect to the new engine yet. A page in Chrome that stands for it, with the same library for calls (JsSIP), pairs, signs in, and makes and takes calls through the real server, front and engine |

The engine, the server and the program in front of them, which encrypts the web pages and the connections of phones outside the office, are written in Rust. The web pages are TypeScript, the database is SQLite, and the tests that place calls between softphones are Python.

## Fast, secure, lightweight, and without faults

These are the goals. Where a goal can be measured, a test fails when we miss it, on every change.

| Goal | Measured | The tests allow |
|---|---|---|
| The time that sound needs through the engine, with 100 calls at once | Less than 0.05 ms for half of it, less than 1 ms for 999 of 1,000 packets | 0.2 ms and 5 ms |
| 200 phones sign in, 100 calls begin | 0.2 s each at most | 1 s each |
| Memory of the engine's own with 100 calls | 4.2 MB | 5 MB |
| What calls between desk phones leave behind in signalling, the exchange and sound, counted piece by piece in fake time | Nothing: they hold as little in the last third of 1,440 calls and 960 sign-ins as in the third before it. Signalling held 114 bytes more near the end, in no new piece | No piece, and 384 bytes in each of the three |
| Work for one processor with 100 calls | 7 to 22 %, measured 21 times in ten runs | 50 % |
| 100 calls at once, hung up and placed again for half an hour, which are 17,100 calls. This runs by itself and not on every change | Every call is written down and no packet is lost. At most 23 of 17 million packets were later than 5 ms, with 9 to 16 % of one processor and 5.9 MB at most, measured three times. 0.02 and 0.05 MB more at the end than in the middle, measured twice. In 90 minutes, measured once, it was 0.16 MB, which is more than the test allows, and why is not known | 1 packet in 1,000 lost or late, 50 %, 8 MB, and 0.15 MB more at the end than in the middle |
| Size of the engine's image, which has nothing in it but the program | 5.7 MB | 6 MB |
| From its start until phones can call | 0.06 to 0.15 s | 0.5 s |
| The time that a message needs through the program in front, with TLS | 0.01 to 0.04 ms for half of them, depending on the machine. That is 1.0 to 2.3 times what the same machine needs for it without TLS and without the program | 0.1 ms, and 3.4 times |
| Memory of its own that the program in front takes with 450 desk phones connected, and the size of its image | 9.6 MB and 4.8 MB | 11.5 MB and 6 MB |

Measured in December 2026 on the machines on which GitHub runs our tests, between desk phones, with G.711 and without encryption.

**Secure:** on the port for desk phones, strangers from outside the office network get no answer and take no memory. On the port for pages they get a few places, each for a minute at the most while nothing passes. No container runs as root, and no program has `unsafe` code of our own in it. Programs send random messages to every parser of the engine and of the front on each change. [More about security](docs/architecture/security.md).

**Without faults** is a goal that nobody can promise. So the engine is built to survive its own: tests break it on purpose while people talk, and one fault ends one call and no other. [What proves which rule](tests/README.md#what-proves-which-rule).

## Try it

You need Docker and two softphones, such as Linphone and Telephone on a Mac.

```sh
tests/try.sh
```

It starts the engine, prints a username and a password for each phone, and removes everything again when you press Ctrl+C. The first time it has to build the engine, which takes several minutes. With `--network`, a mobile phone in the same Wi-Fi can take part.

## Work on it

You need Rust 1.91 or later. The call tests need Docker as well.

```sh
cargo test --workspace    # everything that needs no real phone, with a whole office in fake time
cargo test --manifest-path crates/office/leaks/Cargo.toml    # what calls leave behind in memory
tests/run.sh              # real calls between softphones, and what each side hears
```

[CONTRIBUTING.md](CONTRIBUTING.md) says what a change has to pass, and how to send one. A hole that somebody could use is reported in private, as [SECURITY.md](SECURITY.md) says.

Whoever tries the program in front by hand: it takes the connection of a page as ended, both ways, as soon as the client says that it sends nothing more. A browser says that when it has its answer. A tool that reads a question from a pipe says it when the pipe is empty, and then gets no answer, so keep the pipe open until the answer has come. And the program asks itself from 127.0.0.1 whether it is well, and passes nothing on that comes from there. So it must not run where its clients seem to come from that address, as with the network of the host or behind a proxy on the same machine. Its log says so when that happens.

| Folder | Contents |
|---|---|
| `crates/` | The engine |
| `server/`, `web/` | The server and its web pages. See [web/README.md](web/README.md) |
| `browser/` | The phone for the pages of another system. See [browser/README.md](browser/README.md) |
| `tests/` | Calls between real softphones. See [tests/README.md](tests/README.md) |
| `docs/` | How it works, and why |

## How it is made

This is the design. The table above says what works today.

- **The engine makes the calls and needs nobody for it.** It keeps everything on its own disk, so calls go on when the server stops or the internet is away.
- **The server does everything else:** web pages, accounts, the database (SQLite), mail, and waking mobile phones.
- **Emergency calls come first.** They have memory, ports and queues of their own, and will take a line from an ordinary call if they must.
- **All call logic can be tested in fake time,** with a whole office in one process and a network that loses packets.
- **No `unsafe` code of our own in any program,** and every dependency has a licence that suits Apache-2.0. One test counts memory with an allocator of its own, which needs such code. It is kept apart from everything else and is in no program.

Read more:

- [Architecture guide](docs/architecture/README.md): the parts, how a call runs, security, and why it is built like this, with pictures
- [Architecture contract](docs/ARCHITECTURE.md): every message, limit, port and setting
- [Backlog](docs/BACKLOG.md): what is left for later

## Planned for the first release

- Extensions, lines of phone providers, call routing, ring groups and business hours
- Emergency calls over every line that works, with a clear answer when none does
- Voicemail on the phone, in the browser, in the app and by email
- Mobile calling, with an SDK so that other apps can connect
- A single installation on a Linux machine, with containers

## Licence

Rusterisk is licensed under the [Apache License 2.0](LICENSE).

The web pages contain React and uqr under the MIT licence, and the Atkinson Hyperlegible fonts under the SIL Open Font License. The server's list of common passwords comes from SecLists, under the MIT licence. The texts for the fonts and the list are in [web/public/licences](web/public/licences). Those for React and uqr go into the pages when they are built.

## Affiliation

This is an independent project. It contains no code of Asterisk, and is not affiliated with, endorsed by or sponsored by Sangoma Technologies, the Asterisk project or the Rust Foundation. Asterisk and Rust are trademarks of their owners.
