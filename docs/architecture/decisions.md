# Decisions

Why Rusterisk is built the way it is, what each choice costs, and when to think again. Add a new one at the end, and do not rewrite an old one: say in it which one replaced it.

## 1. A call engine of our own, in Rust

**Decided:** Rusterisk has its own engine. It offers what an office expects from a PBX such as Asterisk, and contains none of its code.

**Why:** The aim is a phone system in which every limit, rule and message is ours to shape and test. Rust rules out a whole class of memory faults in a program that reads messages from strangers all day. And there is one program to understand, instead of settings that are generated for another one.

**Cost:** The most work of all choices. Older systems have met thousands of odd phones, and ours has met none. That has to be earned with real phones and real providers.

**Think again if:** real phones keep failing in ways that we cannot fix.

## 2. Two programs

**Decided:** The engine makes the calls, and the server does everything else.

**Why:** Pages, passwords and mail are most of the code and most of the updates. In one program, each of their faults and updates would end calls.

**Cost:** A protocol between the two, with versions, and changes that take effect a moment later.

**Think again if:** never, as long as calls matter more than pages.

## 3. The engine gets the whole site, as data

**Decided:** The server sends everything about the office at once, in typed data. The order of the rules is Rust code.

**Why:** With single changes, one that is lost makes the two differ for good. A whole site is right or refused. And because no rule can be typed in, no text can become one.

**Cost:** An office cannot invent its own call rules. New behaviour needs a new release.

**Think again if:** offices often need rules that we cannot foresee.

## 4. Call logic without sockets, clock or threads

**Decided:** `calls`, `sip` and `sound` are told what happened, and answer with what to do.

**Why:** The worst faults of phone systems need two things to happen at the same moment. Here a test can make them happen, every time, in fake time.

**Cost:** More code between the parts, and messages where a function call would be shorter.

**Think again if:** the messages between the parts become harder to follow than the calls themselves.

## 5. One thread owns all calls

**Decided:** All call logic runs in one thread, and sound in another.

**Why:** Transfers, groups and emergency calls concern several calls at once. One owner needs no locks. For a small office, the work is far below what one core can do.

**Cost:** A fault there could stop everything. So a panic is caught and ends one call, and a watchdog restarts an engine that hangs.

**Think again if:** one site needs thousands of calls at once.

## 6. SIP written by us, from the RFCs

**Decided:** We do not use a SIP library.

**Why:** Two things have to happen before anything about a message is remembered: the check of its size, sender and limits, and the question of whether it is an emergency call. We also have to be sure where every line comes from, because Rusterisk is given away under Apache-2.0. No library that we looked at offered both.

**Cost:** Several thousand lines, and every odd case is ours. Other SIP programs test against it, to find what we misread.

**Think again if:** a library with a clear history lets us decide before it remembers anything.

## 7. Sound of desk phones by us, sound of the app with `str0m`

**Decided:** RTP, G.711 and G.722 are our own. For the app we use `str0m` for ICE and encryption, behind an interface of our own, and Opus.

**Why:** Passing on RTP is little code, and has to be exactly right about where sound goes. Encryption is a lot of code, and nobody should write that alone.

**Cost:** `str0m` is young and changes often. We pin its version, put a check of our own in front of it, and look at its state before each release.

**Think again if:** it is no longer looked after. Nothing of it appears in our own types, so it can be replaced.

## 8. Packets are passed on at once

**Decided:** The engine does not collect packets to even out their timing.

**Why:** Each phone does that already. Doing it twice adds delay, and delay makes echo worse.

**Cost:** A desk phone has to cope with the uneven arrival of sound from mobile networks.

**Think again if:** tests with real desk phones and mobile networks sound bad.

## 9. SQLite

**Decided:** The server keeps its data in SQLite.

**Why:** One office has one server and few changes. There is no second service to run, watch and update, and a backup is one file. Calls do not need the database at all.

**Cost:** Two servers cannot share it, and it has to be on a local disk.

**Think again if:** someone needs several servers for one site, or a database that is hosted elsewhere.

## 10. The engine writes voicemail, and nobody else

**Decided:** Only the engine creates and deletes messages. The server reads the files, and asks for changes.

**Why:** With one writer, no message is half there, and nobody deletes a file that someone is listening to. Leaving a message works while the server is down.

**Cost:** A deletion on a page is finished only when the engine confirms it.

## 11. Emergency numbers are part of the program

**Decided:** No setting adds or removes an emergency number.

**Why:** One wrong setting could make 000 ring an extension, and nobody would notice until it matters.

**Cost:** Other countries need a release that knows their numbers.

**Think again when:** the first site outside Australia wants to use it.

## 12. The engine uses the machine's own network

**Decided:** In production, the engine's container is not behind Docker's network.

**Why:** Phones need hundreds of ports for sound, and the engine has to see the real addresses of senders to judge them.

**Cost:** The engine is less isolated than the other containers. It still runs without root, without capabilities and with a read-only file system.

## 13. Small at first

**Decided:** The first release has no overseas calls, queues, conferences, parking, lamps for colleagues or call pickup.

**Why:** Overseas calls are where fraud costs most. The others are useful, but each brings more states for a call to be in, and the first release has to prove the simple ones.

**Cost:** Some offices have to wait. The [backlog](../BACKLOG.md) has the list.
