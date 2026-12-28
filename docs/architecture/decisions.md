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

**Replaced in part by number 18:** no Opus, no conversion of sound beyond the two kinds of G.711, whether the app gets `str0m` was open again (number 19 settles it), and for desk phones we write the packet format of SRTP ourselves.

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

**Decided:** The first release has no overseas calls, queues, conferences, parking, lamps, call pickup, or listening to messages on a desk phone.

**Why:** Overseas calls are where fraud costs most. The others are useful, but each brings more states for a call to be in, and the first release has to prove the simple ones.

**Cost:** Some offices have to wait. The [backlog](../BACKLOG.md) has the list.

## 14. Overseas calls, closed until opened

**Decided:** An administrator can open single countries. This replaces the part about overseas in number 13. A table in the program says which number is in which country, and what is not in the table is closed.

**Why:** Offices call other countries, and without this they would keep a second phone system for it. Closed by default, with minutes of their own and a limit that no page can raise, one mistake costs a known amount at most.

**Cost:** The table has to be made from the lists of each country, and gets old. A new range is closed until the next release. So the first table is short.

**Think again if:** people often meet numbers that the table does not know.

## 15. The site describes offices, not only phones

**Decided:** A site has up to 10 offices, each with networks, an area code and a line of its own. The network that a phone calls from says which office it is in.

**Why:** Emergency services look up the address of the number that calls them. With one list of lines for everybody, they would drive to the wrong office.

**Cost:** The networks of the offices have to be entered and cannot overlap. An app on the road belongs to an office only by its number.

**Think again if:** a provider can be told the address of each call.

## 16. A page that calls gets a ticket and no password

**Decided:** The server of another system asks for a ticket, and its page opens one connection with it.

**Why:** Whatever a page holds, a script in that page can read. A ticket is worth nothing after a minute. And each new connection asks the other system again whether this person may still call.

**Cost:** While the other system is down, no page can connect again. Desk phones and apps do not notice.

**Think again if:** browsers let a page hold a key that it can use and not read, also for a WebSocket.

## 17. A front of our own, and no web server in between

**Decided:** One small program of our own in Rust ends TLS for web pages and for desk phones that connect over the internet, and passes the bytes on. It does not read SIP, and of HTTP only one thing, once apps can connect: whether the first request of a connection is for the engine. The server reads HTTP itself, and the engine reads SIP itself.

**Why:** With a web server in between, two programs read each request, and where they read it differently, an attacker gets through. A program that only copies bytes is small enough to read in an afternoon, and it runs twice, so that a crowd on the web pages never touches a desk phone. It also takes the place of the last program that was not ours. The encryption in it is by others (`rustls` with AWS-LC, which is C), as in the server.

**Cost:** What a web server does without being asked, we have to write and test in the server: limits for slow clients, for the size of a request and for each address. Certificates need a small program of their own.

**Think again if:** the server has to serve many sites or large files, which is what web servers are good at.

The contract has its rules, under "The front" and, for desk phones, under "Desk phones over the internet".

## 18. Sound is passed on

**Decided:** The engine does not convert sound between codecs, with one exception: between the two kinds of G.711, A-law and µ-law, it exchanges each byte by a table. Both sides of a call agree on one that both have, which for every phone, browser and provider is G.711, and G.722 is passed on where both sides speak it. There is no Opus. This replaces that part of number 7. Sound between us and a desk phone over the internet is encrypted with SRTP. Only an emergency call is also taken without it. We write the packet format of SRTP ourselves around ciphers that others wrote, and tests compare it with a second implementation. A handshake for keys is never our own code.

**Why:** Converting is the most processor time that a call can cost, and the libraries for it are C. Without it the engine stays small, a call costs almost nothing, and no library in the engine is C.

**Cost:** A call on a bad mobile network sounds worse with G.711 than it would with Opus. Whether the app and calls in the browser use `str0m` was open again, because it brings a library in C today. Number 19 decides it.

**Think again if:** people on mobile networks complain about the sound. The first answers need no converter: send the previous packet along with each one, or pass Opus on between two apps that both speak it.

The contract has the rules for both under "Sound".

## 19. The sound of apps and browsers: a handshake by others, the rest our own

**Decided:** Apps and pages in a browser get their sound through `crates/sealed`. The handshake for the keys (DTLS) is the library `dimpl`, with ciphers in Rust. The questions that prove an address (ICE) and the packet format of SRTP are our own, around ciphers that others wrote, as for desk phones in number 18. We answer such questions and ask our own, and there is no relay: the engine has an address that the phone can reach, and the phone finds it. This replaces what number 7 says about `str0m`.

**Why:** `str0m` brought a library in C, and far more than a server with a public address needs. What is left is small enough to read, and nothing in the engine builds C.

**Cost:** The packet format and the questions are ours to get right. Tests hold the keys and the stream to the examples of the RFC and whole packets to those that another implementation makes, random input goes to every reader, and a real browser calls through it in CI. `dimpl` is young, so its version is pinned and its state is looked at before each release. A phone behind a network that lets no sound out to our address cannot call, because there is no relay.

**Think again if:** many people sit behind networks that need a relay, or `dimpl` is no longer kept up.

The contract has the rules under "Sound".
