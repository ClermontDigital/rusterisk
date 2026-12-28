# Architecture

This is the contract between the parts of Rusterisk. If code and this page disagree, fix one of them in the same change. New here? The [architecture guide](architecture/README.md) explains the same design with pictures, and why it is built like this.

> **The engine is being built.** This page says how Rusterisk works when it is finished. The [README](../README.md) says what works today, and the [backlog](BACKLOG.md) what comes later. Until an emergency call has been proven with a real phone line, nobody may rely on Rusterisk for one.

**Planned** in front of a section, a row or a sentence means that no program does it yet. In front of a heading in bold it holds for everything below it, with its lists and tables, up to the next heading, in bold or of a section. It is written down so that the other parts can be built to fit. "What is there today" has everything else that is still missing.

## What it is

Rusterisk is a phone system for small offices: desk phones, mobile phones and calls in the browser, lines to the outside, voicemail, and web pages to look after it all. One installation is a **site**: one company, with up to 10 offices. It is written in Rust and has its own call engine. It contains no code of Asterisk or of any other phone system.

Two programs do the work. The **engine** makes the calls. The **server** has the pages, the accounts and the database, sends mail and wakes mobile phones. Pages, passwords and mail are most of the code and most of the reasons to update or to fail. In one program, a fault or an update there would end calls. In front of both stands a small one, the **front**, which ends TLS and passes the bytes on.

## What is there today

| | State |
|---|---|
| Calls between desk phones, groups, where a call goes that nobody takes, changes to a call, transfers, what happens when a part fails | Work, also if the way leads to a number outside, which no page offers yet. At messages, whoever calls can leave one. At a sentence it ends, because the engine has none yet. So nobody rings without an end or hears silence |
| The link: `Hello`, `Alive`, `Apply`, `Status` | Works. A new site is checked and in use at once, and the engine keeps it on its disk. `saved` says whether that has gone well |
| The site and its rules, all messages of the link, all entries of the journal, the form of numbers, the table of prefixes | Can be written, read and checked. Both sides can be built against them |
| Which phones of a kept site count | Works. The engine uses a site from its disk whole only if it is the last one that the server has sent. Of any other, only the desk phones count that are still in `devices.json`. See "What the engine keeps on its disk" |
| Offices, lines, outside numbers, hours and limits | Work, and are tested in an office of made-up phones and made-up providers: signing in at a provider, calls out and in, hours, minutes and their limits, a call to 000 over a line, and 000 calling back. **No line has been tried with a real provider yet.** At a site without a line, an outside number gets 404. A call to 000 gets 503 and is written down, and the status says for each office `NoTrunkAnswers`, or `NoRoute` if the site has no route |
| Emergency calls | They go out over the lines of the site, as the section "Emergency calls" says. At a site without a line, a call from a phone that is signed in gets 503 at once, and is in an entry of its own, or in the `more` of a later one, see "The record". Room for these calls is kept free, and the limits for new calls in a second hold. The sentence for desk phones is built and tested. The engine does not use it yet, because there is no recording of it. Until then a desk phone gets 503 like everybody else once no line can be reached. A phone on a local network whose sign-in fails gets 503 as well once it has answered a challenge, and 401 if `RUSTERISK_EMERGENCY_WITHOUT_SIGN_IN` is `no`, which holds only once the engine has the whole last site. Both are written down. Whatever else the section "Emergency calls" marks as planned is not built. |
| G.722 | Not in the engine yet |
| Voicemail | Works: the engine takes messages, and the server lists, plays and mails them, and has the engine change them. Before the tone there is no greeting yet |
| Feature codes | One: `*99`, the sound check, which a page of another system calls before it says that it can be rung. See "Calls" and "Calls in the browser". No other code is in the engine yet |
| Waking a mobile phone | The engine says whose apps a push has to wake, rings an app once it has registered, and says how the ringing ended, as "Waking a mobile phone" has it. That is tried with made-up apps and a made-up server. The engine and the real server have not run together in this yet, and no real mobile phone has been woken |
| Apps and browsers | An app gets in with its connection key and a page of another system with a ticket, both through the front for pages, and the engine carries their calls and their sound. `browser/` has the script for such a page. All of it is tried with made-up apps and pages in the tests. In Chrome, two such pages call each other through the real server, front and engine, and so does a page that stands for a mobile app: it uses JsSIP, pairs as a phone does, and gets in with its connection key. No real mobile phone has connected yet, and no browser but Chrome. See "Calls in the browser" |
| The journal | Works in the engine, for `Started`, `Began`, `Rings`, `Answered`, `Ended` and `Emergency`. The others come with what they are about. The server keeps all of them |
| The server | Works with the link of the new engine: phones, the journal, waking phones, the status. The tests run both programs together, and stop, kill or hold up either of them. Some of it is tested against a stand-in for the engine: waking phones, which the engine can do by now, and what it does only after a long time, which are the longer waits for a site that it goes on failing with, and a site that it tries again by itself. The routes under "API" exist, and those under "Planned routes" do not. The status has no `certificates` yet |
| The container of the server | In `compose.yaml` for development, beside the engine. It has no port, and nothing passes browsers on to it there |
| The front | Built and tested by itself, with an image for desk phones and one for pages. No installation runs it yet, and the engine does not take phones from it yet |
| Certificates from Let's Encrypt | The program orders the one for pages, and is tested against a stand-in for Let's Encrypt. No installation runs it yet. The one for desk phones is not ordered yet, so a person has to bring it |
| The guide for an installation, backups | Not there. The compose file for an installation and the scripts for updates are, and are not for use yet, see "Containers" and "Installation, updates and backups" |

## Principles

1. **Calls do not depend on the server.** The engine keeps all it needs on its own disk. If the server, its database or the internet is down, calls inside the office go on, and so do calls through every line that still works.
2. **Emergency calls come first everywhere.** They have room of their own in every queue, in memory and on every line. No limit that is meant for ordinary calls applies to them.
3. **The rules are code, and the site only fills them in.** What happens to a call is decided by Rust code in a fixed order. The server sends typed data that is checked before it is used. Nothing that someone types becomes a rule, a command or a file name.
4. **Everything is denied by default.** No calls without signing in, except to emergency services. No default passwords. No order that lets the server dial, run a program or read a file on the engine.
5. **What comes from outside is measured before it is read.** Size, sender and limits come first, then the parser, and only then is anything remembered.
6. **A fault ends one call and not all of them.**

## What it does not do

The first release has none of these: phones that ring in turn, calls to satellite and premium numbers, SIP over TCP without TLS, encrypted lines, IPv6 for calls, apps on networks that block UDP, forwarding set on the phone, listening to messages on a desk phone, lamps that show new messages or who is on the phone, picking up a colleague's call, parking, queues, conferences, and fax. Calls overseas are closed until an administrator opens a country.

## Layout

| Path | Contents |
|---|---|
| `crates/types` | Numbers, names, addresses, what the parts of the engine say to each other, and the limits that more than one part needs |
| `crates/link` | What the engine and the server say to each other, the site, and the rules for it |
| `crates/calls` | All call logic |
| `crates/sip` | SIP, written from the RFCs |
| `crates/sound` | SDP, RTP, and the way of the sound from one phone to the other |
| `crates/messages` | Voicemail files, and the rules for who may leave a message |
| `crates/sealed` | Sound that nobody on the way can hear, for apps and pages in a browser: the questions that prove an address (ICE), the handshake for the keys (DTLS), and SRTP |
| `crates/webs` | What goes through a WebSocket, as the side that was called has it. The front reads the request that opens one with it, and the engine the frames |
| `crates/names` | One question to a name server, and what its answer says. It uses nothing else |
| `crates/preface` | The line in front of a connection that the front passes on, and the form of the front's file `problem`, see "The front". The server reads both |
| `crates/front` | The program `rusterisk-front`: ends TLS for desk phones and for pages, and passes the bytes on |
| `crates/certificates` | The program `rusterisk-certificates`: orders the certificate for pages from Let's Encrypt. **Planned:** the one for desk phones too |
| `crates/steady` | The queue of the log and the watchdog, see "Inside the engine". It uses nothing else, so that other programs can have both |
| `crates/engine` | The program `rusterisk-engine`: sockets, clock, threads and disk for the crates above |
| `crates/office` | A whole office in one process, in fake time. Only for tests |
| `server/` | The program `rusterisk-server`: API, sign-in, database, pushes and mail |
| `web/` | The web pages, in TypeScript. Built into static files that the server image contains |
| `browser/` | `rusterisk-phone`, the script with which the pages of another system make calls. Its tests run in Node, against a made-up browser and engine |
| `tests/` | Call tests with real softphones |

The mobile app lives in a separate repository.

## Containers

**Planned:** an installation runs with `deploy/compose.yaml`. The file is there and is not for use yet: it publishes no port for either front, has no `certificates`, and has never run with the real images. The `compose.yaml` at the top of the repository is for development. It has only `engine` and `server`, with the users, rights and sockets that stand here, and the engine behind Docker's own network.

| Service | Network | User | Notes |
|---|---|---|---|
| `engine` | the host's | 10002 | Calls. The only one that providers and phones on a local network reach directly |
| `phones` | its own, no answer from outside | 10004 | TLS for desk phones on TCP 5061. Copies bytes to the engine |
| `web` | its own, no answer from outside | 10003 | TLS on TCP 443. Copies bytes to the server |
| `server` | its own, no port | 10001 | Pages, API, database, pushes and mail |
| `certificates` | its own, no port | 10005 | Orders the certificate for pages from Let's Encrypt. **Planned:** the one for desk phones too. Not needed with certificates of one's own |

`phones` and `web` are the same program, see "The front". They run apart, so that a fault or a crowd on 443 never touches a desk phone. The engine uses the host's network, because publishing hundreds of ports for sound through a bridge is slow and hides the addresses of callers.

**Networks.** `phones`, `web` and `server` each have a network of their own, which is fixed and which no phone is on. What they have to say to each other and to the engine goes through sockets: `web` to the server, and the server to the engine. **Planned:** `phones` to the engine. The two fronts only answer: a connection that one of them opens by itself gets no answer from outside the machine. The two fronts ask no name server. The server does reach the outside, for mail and pushes.

All containers run without root, with a read-only file system, without capabilities, with `no-new-privileges`, with a memory limit and no swap, and without core dumps, which would hold passwords, keys and the sound of calls. The Docker socket is never mounted. The server gets at most one processor, and a quarter of what the engine gets when all are busy, because checking passwords takes a lot.

**Planned:** they come back after a restart of the machine, and go on while Docker itself starts again. When memory runs out, `server`, `certificates` and `web` go before `phones` and `engine`.

The images of `engine`, `phones`, `web` and `server` have a health check. An update goes by it, and it never restarts anything. The one of `certificates` has none.

| **Planned:** below `/var/lib/rusterisk`, which only root can enter | Written by | Read by |
|---|---|---|
| `server`, in the container `/data` | `server` | |
| `engine`, in the container `/var/lib/engine` | `engine` | |
| `voicemail`, in both containers `/voicemail` | `engine` | `server` |
| `trial`, in the container `/trial`: whether a new server is on trial | root | `server` |
| `copies`: the database from before the last update, for a week | root | nobody |
| `tls/phones` and `tls/web`, in the container of each front `/tls`, see "The front" | `certificates`, or a person | that front |
| `certificates`, with the account key. Only its user can enter it | `certificates` | |
| `certificates-state`, with `state.json`: how the orders go | `certificates` | `server` |

`certificates` has three of these folders and can write in all of them: `tls/web` at `/tls/web`, `certificates` at `/certificates`, and `certificates-state` at `/certificates-state`.

The sockets `engine.sock` and `web.sock` are in volumes of their own, in memory (`tmpfs`), that belong to the program that opens them. If they were on the disk, a disk that hangs would hold up the engine as well. Each accepts only the users that it is for, which the kernel vouches for: `engine.sock` the server, and `web.sock` the front for pages and the server itself, for its own commands. Beside `engine.sock` is `engine.sock.lock`. The engine has it locked for as long as it runs, so no second one opens the same socket. Only the engine's user can open that file, so nobody else can hold it. **Planned:** the same holds for `phones.sock`, with the front for desk phones, and for `ws.sock`, with the front for pages. The file `problem` of each front is in such a volume too.

## Inside the engine

`calls`, `sip` and `sound` have no sockets, no clock, no threads and no async code. They are told what happened and when, and answer with what to do. So a test can run a whole office in fake time, with a network that loses, doubles and reorders packets.

| Thread | Owns |
|---|---|
| Network | The sockets for SIP, and `Sip` |
| Apps | The connections of apps and pages, which the front for pages brings to `ws.sock`. Each has shown its key or its ticket before anything of it reaches the network thread, and one that is slow or silent holds up nobody else. **Planned:** only the compose file of an installation has the volume for `ws.sock` |
| Exchange | `Exchange`: every call and all the rules |
| Sound | The sockets for sound, and `Sound` |
| Link | The connection of the server. Reads and checks a whole site without holding up a call |
| Disk, two | The site and the journal, and recordings |
| Log | What the engine writes to its output. While Docker is stopped, nobody reads that. So no other thread ever waits for it: what has no room is counted, and the log says where lines are missing and how many. Warnings have some room of their own. **Planned:** so does each call to 000. Each entry is one line of at most 4,000 bytes, whatever text of others is in it. When the engine ends, also by a panic, it waits up to a second for its last lines. If the system ends it at once, such as by a kill, for want of memory or after a second panic, they can be lost |
| Watchdog | Looks once a second whether every thread has moved on, but not those for the disk and the log, and ends the process when one has missed five checks in a row. It counts checks and not seconds, so a machine that was paused loses no calls |

One thread owns all calls, because a transfer, a group, a limit and "an emergency call takes the place of another call" concern several calls at once. With one owner there are no locks.

**A leg** is one phone in one call. A call between two people has two, and a phone that rings has one. Each has an ID that is never used twice. After a leg has ended, whatever still arrives for it is ignored.

**Queues.** Between two threads there are two queues, one for emergency calls and one for all others, and a leg stays in the one it began in. **Planned:** there is one exception. An end that makes room for a call to 000 goes into the queue for emergencies, and if it overtakes the beginning of its own call there, that call never goes out. Each queue keeps its own order and has a fixed size. The emergency queue overtakes the ordinary one, never the other way round, and there is no fixed order between the events of `sip` and those of `sound`. The last places of each queue are only for endings, so an ending always fits. When a queue is three quarters full, new ordinary calls get 503.

**A panic ends one call.** The calls that a step concerns are taken out of the table before it runs and put back when it is done. If it fails, what it wanted to do is thrown away, and its legs are ended. The phones hear of that at once: one that is calling gets 500, or 503 without `Retry-After` if it calls 000, one that rings stops, and one in a call is hung up. A connected emergency call is the exception: it goes on as two legs with sound between them until one side hangs up. Numbers of calls are counted from the legs that exist, so they are right again at once.

**When a whole part fails or hangs,** the engine ends and starts again. Unless it is the network thread itself, each phone hears of it first, however young its call is: one that is calling gets 500, or 503 without `Retry-After` if it calls 000, one that rings stops, and one in a call gets a `BYE`. Only a phone whose first reply or `ACK` is still on its way in that moment hears nothing. What gets lost of that is repeated for up to a second. If the exchange hangs, there is no time for that, and it goes out once.

**Memory.** Everything takes its share from a fixed budget before it exists. The engine also measures what it really uses. Above 300 MB nobody begins a message any more, and a caller who would have left one hears what they hear without voicemail. A message that somebody is leaving is kept. Above 380 MB there are no new ordinary calls, and it restarts as soon as no call is up, though not within an hour of the last start. Calls that may be 000 calling back still come in then: those to a number that a call to 000 has shown within the last hour, up to four at once. Above 400 MB these do not come in either. After half an hour of short memory, the ordinary calls that are still up end for it. It never ends an emergency call for that. The container ends at 512 MB.

## The link between engine and server

The engine listens on `/run/engine/engine.sock` and accepts user 10001 only. While one connection lives, a second one is closed at once. The engine speaks first. The server answers with `Hello`. If anything but `Alive` comes before that, or the `Hello` has another version, the engine closes the connection and says why in its log.

**Framing.** Each message is a length of 4 bytes, big endian, and then JSON. `Apply` may have 3 MB, everything else 256 KB. A length of 0 or above the limit closes the connection. Both sides send `Alive` every 2 seconds, and after 5 seconds without anything the other side counts as gone. The server goes on with that while it waits for its database.

**The names in the JSON are those of the Rust types** in `crates/link`, such as `{"Seen":{"store":"Calls","seq":7}}` and `"Alive"`. In messages, a field that is not known is ignored. In a site, it is a mistake.

| From the server | Meaning |
|---|---|
| `Hello` | The version of the messages, the journal that it knows, and the last entry of each store that it has saved |
| `Alive` | |
| `Apply` | A whole site, and what it may remove |
| `Status` | Asks for the status |
| `Seen` | Every entry of a store up to this one is saved |
| `MarkHeard`, `DeleteMessage`, `EraseMessages` | A message was heard or is to go, or everything of an extension is to go. See "Files" |
| `Ticket` | Whoever comes with the key of this hash is this browser, once and within a minute. See "Calls in the browser" |

| From the engine | Meaning |
|---|---|
| `Hello` | The version of the messages, the formats of a site that it reads, the site that it uses, the one that it has set aside, its journal, and with `uses_lines` whether it makes and takes calls on lines |
| `Alive` | |
| `Applied` | The site is in use. `saved` says whether it is on the disk as well. If it is not, the engine goes on trying, and `saved` in each `Status` says whether it is there now |
| `Rejected` | The site broke a rule, with up to 100 of the rows that did. The one before stays in use |
| `Status` | Each phone that is signed in, with its address, since when, whether its way to us is encrypted, what model it says it is, and whether it still replies when it is asked. Legs, memory in KB, the time that processors have worked since the start in milliseconds, how each line is, what a call to 000 would find from each office, minutes to the outside, who was dropped, and at most 32 warnings of up to 200 characters each. `takes_apps` says whether this engine lets apps connect. An engine that says nothing about it takes none. **Planned:** an engine that says yes. `takes_messages` says whether it can take messages now. It cannot if its folder for them cannot be used. Nothing about it means that nobody knows |
| `Done` | A request was carried out, such as a change of a message, or why not |
| `Ring`, `RingOver` | An extension with sleeping phones rings, and how that ended |
| `Journal` | Something that happened, for the record |

There is no order to dial, to run something or to read a file.

**The server does not trust the engine,** which reads what strangers send. Before it uses a message, it cuts what is too long: lists to the numbers in "Limits", texts to 200 characters without anything that begins a new line or turns the direction of the text, and entries of the journal to 2,000 bytes.

**A desk phone that signs in from two places.** A phone keeps one `Call-ID` for its sign-ins until it starts again. Once it has come back twice within a day to an address that it had left, with the `Call-ID` that it had there, and with another one in between at the other address, two phones have one password. `Status` then names the other address as well, until a day has passed without that, the phone was removed or has a new password, or the engine starts again. The same `Call-ID` counts as another phone if its number (`CSeq`) does not go up. A call from an address where it has not signed in counts like a sign-in with another `Call-ID`. The page then names the phone, its extension and both addresses, with phones between the same two addresses in one line, and says: "A password in two phones lets only one of them ring at a time. If both are yours, add a desk phone for one of them, and enter the new username and password in it. This notice then goes away after a day. If you do not know the other phone, somebody else can make and take calls with your extension. Add a desk phone to it, enter the new username and password in your phone, and then remove the one with the username that is named here." One `Status` names a second place for at most 20 phones, because with one for each phone it would be too long for a message. If there are more, each pair of addresses has one phone in it before one has a second. If 20 phones are named, the page says "at least 20", because there can be more.

### The site

The server always sends everything the engine has to know at once: offices, extensions with their phones, lines, outside numbers and where calls to them go, the routes for emergency calls, and what may be called how much. [`crates/link/testdata/site.json`](../crates/link/testdata/site.json) is a small one with every field.

**Both sides run the same check,** `link::check`: the server before it saves a change, and the engine before it uses one. It looks at the site alone and never at the table of prefixes, or two releases could disagree about the same site. There is one exception, the list of time zones, which is a part of each program. An engine that is older than its server can refuse a zone that has only just been added.

| Part | Rule |
|---|---|
| The site | A known format and time zone. At most 10 offices, 500 extensions with 1,000 devices together, 20 trunks with a route for emergency calls each, 500 outside numbers, 50 groups, 50 schedules, and 10 addresses of pages |
| Office | At least one. The area code 02, 03, 07 or 08. At most 50 networks of its phones, and those of two offices do not overlap |
| Extension | Its own ID and its own number. At most 10 devices, and one of them a browser. It rings for 5 to 120 seconds. If it shows a number of its own, that is one of the site which can be shown. On a trunk that always shows its main number, it can only be that one |
| Device | Its own ID. An app has its own connection key, and nothing else has one or can be woken. A browser has no digest, and every other device has one. Only a desk phone can name its office, and that one exists |
| Trunk | Its own ID, and an office that exists. A port of ours from 5062 to 5081 that no other trunk has. A host name or an IPv4 address, and a port that is not 0. 1 to 50 networks of the provider, each `/8` or smaller. 1 to 100 calls at once, and at least one minute a day. A main number that can be shown and is one of its own |
| Outside number | There once, with a trunk that exists |
| Where a call goes | An extension, a group, the messages of an extension that takes them, a sentence, a number outside that rings for 5 to 120 seconds, or one of two others by the hours of a schedule. All of it exists. At most 5 steps, also through the `then` of extensions, groups and numbers outside, and never back to where it was |
| Group | Its own ID. A number, if it has one, that no extension and no other group has. 1 to 32 members, each of them an extension and there once. It rings for 5 to 120 seconds |
| Schedule | Its own ID, and a known time zone. At most 21 openings in a week, and 50 special days with 3 openings each. An opening begins before it ends, so one past midnight is two |
| Emergency route | A trunk that exists and has no other route, and an extension that exists for calls back |
| What may be called | Each kind of number, each country and each address of a page is there once. A site with a trunk has limits for the minutes of a day |

A number that can be shown is not a 13, 1300, 1800 or 190 number, because those only take calls. The order of the trunks is the order in which they are tried.

**A site that breaks a rule is refused whole.** Three things also need a flag from the server, because they are usually an accident: a site without phones that replaces one with phones, a site from another database, and a site that takes the last route for 000 away from any office. An office that never had a route is accepted, and the pages warn about it. The server sets the third flag only after somebody has taken the last route of an office away and has said that this is meant, and only until the engine has the first site without it. It keeps that in the database, so it holds over a new start of either program, and after the engine has gone back to an older site. A site that has lost a route in any other way is refused, and the engine keeps its own.

**Lines are only for an engine that uses them.** `uses_lines` in `Hello` is about the program, and stays the same as long as it runs. It says yes only if it can call on every line that `check` accepts, with and without a sign-in, by address and by name. How each line is comes in `Status`. An engine from before that says no, and one that says nothing about it uses none. As long as the engine says no, the site that the server sends has no line, no outside number, no route for 000 and no limits for minutes, and no extension shows a number. If the engine had such a route before, for example because an older release has come back, the server says with its flag that this is meant. It leaves lines out, and says so, only once it has read the `Hello` of this connection, and never while it does not know yet what the engine says. What an administrator has entered stays in the database, is checked with every change, and goes to the engine once one says yes.

**The password of a line** always stands in the site as one of two things: `This`, with the password, or `Kept`, which is the one that the engine has. If neither is there, nobody can read the site, so a mistake never looks like `Kept`.

**A password that the server cannot open,** for example because its key is lost, goes to the engine as `Kept`, and no other one does. So a stolen phone can be removed on that day too.

- The engine puts in the password from the site that it uses, and from nowhere else, if the ID of the line, its `server` and the sign-in name are the same. So no password goes to somebody else. It does so before it checks the site, uses it or writes it to its disk, where the password stands as it is.
- Without a match the engine takes the site all the same, because without it there may be no phones and no way to 000. Only that line has no password then. It makes no ordinary calls and is still tried for 000, and it never counts as a line without a sign-in. `lacks_password` in the status names it.
- As long as the engine has not read its disk after a start, it refuses a site with `Kept`, or it would forget a password that it has, and the server sends it again. If the disk cannot be read at all, the engine takes the site.
- Before the server sends a site with `Kept`, it notes that in the database. Once it can open every password again, it makes one new revision, so that the engine gets them.
- The engine never tells anybody a password, also not in the reason for a refusal.

**One bad row must not block everything else,** such as removing a stolen phone. So the server leaves out the rows that `check` names, and those that an older engine refuses, and warns about them on the pages. `then of extension <id>` and `then of group <id>` are rows of their own. Without one of these, only the `then` is gone, and the phones stay. Where the server has left the `then` out by itself, an extension that takes messages then leads to those. Where an engine has refused it, the call ends there, because the step to the messages has the same name and the engine would refuse it again. `messages of extension <id>` says that callers leave no message there, because the messages would be one step too many, and nothing else is missing. If a `then` leads in a circle, `check` names that `then` and no number that leads to it. Whoever has added or changed something that was left out gets `applied: false`. That goes for the extension, the group or the hours that the request names. A change to a line or to a number gets `applied: true` when the site is in use, also when a row that it names was left out: the warning names that row. A change that makes a way one step longer is in use and gets `applied: true`, also when the messages of the last extension on that way are left out from then on: the warning names that extension. **An office is never left out,** because it decides which address emergency services see. If one in the database is broken, the engine gets no changes and goes on with its last site, and the pages name the office. No page can break one: it takes a hand in the database, or a newer release with a stricter rule, and `check-database` finds it before the update.

**A number outside in a `then`** that is one of the site or that the site does not allow is not a mistake of the site. The page warns of it, and the engine decides at the call. Otherwise a country that somebody closes in a hurry could make the site one that nobody accepts.

**Versions.** An update of the engine waits for calls, so a new server with an older engine is normal. The engine says which formats it reads, and the server writes the newest of them that it knows. Both know the present format and the one before. A rule of `check` that gets looser is a new format as well, or an older engine would refuse what its server accepts. Until the first release, the format is 1 and can still change. The engine keeps its sites in a folder for each format, and leaves folders of other formats alone. If there is no `emergency.json` of its own format, it takes the one of the format before, so that phones can call 000 before the server has sent its site. What it does with a whole one is decided when there is a second format.

**A site that was set aside.** The engine, the server and the pages do this. If the engine has failed with a site, it goes on with the one before, or with what is left for 000. If there is neither, it runs without a site, and no phone can sign in. If it has a file of the site that it has set aside, it tries that one after 10 minutes, and after that once an hour. Otherwise that takes a change or "Try again". `revision` in its `Hello` and its `Status` is always the site that is really in use, and 0 while there is none, or only `emergency.json`, or a site that has lost its apps and browsers. `set_aside` is the revision that it has failed with. It stays until that site or one that came after it has run for a minute, also when the engine or the server starts again. Another release of the engine may name none, see "What the engine keeps on its disk".

- The server never sends that revision again by itself, or it would end the calls that work now. The next change has a new revision and is sent as always. "Try again" on the page makes one without a change. A new revision is always higher than both numbers in `Hello`, also after a restore.
- While the site before it is in use, calls work as that site says. `devices.json` says which desk phones count, so one that was removed since then stays out, and so does an old password. Apps and browsers cannot sign in until the server has sent a site. See "which phones of a kept site count".
- While only `emergency.json` is in use, the desk phones in `devices.json` can sign in and call each other and 000, and nobody else outside. Without that file no phone can sign in. Then the engine tries the sites that it has kept again: after 10 minutes, after that once an hour, and only while no leg is up. Each time it tries the newest, and if it fails with that, the one before at once. So each of them gets the mark that is described below, also one that has run before. Like every older site from the disk, it counts only in part, so `Hello` says 0 also when it works. The engine needs no server for that.
- The status, the pages and a mail say that the last change does not work, and since when. `applied` is false. A 0 can be `emergency.json` alone, what is left of an older site, or no site at all, and the server cannot tell which. So the pages, the `reason` in the status and the mail say what is true for all of them: phones may not work, and nobody can make or take calls in the app or in a browser. They do not promise that the engine tries again by itself either, because it does so only if it has kept a site.
- An engine whose disk takes nothing cannot write down which site it has failed with. It comes back with an older one and names none. The first time the server sends the site again at once, because somebody may only have restarted the engine. If the engine had not even answered, the second time as well, because the connection may have ended for another reason. The next time in a row it waits 10 minutes, and after that an hour each time. Pages, status and the mail say that the engine keeps going back to an older configuration. A change by a person is sent at once, and so is "Try again". A site that was in use for an hour starts from the beginning, and an engine without any site gets one at once, because it has no calls that could end.

### The journal

The engine writes down each call, each use of a line, each attempt to reach emergency services, each change of a trunk and each limit that was reached. There are three stores, `Calls`, `Emergency` and `Lines`, with 10,000 entries and a counter each. If one is full, its oldest entries go and are counted. So a flood of calls pushes out neither an emergency attempt nor what costs money.

Each call has one name, its `record`: 32 random hex digits that are the same in every store, in the history, in events and in `X-Rusterisk-Call`. Each use of a line has a name as well, because one call can use two at once.

| Entry | Says |
|---|---|
| `Started` | The first one in `Calls` and in `Lines` after each start. What has no end by now was cut off, and nobody guesses when |
| `Began`, `Rings`, `Answered`, `Ended` | One call. A caller who has not signed in is `Stranger` in `Began`, and so is a phone that was removed a moment before. **Planned:** over TLS it is `StrangerOverTls` with the name that was given, as in `Emergency`. That is no call of the phone of that name, so a search for the calls of a phone leaves it out. `Rings` comes each time that phones here are called, and names the extensions that they belong to. Whether one of them does ring is not said. `Answered` comes again for whoever has the call after a transfer, and says who has left it |
| `MessageLeft` | Somebody has left a message for this extension: the call, the ID of the message and its seconds. It is written when the message is on the disk, so it can come after the `Ended` of its call |
| `Joined` | Whoever has transferred had two calls. They are one now, and this is its name |
| `LineBegan`, `LineEnded` | One use of a line, also in a call to 000: the number outside, ours, whether it is one to emergency services, whose minutes they are by the ID of the extension, the seconds from the answer on, whether any sound came from outside, the number in the provider's reply if it refused, and the address where the line wanted its sound if that is not in its `networks` |
| `Emergency` | A call to 000, with the office where the phone was, if it is known. `address` is from where it came. `encrypted` says whether over TLS, and today it is always false. An older entry does not have it, and came without TLS. **Planned:** if it is true, the front has said the address, which then chooses no office and is another place than the same address without TLS. `by` is `Stranger` for somebody on a local network who has not signed in. **Planned:** over TLS it is `StrangerOverTls` with the name of a desk phone that was given. Nobody has proved that name, so the call never counts for that phone, and whoever shows it says "gave the name of", never "called". Once for each line when it is tried, and again when it answers. Once if there was no line to try. Whoever calls again and again has no entry for each call, see "The record": `more` is how many calls before it have no entry, and `more_tried` how many of those had reached a line. `more_connected` is how many calls were answered whose entry about that was left out, and such a call can have an entry for its line all the same. `waited` is how many seconds after the attempt the entry was written |
| `Trunk`, `LimitReached`, `Spent`, `RanAlone` | A line has changed, a limit was reached, 80, 100 or 120 percent of some minutes are used up, the server was away. `LimitReached` is in `Calls`, because no line was used, and the others are in `Lines` |

The server saves an entry and its number in one database transaction and then confirms it with `Seen`. An entry that it cannot read, for example from a newer engine, is kept as it is and confirmed, so that it cannot block the others. Of one that it can read, it saves what it has understood and not the bytes that came. So a field that only a newer engine knows is lost without a word, and whoever adds one updates the server first. Of one that is longer than 2,000 bytes, only the beginning is kept. If the engine has lost its disk, its journal has a new ID, and the server starts counting again. It keeps what it has seen for each ID, because an engine that cannot write to its disk takes an ID for that run only.

**Sending and keeping.** An entry is sent at once, and goes to the engine's disk at the same time. So a full or slow disk keeps nothing from the server. Up to 100 of each store can be on their way before the server confirms them, and those in `Emergency` go first. What is confirmed is deleted, except calls to 000 from the last 24 hours. No number is used twice, because the engine reserves them on its disk before it gives them. At each start it begins above everything that it had reserved. So there can be gaps, and nobody waits for a number that is missing.

**A new ID.** An entry belongs to one ID for ever, and the numbers go on from one ID to the next. If the disk does not let the engine reserve more numbers, the next entries get a new ID, because after a crash the old one could give them again. The server hears of it once it has everything that belongs to the old one: the engine closes the connection, and its next `Hello` says the new ID.

**A server that has seen more** than the engine has made. A number from the server is compared with the last one that was sent in this run, and before anything is sent with the end of what was reserved before the start. A number counts as sent before its first byte is on its way, so no server can be too quick. A `Seen` above that is ignored, with a warning. If `Hello` is above it, there are two cases:

- The ID was read from the disk at this start. Then the disk is an old copy, and the same numbers mean something else to the server. So everything since this start gets a new ID, once in a run. Entries from before it are not sent again and not deleted.
- The ID is of this run. Then the server is wrong. Nothing of the journal is sent on this connection, the status warns, and `Apply` and everything else go on.

**What can still be lost:**

- The oldest entries of a store that is full. The status says how many.
- If an old copy of the disk starts several times without the server, nobody notices that it is one. The server never gets a number twice, but it can take entries from those starts for some that it has.
- If the disk does not answer at a start, or the engine reads nothing because it has failed while it was reading, the journal of that run is only in memory. The status says so for the whole run.
- If `journal-id` is damaged, or a file of a store cannot be read, what is in the files is not sent. The same is true for entries from before an old copy of the disk. They stay on the disk until there are 10,000 newer ones, and the status warns about them for the whole run and for a day after the next start.
- If a later start can read such a file again, its entries count as sent. Those in `Calls` and `Lines` go at once, and those in `Emergency` after a day. That warning is the time to look at them.
- If the engine is stopped while the disk is full, what waits in memory for room is gone, unless the server has it. The log says how many entries of each store that are. After a kill or a power cut, nobody says so. If something goes on filling the disk, it takes the reserve as well, and then this is also true for `Emergency`.
- If the disk of the engine is gone, so is everything that the server did not have yet, calls to 000 too.

### What the engine keeps on its disk

| In `/var/lib/engine` | For |
|---|---|
| `lock`, `starts.json` | Only one engine can use the volume. How often it failed within a minute, on which start of the machine and with which release, when it has failed in the last 24 hours, the last site that the server has sent, the one that it is about to use, the one that it has set aside, and when what it left out goes |
| `sites/<format>/current.json`, `previous.json` | The site in use and the one before, with checksums. Written under a new name, saved and renamed. A site becomes `previous.json` only after it has run for a minute, and one that was set aside never does. One that differs only in `away` takes the place of the current one and leaves the one before where it is |
| `devices.json` | The desk phones of the newest site, each with its digest, its extension and its office, and the SHA-256 of the file with that site. Also its database and its revision, only for people who read it. Written before the site, and before any part of the engine uses it |
| `sites/<format>/emergency.json` | A small site with only what 000 needs: offices, lines, their main numbers, which lead to the extension for calls back, and no phones. Written when a site that has a line has run for a minute, or at once if there is none yet |
| `*.aside.json` | What the engine has failed with. A day after it is of no more use, it goes, because it holds digests of phones that may have been removed. A new start does not make it stay any longer |
| `reserve` | 8 MB that are there only to be given up |
| `registrations.json` | Where the desk phones are, and for how many seconds that is still good. Not until when, because the clock can be wrong after a power cut. Written every 5 seconds if a phone has come, gone or moved, and at once with a new site. With each place is the SHA-256 of the digest that the phone has signed in with, and only a place that fits the site in use counts. A place can be good for up to an hour, so a start takes off the time that the engine was gone. It also has the home of each desk phone: the address where it signed in first, whether that was over TLS (`encrypted`, today always false), and for how long the phone has not signed in from there while the engine ran. A file without homes makes them from the places in it. **Planned:** if nobody can know how long that was, a place counts for 5 minutes at most |
| `journal/`, `emergency/`, `lines/` | The three stores `Calls`, `Emergency` and `Lines`, in files of up to 1,000 entries. Each line begins with its checksum, so a fault costs one entry and not the others |
| `journal-id` | The ID of the journal, or several if the server does not have everything of the first yet. Up to which numbers may have been given, and up to which the server has them |
| `minutes.json` | How many minutes to the outside were used up in the last 24 hours, for each of the limits, and for how many seconds they still count. Written once a minute if there are new ones, and when the engine ends. So if it fails, or after a power cut, at most the last minute of each call is missing. They count again after every start, also if the engine leaves out everything else, or if there is another site or another database |

**After a power cut** the engine reads the current site, or else the one before. If there is none, it starts without phones and says so. The last good site never runs out. The engine needs no server, no DNS and no right clock to start.

**Which phones of a kept site count.** A phone that was removed must not come back with an older file. So every whole site from the disk goes through one function before it is used, `Site::without_removed_phones` in `crates/link`: the current one, the one before, one that was set aside, and one that a slow disk gave too late.

| `devices.json` | What counts |
|---|---|
| Has the SHA-256 of this very site, and `starts.json` names it as the last one that the server has sent, as after every ordinary start | Everything |
| Anything else | The desk phones that are in both with the same digest. No app and no browser |
| Is missing or cannot be read | No phone at all, also no desk phone. The log and the status say so |

- **Only the SHA-256 decides.** Revisions are never compared, because after a restore of the database the older of two sites can have the higher one, or both the same. So it does not matter which of the two files is newer. `starts.json` has the SHA-256 of the last site that the server has sent, and is written right after the list. The site before the current one, and one that was set aside or gets another try, are never used whole.
- **While nobody can sign in,** because this list is missing or cannot be read or for another reason, see "When nobody can sign in", the status says so and what it means: nobody should count on a phone for a call to 000. This ends with the next site from the server. Until then at most those on a local network may call 000, and none outside the office.
- **Only a site from the server writes the list,** never one from the disk or from a file. What is left of a site has revision 0, and nothing with that makes a list. The list is written first and then the site. `saved` in `Applied` and `Status` is true only when both are there and `starts.json` names the site as the last one, so that the next start takes all of it. If the list cannot be written, the site is used all the same, and the page says that the removal of a phone, an app or a browser is not safe yet: it could come back after a power cut.
- **A desk phone that belongs to somebody else by now** goes to its new extension. Until the server has sent its site, all phones of that one can call colleagues and emergency services, and nobody else outside. For this, its limit is 0 minutes a day.
- **A desk phone is in the office that the list says,** if the site has that office. Otherwise it names none, because the one in the older site would be wrong.
- **A site that was cut is not that revision any more.** `Hello` and `Status` say 0 until the server has sent its site, or it would send nothing and the apps would stay out. What was cut is never written to the disk. However long the engine runs with it, that says nothing about the whole site: it does not count as a good one, no `emergency.json` is made of it, and what was left out stays where it is.
- **If somebody else has a number by now** that an extension of the older site has, whoever has a phone keeps it. The other one gets a free number until the server has sent its site, and the status names the numbers.
- **The list refuses fields that it does not know,** on purpose. So whoever adds one later has to know: after going back to an older engine, no phone counts until the server has sent its site.

This accepts two cases. If the disk took nothing of a new site, neither the list nor the note in `starts.json`, or if somebody puts a whole old volume back, what that site had removed works until the server has sent it again. If the disk took the note and not the list, that is so for desk phones, but not for apps and browsers. In both, `saved` was never true. The same holds for a moment whenever the engine has no time to take a change: the site before it stays in use, the page says that the change is not applied, and the server sends it again after 30 seconds at the latest. It is different if the engine itself ends with a change: then the server waits longer, or does not send that one again by itself, see "A site that was set aside".

**If the engine fails while it begins to use a new site,** that one is set aside at once, if it is not saved yet and there is another one to begin with. For this, the engine writes down which one it is about to use, unless that site has already run for a minute and the engine has not failed with it since. Without this mark the next start would not find that site, and would blame the good one that it finds instead. The mark goes a moment after the site is saved, or when it has run for a minute. If the disk does not take the mark, the site is used without one, or a full disk could hold up the removal of a stolen phone.

In two cases the failure counts like any other, so the site is set aside only after the fourth in a row. Nobody can know whether the site was the reason, or whether somebody has killed the engine in that moment.

- **The site is saved, and only the mark is still there.** The next start uses it, if it could write down the count. Without a count the site would be tried for ever, so it is set aside at once if there is another one to begin with, also if that is only `emergency.json`. If there is none, the engine begins with it each time: a failing disk is a likelier reason than the site, and without it no phone would work.
- **There is no other site that can be read, not even `emergency.json`.** Then there are no calls that could end. The engine names no site, and the server sends it again at once.

**If saved data makes the engine fail at every start,** it leaves out more each time: after three starts within a minute the registrations, then the current site, then the one before, and then the list of phones. So it tries `emergency.json` first with the phones of `devices.json` and then without any. Only a fault, a hang or a kill counts. A stop on request does not, from the signal on, and neither does a setting, a port or an address that does not fit, or a machine that has started again. Phones on local networks may then still call 000. With `emergency.json` alone no phone from another network can, not even over an encrypted connection, because nobody knows whose it is, and an open way to 000 for the whole internet would be worse. What it left out is kept, and the status says what happened. See "a site that was set aside" above.

- If the list was put aside, no phone counts for `emergency.json`. When a whole site gets another try, the list that was put aside still says which phones count, until there is a new one.
- If it fails with `emergency.json` alone as well, it runs without any site for a minute and tries that one again. If it fails again, the next try comes with those of the whole sites.
- If it is still reading when it fails for the fourth time in a row, or later, nobody knows with which file. So it reads none, and then tries them one after the other as if they had been left out. If only the older site works then, the engine puts the newer one aside. The server does not hear of that, and sends it again like a new one.
- With another release, the last failure does not count, and what was set aside gets another try. If the disk does not take a note of that, this waits for the first start with a disk that does, or every start would begin anew. A release is a version and a program: the engine takes the SHA-256 of its own program when it starts, so two programs with the same version are two releases. If it cannot read its program, only the version counts. No phone hears that sum, because it says which repairs are missing. The new release may have repaired the fault, or the old one may never have had it. Once what is left of that site has run for a minute, `Hello` does not name it any more, and the server sends all of it. With the release that has failed with it, that does not happen, because the fault can be in the part that is missing. If there is no file of it, because the engine had failed before it was saved, `Hello` does not name it any more, and the server sends it again.
- With `RUSTERISK_SITE_FILE`, nothing of this is counted until the server has sent a site. So it does not belong on a machine with a server: if the engine fails with the site of the server, no start would ever name it.
- The status says how often the engine has ended in the last 24 hours without being asked to, however long it had run. A site that it fails with only after an hour is never set aside, so somebody has to see that.

**A kept site that breaks a rule** is used all the same, and the status says which rule. The engine has written it itself, and a release with stricter rules must not leave an office without phones. Only a site that comes from the server is refused.

**If the disk is full,** the engine gives up its `reserve` and tries once more, and the status says so at once. It looks once a minute whether there is room again, and then makes the file again. Until then, what is left is for sites, the notes about starts, and the entries of `Emergency`. Those of `Calls` and `Lines` wait in memory, or a few busy days could use it up.

**If the disk does not answer,** nobody waits for it for long. The ports are open before that, so whoever calls meanwhile waits in them. Until it begins, the engine keeps only calls and their `CANCEL`, at most 100 calls and 8 of one address, and as many `CANCEL`s, and answers nobody. Phones say everything else again. A start waits 10 seconds for the disk in all, begins without a site and says so, and hears all the same when it is asked to stop. The site that comes from the disk later is used only if the server has not brought one by then. Where the phones were counts as soon as there is a site, for each phone that still has the same password. Until the engine knows what is on the disk, and while it reads nothing from it, it refuses a site without phones, unless the server says that it may be one of another database. A server that has lost its data would otherwise take the phones away.

**If the disk can only be read,** the engine works, but its starts cannot be counted. Then each of them begins with the same site.

## Types

| Value | Rule |
|---|---|
| Extension ID | 32 random hex digits. The name of an extension in the site, the journal and the folder of its messages. Never given again, also not after a restore, so a new person gets nothing of whoever had the number before |
| Extension number | 2 to 6 digits, and the first is not 0. A new one is not an emergency number and not six digits that start with 13, because those belong to businesses in Australia |
| Display name | 1 to 40 characters: letters of any script, digits, space, `.`, `'`, `-`. No space at either end, and at most 79 bytes. Accents typed separately are joined to their letter, and a curly apostrophe becomes a plain one |
| Device name | 1 to 64 characters on one line. Shown to the admin, never sent to the engine |
| Device ID, which is also its username | `d` and 16 random hex digits. Never derived from the extension, and never used again |
| SIP password | 32 random characters, shown once. Only `md5(id:rusterisk:password)` is stored, because SIP needs it. It is a secret as well |
| Connection key of an app | 256 bits, stored hashed. The app shows it when it connects. Always replaced together with the password |
| Number that someone dials | See below |
| Number of the public network | `+` and 8 to 15 digits. See below |
| Country | Two capital letters, such as `NZ` |
| Address of a page that can call | `https://` and a name, with a port if it is not 443. Nothing after it |
| Call ID | A random UUID, version 4, in lower case. Never in a log. One call to one extension, to wake its phones |
| Name of a call, name of a use of a line | 32 random hex digits. In the journal, the history and events |
| Voicemail message | 32 random hex digits. Also the name of its files |
| Mail address | One address in plain ASCII, at most 254 characters, without a name |
| Link key | 256 bits, works for 7 days, stored hashed. In a mail, to play one message or to confirm the address |
| Pairing code | 128 bits or more, single use, expires after 10 minutes or with the session that made it, stored hashed |
| Ticket of a browser | 256 bits, single use, expires after a minute, stored hashed and in memory only |
| Secret of a connection | `rsk_` and 256 bits, shown once, stored hashed |
| Device token | 256 bits, shown once, stored hashed |
| Account name | 1 to 32 characters: lower-case letters `a` to `z`, digits, `.`, `-`, `_` |
| Password | 12 to 128 characters of any kind, not one of the 3,000 most common ones, and not the account name. Stored with Argon2id |
| Setup code | 128 bits or more, single use, stored hashed. The first one is in `/data/setup-code` (mode 0600) and does not expire. Later ones expire after 24 hours |
| Recovery code | 80 bits or more, single use, stored hashed |
| Session | 256 bits in a cookie, stored hashed |

**A number that someone dials** is the user part of a `sip:` or `tel:` address. Percent signs are decoded, everything from the first `;` on is dropped, and so are spaces and `-.()`. What is left has 1 to 32 characters: digits, `*`, `#`, and a `+` only in front. So `000;phone-context=+61` is 000.

**A number of the public network** has one form in the site, the journal, the history and the API: `+61733334444`. It gets that form before a line is chosen, or the next line could reach somebody else.

| Written as | Dialled by our phones | Sent by a line |
|---|---|---|
| `+61733334444`, `+61 (0)7 3333 4444` | Yes. The 0 after `+61` goes | The same |
| `0733334444`, `0011` and a country, 13, 1300 and 1800 numbers | Yes | Yes |
| 8 digits that do not begin with 0 or 1 | With the area code of the caller's office | With that of the line's office |
| `61733334444` | No number | Yes |
| `733334444`, 9 digits without the 0 | No number | Yes. A few small countries have numbers that look the same without their `+`, and those are taken for ours |
| `447911123456`, 10 to 15 digits that begin with 2 to 9 and not with 61, or 11 with a 1 | No number | Yes, of another country |
| Anything else | An extension, a feature code, 000, or no number | Stays the text that came |

**What such a number costs** is decided by the longest prefix that fits in the table in [`crates/types/src/numbering.rs`](../crates/types/src/numbering.rs), when somebody calls. It is a landline, a mobile, a shared (13 and 1300) or a free (1800) number in Australia, a number in another country, or closed. `+1` goes by area code. What is not in the table is closed: satellites, numbers of no country, ranges that cost extra, and countries that nobody has looked up yet. The first table has Australia, New Zealand, the United States and Canada.

Secrets never print. In a log they are `(hidden)`.

## API

JSON over HTTP. Errors are `{"error": {"code": "...", "message": "..."}}`. Admin routes need a signed-in account, see "Signing in". Until the first account exists, they accept `Authorization: Bearer <admin token>` instead. That token is created on first start in `/data/admin-token` (mode 0600), and stops working for good when the first account is made. From then on it gets `401` with the code `admin_token_ended`.

A route must state who may call it. A route without a rule is refused. A number that names a line, a group, an office, hours or a connection in an address is written as the server writes it, with digits only and no zero in front. Anything else is `404 not_found`.

**Sometimes the pages and the API are shut:** while an update of the server is being tried, see "Installation, updates and backups", and while the data waits for a person, see "After a restore". Then everything but `GET /healthz` and the server's own `GET /calls` answers `503` with `Retry-After: 60` and the code `update_on_trial` or `data_waits`. While an update is being tried, `message` says since when. While somebody on the machine has to do something, it says whom to ask, and the log says what. Whoever opens a page gets the same words as plain text, after those about emergency calls. `421` for another name comes first, so a stranger learns nothing about an update from that.

| Route | Who | Result |
|---|---|---|
| `GET /healthz` | anyone | `200 {"status":"ok"}`, even when the engine is down. With `trial` in the place of `ok` once an update has been tried for 15 minutes, and with `waits` while the data waits for a person, so that a check from outside can go by it. The health check of the container is content with all three |
| `GET /calls` | the server's own command | What `rusterisk-server calls` asks for, see "Commands of the server". It answers at once. For everybody else there is no such route: `404` |
| `GET /api/v1/status` | admin | `{"engine":"connected" or "unreachable","engine_trouble":{"kind","reason"},"pending_changes":bool,"pending":{"since","reason","state":"not_applied" or "not_saved"},"push":{"apns","fcm"},"mail","voicemail":{"state","bytes","limit"},"disk":{"free_percent"},"ignored_settings":[names],"engine_status":{"version","takes_apps":bool,"legs","emergency_legs","phones","memory_kb","processor_ms","warnings":[text],"dropped":[{"address","times"}]},"emergency":[{"office","name","state","ready"}],"set_aside":{"since","in_use":"previous" or "emergency_only","again_at"},"older_copy":{"since"},"removed_phones":[{"username","extension"}],"second_places":[{"username","extension","address","also_at"}],"journal","problems":[{"row","rule"}]}`. `engine_status` and `emergency` are null while nobody knows. `takes_apps` says whether this engine lets apps connect. `legs` counts the legs of ordinary calls, and `emergency_legs` those of calls to emergency services. A leg is in only one of the two, so the office is quiet only when both are 0. `phones` is how many phones are signed in. `processor_ms` is how long processors have worked for the engine since it started. `office` is its ID, and `name` is null if the engine has an office that the database does not. The `state` of an office is `line_answers`, `other_office`, `no_line_answers` or `no_route`. `ready` is true if nothing is missing on the line that a call to emergency services from there takes first, see "A line that somebody has tried". `set_aside` is null when all is well, see "a site that was set aside". `again_at` is when the server sends that site again, and null when the engine has set it aside itself. `older_copy` is null for whoever can read this, except in the moment before the server notices that its data is an older copy and shuts the pages, see "After a restore". `removed_phones` names phones that are signed in although they were removed, because the engine does not have the newest site. It is empty when nothing is pending, and null while nobody knows. `extension` is null when the audit record no longer says whose it was. `second_places` names desk phones that sign in from two places, in the order of the engine and at most 20. `address` is where the phone signed in last, and `also_at` is the other place. It is null while nobody knows. An empty list proves nothing, because an older engine does not count this. A phone that was removed is not in it. `journal` is `ready`, or `failing` when the engine's journal could not be saved. The engine keeps it and sends it again every minute. `problems` names what was left out of the site, and what is broken and cannot be left out. It names an extension by its number, such as `extension 101`, and an office by its name, such as `office Brisbane`. `pending` is null when nothing is waiting. `push` says if mobile phones can be woken: `ready`, `not_configured` or `failing`, and `mail` says the same of mail. The `state` of voicemail is `ready`, `full`, `unreadable` if the server cannot read the folder, or `off` if the engine says that it takes no messages now. `disk` is about the disk with the server's data. `free_percent` is how much of it the server can still use, as `df` counts it, and null if nobody can say. `line_password` names the lines with a password that nobody can read any more, as `[{"id","name"}]`, and is null while nobody knows. `callback_without_phone` names those whose `callback` has no phone, as `[{"id","name","extension"}]`, and is null while nobody knows. `ignored_settings` names settings that are not valid, see "Network and settings". **Planned:** `"certificates":[{"name","ends_at","problem","refused_by_phones":{"word","times","last_at"}}]`, one for each name that has a certificate |
| `POST /api/v1/engine/try-again` | admin | `200 {"applied":bool}`. Gives the engine the site again that it has set aside, with a new revision. In the audit record as `try_site_again` |
| `GET /api/v1/extensions` | admin, or a connection with `people` | `[{"number","name","devices":[{"username","kind":"desk", "mobile" or "browser","name","platform","office","created_at"}],"nearly_full":bool,"seconds","next","shows","minutes_a_day","connection"}]`, with no secrets. A connection with `messages` also gets `new_messages` for each, see "Messages for its people". The connection of another system gets only its own extensions, with `next` only where that is one of its own too and null otherwise, and `connection` is the ID of the one that an extension belongs to, or null, see "Other systems". A desk device has null for `name` and `platform`, and an app has it for `office`, see "Offices". A page in a browser is the last device of its extension and has null for all three, see "Calls in the browser". `nearly_full` is about the mailbox, see "Voicemail". `seconds` and `next` say what happens when nobody answers, see "Groups and `next`". `shows` and `minutes_a_day` are about its calls to the outside, see "Who can call outside" |
| `POST /api/v1/extensions` | admin, confirmed if it lets somebody call outside, or a connection with `people` | Body `{"number","name"}`, `minutes_a_day` if it is to call outside, see "New phones", `office` if its desk phone is to name one, and `"desk_phone":false` for an extension that has no phone at first. `201` with one desk device: `{"number","name","device":{"username","password","realm"},"applied":bool}`, and `device` is null without a desk phone. The connection of another system gets one without a phone and with a number of its range, or `409 not_in_range`. It cannot ask for a desk phone or for minutes: `403 no_right` |
| `DELETE /api/v1/extensions/{number}` | admin | `200 {"applied":bool}`. Removes its devices too. `409 in_use` if a group, a `next`, a number or a line needs it |
| `PATCH /api/v1/extensions/{number}` | admin | Body `{"name"}`. `200 {"applied":bool}` |
| `PUT /api/v1/extensions/{number}/unanswered` | admin | Body `{"seconds","next"}`, both of them. `200 {"applied":bool}` |
| `PUT /api/v1/extensions/{number}/outside` | admin, confirmed | Body `{"shows","minutes_a_day"}`, both of them: see "Who can call outside". `200 {"applied","lines"}` |
| `POST /api/v1/extensions/{number}/devices` | admin, confirmed if it lets somebody call outside | Adds a desk phone, for example to replace a lost password. Body: nothing, or `{"office":id}` for where it stands. `201 {"device":{"username","password","realm"},"applied":bool}` |
| `POST /api/v1/extensions/{number}/pairing` | admin, confirmed if it lets somebody call outside | `201 {"code","expires_at"}` |
| `DELETE /api/v1/extensions/{number}/pairing` | admin | Body `{"code"}`. `204`. The code stops working. `404` when it is not there any more, for example because a phone was faster |
| `POST /api/v1/extensions/{number}/new-person` | admin, confirmed if it lets somebody call outside, or a connection with `people` | Body `{"name"}`. `200 {"applied":bool}`. Gives the number to someone else, see "Voicemail". A connection does that for its own extensions, 20 times in 24 hours, see "Other systems" |
| `GET /api/v1/extensions/{number}/voicemail/messages` | a connection with `people` and `messages` | `{"messages":[message]}`, newest first and all of them in one answer, each as an app gets it: `id`, `left_at`, `seconds` (how long the recording is), `from` with `number` and `name`, `heard`, `delete_on`. For this and the three rows below see "Messages for its people": `404 not_found` for an extension that is not its own, `409 no_browser` for one without a page in a browser, `403 no_right` without `messages` |
| `GET /api/v1/extensions/{number}/voicemail/messages/{id}/audio` | a connection with `people` and `messages` | The recording as `audio/wav`, the whole or one `Range`. `HEAD` is answered too. `404 message_not_found` for a message that is not of this extension, or `503 recording_unavailable` |
| `PUT /api/v1/extensions/{number}/voicemail/messages/{id}/heard` | a connection with `people` and `messages` | `204`. Playing does not mark a message, and nothing marks it as not heard again. `404 message_not_found` |
| `DELETE /api/v1/extensions/{number}/voicemail/messages/{id}` | a connection with `people` and `messages` | `204`, or `404 message_not_found` |
| `PUT /api/v1/extensions/{number}/browser` | admin, confirmed if it lets somebody call outside, or a connection with `people` | Lets this person call with a page in a browser, see "Calls in the browser". `200 {"applied":bool}`. Whoever has such a page keeps it, and nothing changes. `409 too_many_devices` if the extension has ten phones, of which the page is one |
| `DELETE /api/v1/extensions/{number}/browser` | admin, or a connection with `people` | `200 {"applied":bool}`, also if there was none. The engine closes the connection of the page and ends its calls. A `PUT` after it makes a new device with a new `username`, so the two together sign the person out everywhere |
| `POST /api/v1/extensions/{number}/browser/tickets` | a connection with `people` | No body. `200 {"ticket","expires_at","ws_url","device","extension","name"}`: what the page of this person needs to open one connection to the engine, see "Calls in the browser". `device` is the name of the page as a phone, which it says in `From`. The ticket has 43 characters, works once and until `expires_at`, a minute from now. The answer comes only after the engine has taken it. `409 no_browser` if nobody has said that this person calls with a page, `409 no_app_address` without `RUSTERISK_WS_URL`, `503 engine_unreachable` and `503 ticket_refused` with `Retry-After` when the engine is away or does not take it, and `429 too_many_tickets` after 100 in a minute |
| `PUT /api/v1/extensions/{number}/connection` | admin, confirmed if it lets somebody call outside | Body `{"connection"}`: the ID of the connection that the extension belongs to from now on, or null for none. `200 {"applied":bool}`. Handing it to a connection always needs the confirmation, because the other system can let its person call from then on. Taking it back needs none, and the page in a browser of the extension goes with it. `404` for an extension or a connection that is not there |
| `GET /api/v1/extensions/{number}/voicemail` | admin | `{"on":bool,"mail_to":text or null,"mail_confirmed":bool,"mail_recording":bool,"mail_link":bool,"nearly_full":bool,"can_play":bool,"messages":[message]}`. `can_play` says whether administrators may play messages at this site. A message is `{"id","left_at","seconds","from":{"number","name"},"heard":bool,"delete_on"}` |
| `PATCH /api/v1/extensions/{number}/voicemail` | admin | Body: any of `on`, `mail_to`, `mail_recording` and `mail_link`. `200 {"applied":bool}`. With `on`, callers that nobody takes there leave a message, unless its `next` sends them on. Without, such a call ends |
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
| `DELETE /api/v1/devices/{username}` | admin | `200 {"applied":bool}`. Revokes a lost phone, or a page in a browser |
| `GET /api/v1/device/calls/{call_id}` | device | `{"state":"ringing", "answered" or "ended"}`, or 404 `call_not_found`. See "Waking a mobile phone" |
| `GET /api/v1/audit?only=emergencies&before={id}&limit={1 to 100}` | admin | `{"entries":[{"id","at","clock_wrong":bool,"refused","action","who":{"kind","name"},"address","extension","device","account","office","office_id","group","group_id","hours","hours_id","line","line_id","changes":[{"what","from","to"}],"numbers","number","call":{"at","more","more_tried","more_connected"}}],"more":bool}`, in the order in which they came, the last one first, 50 unless `limit` says otherwise. With `only=emergencies` come only the entries about calls to emergency numbers, also those that the server cannot read, and `more` is about those alone. Any other value of `only` is refused like a wrong `limit`, and so is any name but these three. `at` is when the entry was written. `clock_wrong` is worked out when somebody asks. It is true if `at` is later than a minute from now: then the clock was wrong when the entry was written, or it is wrong now. False only says that nothing was noticed, never that the time is right. `extension` to `number` say what it was about: `account` is the account that was changed or tried, and `number` the emergency number that was called. `numbers` are our own in the public network, as one text: five at most, and how many more there were. `call` is null for everything but calls to emergency services, and for one that the server cannot read. In it, `at` is when the call was, or null if what the engine says about that makes no sense, and `more`, `more_tried` and `more_connected` are those of the engine, see "The record". `more_tried` is never larger than `more`. `more_connected` can be, because it is no part of `more`: a call that was answered can have an entry for its line all the same. `address` is null for what did not come over the network. `kind` is `account`, `admin-token`, `device`, `pairing-code`, `mail-link`, `connection`, `command`, `system` or `unknown`, so that no account name can be mistaken for something else. `office`, `group`, `hours` and `line` are names as they were then. `changes` is null for all but confirmed changes to offices, lines, numbers and limits |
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
| `GET /api/v1/groups` | admin | `[{"id","name","number","members":[numbers of extensions],"seconds","next"}]`. `number` is null if nobody can dial it. See "Groups and `next`" |
| `POST /api/v1/groups` | admin | Body as above without `id`, with every field. `201 {"id","applied":bool}` |
| `PATCH /api/v1/groups/{id}` | admin | Body: any of these fields. What is not there stays as it is. `200 {"applied":bool}` |
| `DELETE /api/v1/groups/{id}` | admin | `200 {"applied":bool}`, or `409 in_use` if a `next` or a number leads to it |
| `GET /api/v1/hours` | admin | `{"zone","items":[{"id","name","zone","week","special","version","is_open":bool}]}`, in the order of their names. See "Hours" below |
| `POST /api/v1/hours` | admin | Body `{"name","zone","week","special"}`, all four. `201 {"id","applied":bool}` |
| `PUT /api/v1/hours/{id}` | admin | Body as above with the `version` that was read: it takes the place of what was there. `200 {"applied":bool,"version"}`, with the version for the next change. `409 changed_elsewhere` if the hours are others by now than those that were read, so that nobody puts back unseen what somebody else has changed, or loses a day that was added meanwhile |
| `DELETE /api/v1/hours/{id}` | admin | `200 {"applied":bool}`, or `409 in_use` if calls to a number go by them |
| `GET /api/v1/offices` | admin | `[{"id","name","area_code","networks","lines":[ids],"desk_phones"}]`. `area_code` is null until somebody has set it, and `desk_phones` is how many name this office. See "Offices" |
| `POST /api/v1/offices` | admin, confirmed | Body `{"name","area_code","networks"}`, all three. `201 {"id","applied","lines"}` |
| `PUT /api/v1/offices/{id}/name` | admin | Body `{"name"}`. `200 {"applied":bool}` |
| `PATCH /api/v1/offices/{id}` | admin, confirmed | Body `{"area_code","networks"}` or one of them. What is not there stays as it is. `area_code` is `"02"`, `"03"`, `"07"`, `"08"` or null. `200 {"applied","lines"}`. `lines` is `used`, `not_used_yet` as long as the engine makes and takes no calls on lines, or null while nobody knows |
| `DELETE /api/v1/offices/{id}` | admin, confirmed | `200 {"applied","lines"}`. `409 in_use` if it has a line or a desk phone names it, and `409 last_office` for the only one |
| `PUT /api/v1/desk-phones/office` | admin, confirmed | Body `{"office":id,"phones":[usernames]}`, 1 to 200 of them: they stand in this office. With null for `office` they name none. `200 {"applied","lines"}` |
| `GET /api/v1/lines` | admin | `{"lines","settings_missing":[names],"most_minutes_a_day","our_address","next_port","minutes_used","items":[line]}`, in the order in which calls to the outside try them. See "Lines" |
| `POST /api/v1/lines` | admin, confirmed | Body: a line, see there. `201 {"id","our_port","applied","lines"}` |
| `PATCH /api/v1/lines/{id}` | admin, confirmed | Body: any field of a line but `name`, `target` and `callback`. What is not there stays as it is. With another `office` also `without_emergency`, see "Calls to emergency services". `200 {"applied","lines"}` |
| `DELETE /api/v1/lines/{id}` | admin, confirmed | Its main number goes too. With other numbers on it `409 in_use`, unless the body has `"with_numbers":true`. If it is the last one with a route in its office `409 last_route`, unless it has `"without_emergency":true`. `200 {"applied","lines"}` |
| `PUT /api/v1/lines/{id}/emergency` | admin, confirmed | Body `{"callback":"101"}`: who is rung when emergency services call back. `200 {"applied","lines"}` |
| `DELETE /api/v1/lines/{id}/emergency` | admin, confirmed | Nobody is chosen for that any more. `409 last_route` as above. `200 {"applied","lines"}` |
| `PUT /api/v1/lines/{id}/proof` | admin, confirmed | Body `{"both_heard":true,"number_shown":true,"address_right":true}`: somebody has tried the line, see "A line that somebody has tried". `400 not_proven` unless all three are true, and `409 no_test_call` if there was no such call. `200 {"applied","lines"}` |
| `DELETE /api/v1/lines/{id}/proof` | admin | It was not right after all. `200 {"applied","lines"}` |
| `PUT /api/v1/lines/order` | admin, confirmed | Body `{"lines":[ids]}`, each line once. `200 {"applied","lines"}` |
| `PUT /api/v1/lines/{id}/name` | admin | Body `{"name"}`. `200 {"applied":bool}` |
| `GET /api/v1/numbers` | admin | `[{"number","name","line","is_main":bool,"target","when_closed","shown_by":[extensions]}]`, in the order of the numbers. See "Numbers" |
| `POST /api/v1/numbers` | admin, confirmed | Body `{"line":id,"numbers":[{"number","name","target","when_closed"}]}`, 1 to 100 of them. `201 {"applied","lines"}` |
| `PATCH /api/v1/numbers` | admin, confirmed | Body `{"numbers":[numbers],"target","when_closed","line"}`. The same for all of them, and what is not there stays as it is. `200 {"applied","lines"}` |
| `DELETE /api/v1/numbers` | admin, confirmed | Body `{"numbers":[numbers]}`. `200 {"applied","lines"}` |
| `PUT /api/v1/numbers/{number}/name` | admin | Body `{"name"}`, or null for none. `200 {"applied":bool}` |
| `GET /api/v1/limits` | admin | `{"minutes_a_day","extension_minutes_a_day","allowed":[kinds]}`, or null until there has been a line |
| `PUT /api/v1/limits` | admin, confirmed | Body as above, with every field. `200 {"applied","lines"}` |
| `GET /api/v1/origins` | admin | `[{"origin","created_at"}]`: where the pages are from that can be phones, in the order in which they were added. See "Calls in the browser" |
| `POST /api/v1/origins` | admin, confirmed | Body `{"origin"}`, as a browser writes it in `Origin`: `https://`, a name in lower case, and a port unless it is 443, such as `https://office.example.com`. `201 {"applied":bool}`. `400 invalid_origin`, `409 origin_exists`, and `409 too_many_origins` when there are ten |
| `DELETE /api/v1/origins` | admin, confirmed | Body `{"origin"}`. `200 {"applied":bool}`. No page from there can open a connection any more, and those that are open stay until they end |
| `GET /api/v1/connections` | admin | `[{"id","name","rights":["people"],"first_number","last_number","networks":[],"has_secret":bool,"extensions","created_at","last_used_at"}]`: the connections of other systems, in the order in which they were added, see "Other systems". `extensions` is how many are its own. `last_used_at` is right to the minute, and null if it was never used. `has_secret` is false after the data was restored from a copy, until somebody makes a new one |
| `POST /api/v1/connections` | admin, confirmed | Body `{"name","rights"}`, `first_number` and `last_number` for the extension numbers that it can give out, and `networks`, five at most, if its requests come from certain ones only. `201 {"id","secret"}`: the secret is in this answer and nowhere else ever again. `400 invalid_rights`, `invalid_range`, `invalid_network`, `too_many_networks` or `messages_need_networks` with `field`, `409 connection_exists` for a name that is taken, and `409 too_many_connections` when there are 20 |
| `POST /api/v1/connections/{id}/secret` | admin, confirmed | Body `{"stolen":bool}`, false if it is not there. `200 {"secret","applied":bool}` with a new secret. The one before works for 24 hours more. With `stolen` it ends at once, and each page in a browser of its extensions becomes another device, so that it has to come again with a new ticket |
| `DELETE /api/v1/connections/{id}` | admin | `200 {"applied":bool}`. Its secret works no more, the pages in browsers of its extensions go, and the extensions stay, with their phones, and belong to nobody |

The GUI is one page that shows what belongs to its address. Anyone may load it, because it holds no data.

| Route | Who | Result |
|---|---|---|
| `GET /` | anyone | The GUI, which shows the extensions |
| `GET /setup` | anyone | The same page, which asks for a setup code |
| `GET /extensions/{number}` | anyone | The same page, for one extension |
| `GET /groups` | anyone | The same page, with the groups |
| `GET /numbers` | anyone | The same page, with our numbers in the public network |
| `GET /hours` | anyone | The same page, with the hours at which somebody is there |
| `GET /offices` | anyone | The same page, with the offices and where the desk phones stand |
| `GET /lines` | anyone | The same page, with the lines |
| `GET /lines/{line}` | anyone | The same page, with one line, or with the form for a new one at `/lines/add` |
| `GET /emergency` | anyone | The same page, with what is missing for calls to emergency services |
| `GET /systems` | anyone | The same page, with the connections of other systems and the addresses of their pages |
| `GET /activity` | anyone | The same page, with the audit record |
| `GET /account` | anyone | The same page, with the accounts |
| `GET /pair` | anyone | The same page. The address in a pairing QR code, for a phone without the app |
| `GET /voicemail` | anyone | The same page. The address in a mail, to play one message or to confirm an address |
| `GET /icon.svg` | anyone | The icon |
| `GET /assets/{file}` | anyone | Scripts and styles. Their names change with their contents, so browsers may keep them |

`applied` is false when the change is saved but the engine does not use it. Mostly it does not have it yet, and the server keeps trying: after half a second, and then after twice as long each time, up to 30 seconds. Every further change is tried at once as well, and puts off none of these tries. Until then a removed phone still works, so whoever removed it must be told. Once it is applied, the phone cannot sign in, and its calls end within 5 seconds, except an emergency call. If `applied` is false and nothing is `pending` in the status, look at `problems`. If it names the extension or the phone, the engine has refused what was new, and `problems` says why. Otherwise the change took longer than the answer waited, and is in use by now.

`expires_at` is UTC, such as `2026-01-31T09:30:00Z`. A value that breaks a rule gets `400`, a number that is taken gets `409`, and a pairing code that is unknown, used or expired, or whose session has ended, gets `403` with the code `invalid_code`. An extension has at most 10 devices, and pairing one more gets `409`.

**Groups and `next`.** A group is up to 32 extensions that ring together. It can have a number of its own, which follows the rules for a new extension and is no extension's. `seconds` is how long the phones ring, 5 to 120. `next` is where a call goes that nobody has taken by then, for example because everybody is busy: `{"kind":"extension","extension":"102"}`, `{"kind":"group","group":7}`, or null, and then the call ends. The engine calls the same thing `then`, see "When nobody takes a call". A new extension rings for 30 seconds, and has null for `next`. The `id` of a group stays the same for as long as it exists, and no other group ever gets it.

- **None of this needs a confirmation,** because it only leads calls from one phone of the site to another.
- **A new person** keeps the place of the extension in its groups, and what happens when nobody answers. Whoever looks after the phones changes that if it is not right any more.
- **What stands beside the code of an error,** where that says more: `field` is the field of the request that is wrong, and `at` which one of the `members`, counted from 0. `in_use` has `used_by`, a list of `{"kind":"extension", "group", "line" or "number","id","name","why":"member", "next", "target", "hours", "callback", "line", "main_number", "shown", "office" or "desk_phone"}` with at most 10 of them, and `more`, how many others there are. `breaks_rule` has `row` and `rule`, in the words of `problems` in the status: a `next` that leads in a circle, or to more than 5 places one after the other, has the row `then of extension 101`.
- **The codes:** `400` with `invalid_members`, `invalid_member`, `invalid_seconds` or `invalid_target`. `409` with `extension_exists` or `number_exists`, whichever has the number, `name_exists`, `site_full`, `in_use` or `breaks_rule`.

**Hours.** They say when somebody is there, so that calls to a number go somewhere else at all other times. Only numbers use them, see `when_closed` there. A site has at most 50, and none of them needs a confirmation.

- `week` is a list of `{"day":"monday","from":"08:30","to":"17:00"}`. Each day can have three openings at most, a day without one is closed, and `to` can be `24:00`. No two of a day overlap. What goes on after midnight is written as two.
- `special` has up to 50 days that differ, such as public holidays: `{"date":"2026-12-25","name":"Christmas Day","open":[]}`. `open` is a list of `{"from","to"}` and counts in place of the week. Empty: closed all day. `name` is null or up to 40 letters. Days that are over stay in there until somebody takes them out.
- `zone` is a time zone such as `Australia/Perth`, or null for the one of the site, which stands beside `items` in the list.
- `is_open` is how the engine sees it at this moment.
- **Hours that the engine would refuse** are left out of the site, and `problems` in the status has the row `hours Office`. Calls then go as if it was open.
- **The `id`** stays the same for as long as they exist, and no others ever get it.
- **The codes,** with `field` and `at` as above: `400` with `invalid_name`, `invalid_zone`, `invalid_opening`, `too_many_openings`, `too_many_days` or `day_twice`. `404 not_found`. `409` with `name_exists`, `site_full`, `in_use` or `changed_elsewhere`.

**Offices.** A new site has one, and can have up to 10. Which office a phone is in decides which lines its calls take, and which address emergency services see. "Offices, lines and numbers" says how the call engine finds out.

- **`networks`** are those of the phones there, up to 50, such as `192.168.7.0/24`. Whoever calls from one of them is in this office. They are the networks inside the office, and never its address on the internet, which is refused with `public_network`: phones from there come over TLS, and for those no address counts. Two offices cannot share a network, not even a part of one. If two sites have the same addresses inside, leave `networks` empty in one of them or in both, and say of each desk phone where it stands.
- **A desk phone can name its office.** Whoever adds one can say so in `office`, without a confirmation for it. To say it later, of one or of many at once, needs a confirmation.
- **A new office needs an area code,** because its phones can call over the lines of the others. While another one has none, the answer is `409 office_without_area_code`, and `office` says which: `{"id","name"}`. An office with a line cannot lose its area code, and as long as there are several, none can.
- **A new office has no line.** Until it has one, emergency services see the number and so the address of another office when somebody calls them from there.
- **`confirm_needed` has `emergency`** if emergency services would see the number of another office than before for some phones: `phones` is `[{"id","name","phones"}]`, the office whose number they see from then on and how many phones that is about. It goes by the addresses of the phones that are signed in at that moment. A phone that is switched off counts by what is saved about it.
- **The `id`** of an office stays the same for as long as it exists, and no other one ever gets it.
- **The codes,** with `field`, and in a list with `at`: `400` with `invalid_name`, `invalid_area_code`, `invalid_network`, `invalid_networks` if there are too many, `public_network`, `invalid_office`, `invalid_phones` if there are none or more than 200, or `invalid_phone` for one that is no desk phone of this site or is there twice. `409` with `name_exists`, `no_area_code`, or `network_taken`, which has the other `office` as well. Without a field: `409` with `offices_full`, `last_office`, `office_without_area_code` or `in_use`.

**Lines.** A line leads to a phone provider. With an engine from before that knew of lines, `lines` is `not_used_yet`, and that engine is told of none of this. Nothing here says that a line works. One that is added is complete:

```
{"name":"Reception","office":1,
 "server":"sip.provider.example","port":null,"networks":["203.0.113.0/24"],"inside":false,
 "domain":null,"from_user":null,"shown_in":"asserted_identity","sends":"national",
 "calls":4,"minutes_a_day":500,"sign_in":null,
 "main_number":"07 5550 1234","target":{"kind":"extension","extension":"101"},"callback":"102",
 "limits":{"minutes_a_day":1000,"extension_minutes_a_day":200,"allowed":["landline","mobile"]}}
```

- **Every field has to be there,** also those that are null, so that nobody forgets one unseen. Only two are left out most of the time: `limits` comes with the first line and with no other, and `area_code` only if the office has none and the main number does not say it.
- `server` is a host name or an IPv4 address, and `port` is null if the name server of the provider says which. `networks` are the addresses from which the provider sends messages and sound, 1 to 50 of them. **Whoever is in there counts as the provider,** so a private network is refused with `private_network` unless `inside` is true. That stands for a box of the provider in the office, which then needs its address in `server`, and has 4 addresses at most.
- `domain` and `from_user` stand around the `@` in our address, for a provider that wants something else there than usual. `shown_in` says where it looks for the number that we show: `nowhere`, `from`, `asserted_identity` or `remote_party_id`. `sends` is how it wants numbers to be written: `national`, `national_without_zero`, `international` or `international_with_plus`.
- `calls` is how many it takes at once, 1 to 100, and `minutes_a_day` how many minutes all calls to the outside on this line can take in 24 hours.
- `sign_in` is null for a provider that knows us by our address. For any other one it is `{"user":"0755501234","password":"…","register":true}`. `register` says whether we tell the provider where we are, which most of them need for calls to us. Without it we only sign our own calls.
- `main_number` is written as people dial it from this office, and comes back as `+61755501234`. People who are called see it, so it cannot begin with 13, 1300, 1800 or 190. `target` is where calls to it go: `{"kind":"extension","extension"}`, `{"kind":"group","group"}`, `{"kind":"messages","extension"}`, `{"kind":"closed"}` or `{"kind":"not_in_use"}`.
- `callback` is who is rung when emergency services call back, or null. It has to be there, so that somebody decides it.
- `limits` are for the site as a whole and for each extension, and `allowed` are the kinds of numbers that can be called: `landline`, `mobile`, `shared` for 13 and 1300, and `free` for 1800. Whatever is not in there is refused. Calls to emergency services have no limit and need no kind.

`GET /api/v1/lines` gives each line with these fields but `limits`, and with `id`, `place`, `our_port`, `state`, `now`, `proof` and `emergency_missing`. `our_port` is the port of this machine for the line. It is chosen once and does not change, because the provider and the firewall go by it. `next_port` is what a new line would get. `our_address` is that of the setting `RUSTERISK_EXTERNAL_ADDRESS`. `state` is `not_used_yet`, `ready`, `sign_in_failed`, `no_reply`, `no_address` if the name of the server leads nowhere, or null while nobody knows. What the engine says of a line counts only once it has the newest change. The `id` of a line is never given to another one.

- **`now`** is what the engine says of the line, and null while nobody knows: `{"since","calls","minutes","seen_at","seen_port","signed_in_elsewhere","held_back","why_failed","unlisted":[addresses],"unknown":[numbers]}`. `since` is when its state became this one, `calls` how many it has now, and `minutes` those of the last 24 hours. `minutes_used` of the list is the same for all calls to the outside together. `seen_at` and `seen_port` are where the provider sees us, if it says so. `held_back`: it does not sign in, because this machine may be a copy, see `RUSTERISK_MACHINE`. `why_failed` has only the code of what the provider has said. `unlisted` are addresses that the provider uses and that are not in `networks`, and `unknown` are numbers that were called and are not in the site. Both are the last ones. Compare them with the letter of the provider, and never add one only because it is there.
- **`proof`** is `{"at","by"}`: when an administrator has said that they have tried the line as it is, and who that was. Null: nobody has.
- **`emergency_missing`** lists why nobody can count on calls to emergency services over this line. `not_used_yet` or `not_known`, or else `no_answer` if its state is not `ready`, `held_back` and `signed_in_elsewhere`, because then a call back may not get here. Besides, `route` if nobody is rung when they call back, or `callback_has_no_phone`, and `proof`. If there is nothing, all is done that can be done before such a call. Even that does not say that one gets through.

**The password of a line is written and never read.** No answer, no mail, no entry in the record and no log has it. `sign_in` comes back as `{"user","register","password":"set" or "unreadable","password_since"}`, and the record and the mail say only that the password or the name is a new one.

- **A change leaves it out,** and then the one that is stored stays: `{"sign_in":{"user":"0755501234","register":false}}`. To enter the same one again counts as a new one, so nobody finds out that way what it was.
- **It goes only to the server that it was entered for.** With another `server` it has to be in the same request, or the answer is `400 password_needed`. So no line is ever without one, and a slip does not end calls to 000 on it. Another `port`, `domain` or `networks` keeps it.
- **It is stored encrypted,** with the key in `/data/totp-key`, for this line and this server. In the database it opens for no other one.
- **`unreadable`:** the key is not the one that it was saved with. Nothing is held up for that. The engine is told to go on with the password that it has, see "Lines are only for an engine that uses them". Everything about the line can change but `server` and `user`, which need the password again. The status names the line in `line_password`, and a mail says so once a day. Once the right key is back and the server has started again, the engine gets the password by itself.

- **What can cost money needs three settings,** `RUSTERISK_WARNING_MAIL`, `RUSTERISK_SMTP_SERVER` and `RUSTERISK_MOST_MINUTES_A_DAY`: a new line, another `server`, a network that was not in the list, more minutes, one more kind of number. `settings_missing` names those that are missing, and until they are there the answer is `409 setting_missing` with `settings`. To lower or to remove something never needs them.
- **`confirm_needed` for the first line** has `can_call_outside` with `extensions` and `phones`: how many can call outside once lines are used. Extensions with 0 minutes are not among them.
- **The codes,** each with `field`, and in a list with `at`: `400` with `invalid_name`, `invalid_office`, `invalid_area_code`, `invalid_host`, `invalid_port`, `invalid_network`, `invalid_networks`, `private_network`, `too_many_private`, `invalid_user`, `invalid_choice`, `invalid_calls`, `invalid_minutes`, `invalid_secret`, `password_needed`, `invalid_number`, `invalid_target`, `invalid_callback`, `invalid_limit` or `invalid_order`. `409` with `name_exists`, `number_exists`, `no_area_code` or `too_many_minutes`, which has `most` as well. Without a field: `409` with `lines_full` or `numbers_full`, and `last_route`, which is explained below.
- **A mail about each confirmed change** says what is different, and what it was before. A new line, another provider and more minutes have a subject of their own.

**Calls to emergency services.** A line has a **route** for them if it has a `callback`: an extension that is rung when they call back, besides the phone that dialled and whatever the number leads to. Calls to 000 try the lines of the caller's office first, and there those with a route before the others. So an office without a route is one where nobody has said who that is, and an office without a line shows them the number of another office. **Nothing here ever says that such a call gets through.** Never try it by calling 000.

- **To set or to remove one** never needs the three settings, because it cannot cost money.
- **The last route of an office** goes only if somebody says that this is meant, with `"without_emergency":true`. Otherwise the answer is `409 last_route` with `offices`, such as `[{"kind":"office","id":1,"name":"Office","why":"route_removed","shown":null}]`. `why` is `route_removed`, `line_removed`, or `line_moved` to another office. `shown` is the office whose number emergency services see from then on, as `{"id","name"}`. That can be the same one, if it still has a line. Null: there is no line at all.
- **`confirm_needed` has `emergency`** if a change means something for such calls: `{"lines":[names],"offices":[{"id","name","shown"}],"phones","proofs":[names]}`. `phones` is explained at "Offices". `proofs` are the lines that count as not tried any more. `lines` are those with a route over which such a call goes another way after it. Whoever has tried one with a call to a mobile phone has to try it again. That is so after a change of `office`, `server`, `port`, `networks`, `inside`, `domain`, `from_user`, `shown_in`, `sends`, `sign_in` or `main_number`, and of the order. `offices` are those that lose their last route.
- **An extension that a route needs cannot be deleted,** but its last phone can always be removed, because it may be stolen. Then `emergency_missing` of the line has `callback_has_no_phone`, the status names it in `callback_without_phone`, and a mail says so once a day.
- The mail about a change that takes the last route away from an office has a subject of its own, and says what emergency services see then.

**A line that somebody has tried.** Whether both sides hear each other, which number the other side sees and which address emergency services get, no program can find out. So an administrator tries it: from an extension that shows the main number of the line, they call a mobile phone.

- **All three have to be right,** and each is said on its own: `both_heard`, `number_shown`, which is the main number of this line, and `address_right`: the provider has the address of this office for that number. Somebody has to ask the provider for the last one.
- **There has to be such a call** in what the engine has written down, or the answer is `409 no_test_call`: to the outside on this line, with its main number, answered, with sound from the other side, and over. It counts for 24 hours, and only if it began after the line was changed last. The answer, the mail and the record never say which call it was, because it can be one of somebody else.
- **The proof goes** with every change of `office`, `server`, `port`, `networks`, `inside`, `domain`, `from_user`, `shown_in`, `sends`, `sign_in` or `main_number`. It stays with a change of the name, of `calls`, of `minutes_a_day`, of the order and of `callback`. `restored` takes all of them away. Whoever finds out that something is wrong after all takes it back, and nobody has to confirm that.
- It is for people only. The engine does not know of it, and tries a line without one all the same.

**`confirm_needed` has `ends_calls`** if calls on a line end with the change, because it goes, or because it gets another provider: how many there are now, or null if nobody knows. A call to emergency services goes on. Without `ends_calls` none ends.

**Numbers.** Each number belongs to a line, and says where a call to it goes. The main number of a line is one of them. It comes with the line and has `is_main`. A site has at most 500.

- **To add them,** each is written as people dial it from the office of the line, and comes back as `+61755501235`. `confirm_needed` has `numbers`: all of them as they were read, in the order in which they were sent, so that the page can ask about what will be kept. A number that begins with 13, 1300 or 1800 is fine here, because nobody has to show it. `target` is the same as in a line, and `name` is null or up to 40 letters. New ones need the three settings that a new line needs. To change or to remove some never does.
- **`when_closed`** is null, or `{"hours":id,"target":target}`: while these hours are closed, calls go to this `target`, and otherwise to the one of the number. Null: always the same way. It is the same for all numbers of one request, also for a main number, and a change of it is one of the number. So it needs the confirmation, and stands in the mail and the record.
- **To change or to remove them,** they are written as the list has them. Each is there once.
- **All of them or none.** If one of them is wrong, nothing is changed.
- **A number for the messages of somebody who takes none** rings the extension instead. The status has a problem that says so.
- **A main number stays on its line.** Whoever wants to move or remove it chooses another one for the line first. Until then the answer is `409 in_use`, with the kind `line` and `main_number` for `why`.
- **The codes,** with `field` and `at` as above: `400` with `invalid_numbers` if there are none, more than 100 or one twice, `invalid_number`, `invalid_name`, `invalid_target`, `invalid_hours` or `invalid_line`. `404 number_not_found`. `409` with `number_exists`, or without a field with `numbers_full`, `setting_missing` or `in_use`.
- **The mail and the record** have the numbers themselves, five at most, and how many more there were.

**Who can call outside.** Each extension can have two things of its own for its calls to the outside. Calls to emergency services need neither of them, and nothing here limits them.

- `minutes_a_day` is for how many minutes it can call in 24 hours. Null: as many as everybody has, which is `extension_minutes_a_day` in the limits. **0: it calls nobody outside but emergency services.** That is right for a phone in a hall or a lift.
- `shows` is the number that people see whom it calls, written as the list of the numbers has it. Null: the main number of the line. A call goes over the line of that number first. If it has to take another line, people see the main number of that one.
- **Only a number that people can see:** one of the site, which does not begin with 13, 1300 or 1800. If the provider of its line shows none but the main number, `shown_in` is `nowhere`, and only that one can be chosen.
- **While an extension shows a number,** the number cannot be removed, and nothing can change that would hide it. The answer is then `409 in_use`, with the kind `extension` and `shown` for `why`.
- **A new number to show and more minutes** need the three settings that a new line needs. Less never does.
- **`confirm_needed` has `can_call_outside`** when an extension with 0 minutes gets some, or all of them with new limits. `phones` is how many phones those have, because nobody had to look at them until then.
- **The codes,** with `field`: `404 number_not_found`, `400` with `invalid_number` or `invalid_minutes`, `409 too_many_minutes` with `most`, and without a field `409 setting_missing`.
- **When a new person comes** to an extension, both of them stay.

**New phones.** Without limits, which come with the first line, nobody can call outside, and anybody who is signed in can add phones. From then on every phone of an extension that can call outside can cost money. So whoever adds one needs the password and a code:

- **A new extension has 0 minutes** and calls nobody outside but emergency services. `minutes_a_day` in the body says something else: a number, or null for as many as everybody has. More than 0 needs the confirmation and the three settings, and there are the same codes as above.
- **A desk phone, a pairing code, a page in a browser and a new person** need the confirmation if the extension can call outside now. A new person counts, because that is a new extension for the call engine, which has used none of its minutes yet.
- **Everything is tried first,** as for a line, and the answer is `403 confirm_needed` only if nothing else is wrong. A `confirm` that is not needed is not looked at, and its code stays good.
- **What was confirmed is in a mail,** and in the audit record with the changes to lines. A mail about a pairing code does not have the code.
- **Removing a phone never needs a confirmation,** and neither does taking a pairing code back.
- **When an extension could not call outside and then can,** its unused pairing codes end, because nobody confirmed them. `can_call_outside` says how many such extensions there are, and how many phones they have. That is so for the first line, for more minutes, and for a kind of number where there was none.

In `GET /api/v1/status`, `since` is when the oldest change that is still waiting was made, and `reason` is a sentence for the admin. `state` is `not_applied` while the engine does not use that change, so a removed phone may still ring. It is `not_saved` when the engine uses all changes, but does not have them on its disk: a removed phone can only work again if the engine restarts before this server reaches it. That follows `saved` in the engine's `Status`, and ends as soon as it is true.

`engine_trouble` says why the server and the engine do not work together, also when no change waits for that. It is null when they do. `reason` is a sentence for the admin, and `kind` is one of these:

| `kind` | What it means |
|---|---|
| `unreachable` | Nothing answers, or the engine has closed the connection. It is down or starts just now |
| `silent` | The engine takes the connection and says nothing |
| `wrong_user` | The engine closes the connection without a word. It lets only the user 10001 in, and this server runs as another one. Or it ends while it starts |
| `another_server` | The engine closes the connection without a word. Another server may be connected to it. Or it ends while it starts |
| `other_version` | The engine runs, and is of a release that does not fit to this server |
| `other_database` | The engine runs with the phones of another database, and keeps them |
| `unknown` | The engine says something that makes no sense. The server's log has more |

Starting the engine again ends all calls. It can only help if it is `unreachable` or `silent`. With `other_database`, and for some releases with `other_version`, `engine` is `connected`.

**Where a phone is.** The engine tells the server the address of each phone. For an app outside the office, that is where somebody lives. So this `address` is for administrators only: never for a connection of another system, not in an event, and not saved. The audit record has other addresses: the one that each recorded request came from, and the one in each entry about 000. It is for administrators only as well. The engine's journal in the database has the address in each such entry too, and nothing shows it.

In a message, `left_at` is UTC, and `delete_on` is the day on which the message will be deleted, in the time zone of the site, such as `2027-03-24`. `number` is written as people dial it here, such as `0491570157`. It is null when the caller hid it, and can be faked by a caller from outside. `name` is null unless one of our own phones called.

### Planned routes

None of these exists yet. A route moves into the table above together with the code for it, and a test compares that table with the server.

| Method | Route | Who | |
|---|---|---|---|
| GET | `/api/v1/connections` | admin | Also the end and `read_today` of each. See "Other systems" for this and what follows |
| DELETE | `/api/v1/connections/{id}` | admin | With `?phones=remove`, the phones that were paired through it go too |
| PATCH, DELETE, POST | `/api/v1/extensions/{number}` and its `pairing` | also right `people` | Today only administrators can ask for them |
| GET | `/api/v1/events?after={cursor}&wait=25` | right `calls` | See "Events" |
| GET | `/api/v1/calls?after={cursor}&limit={1 to 100}` | admin, right `calls` | See "History". `&reference=` finds the calls of one person |
| GET | `/api/v1/calls/lines.csv?month=2027-01`, `/api/v1/calls/totals?month=2027-01` | admin, right `calls` | One row for each use of a line that began in that month, and the sums by line and by extension |
| GET | `/api/v1/lines` | also right `calls` | Without the name that a line signs in with |
| GET | `/api/v1/numbers` | also right `calls` | Also which extensions show it |
| POST, PATCH, DELETE | Countries that can be called | admin, confirmed | Only a change of a name needs no confirmation |
| PUT | `/api/v1/device/push` | device | Also has `app`, the bundle ID or package name. `409 other_app` if the server has no keys for that app |

**What is in use cannot be deleted.** Groups, hours, extensions and lines follow that rule today. The server compares the whole site before and after each change, so nobody can bring it into a state that the engine refuses.

**The password of a line** can be written and never read. A new `server` needs it again in the same request, or whoever changes the address would be sent the password. As long as the server cannot open it, a new sign-in name needs it as well.

### What the GUI has to say

- **Emergencies first.** The first words of every page are that these phones cannot call emergency services, or might not reach them, or that the page does not know, and to call from a mobile phone. It does not know while it is loading, when it has a fault, and where nobody has signed in. Pages for people who may be elsewhere say not to count on the office's desk phones in an emergency. The words go only when the server says for every office that a phone line answers, its own or one of another office, and that a phone is signed in. Then a notice says for which offices something is still missing, see "A line that somebody has tried".
- **Only what is known.** When the server does not answer, a page says that it cannot tell whether calls work, and to try one. It keeps the last warning about the engine. "Now rings", "removed" and "cancelled" are said only when the server has confirmed them. A new mobile phone "now rings" only if the server can also wake it. Otherwise the page says that it rings while the app is open. Until the engine takes apps, the page says instead that mobile phones cannot take calls yet. After a sign-out, the page says that a change was not done only if it knows that.
- **Shown once, never lost.** The password of a desk phone, a setup code, recovery codes and the secret of a connection stay on the screen until someone says that they are safe, even when the page changes or the session ends. After the session has ended, they are covered until someone asks to see them. That keeps eyes away, not hands. If the answer that had them is lost, the page says what to do.
- **Where a call goes.** The page of an extension and the one of groups say in one sentence what happens when nobody answers. An extension without a phone does not ring, so there it says that calls go straight on.
- **What goes and what stays.** Before a message is deleted or a number is given to a new person, the page says what will be gone for good. Where recordings are sent by mail, it says that they stay in the mail account.
- **Who else can see and hear it.** Above the messages of an extension, one sentence says who else sees who called, and who can play the messages.
- **A message is not lost by looking after it.** When an administrator plays a message, it stays new for the person that it is for. A button marks it as heard.
- **A link is for strangers.** The page behind a link in a mail does not ask who is signed in. It explains itself, and each of its ends says what to do next. An address is confirmed by a button and not by opening the link, because programs that check mails open every link in them.
- **The end of a certificate, in time.** Every page says when the certificate has a `problem`, or ends within 14 days, because after its end nobody can open the page that says so.
- **A pairing code works only while it is on the screen.** The GUI cancels it when the dialog is closed. It also ends with the session in which it was made, however that ends. One that was made with the admin token ends with that token.

### Protecting the API

- **Audit record.** Every change, sign-in, refusal and entry about 000 is recorded with who, what and from where. The record is kept in the database, apart from request logs, so that a flood of requests cannot push it out. The newest 10,000 changes, 10,000 confirmed changes to offices, lines and what they need, 10,000 entries about messages, 1,000 sign-ins, 1,000 refusals and 1,000 entries about 000 are kept, each counted on its own, and besides them the first and the last ones about 000 that "The record" names. What a connection does is counted apart from what everybody else does, with as many of each, so that neither pushes out the other. A refusal is recorded once a minute for each address, a token that does not work once an hour, and all of them together at most 60 times a minute. A sign-in with the right password and a wrong second factor is recorded as `second_factor`, because someone else may know that password. The answer does not say so. Each one is recorded, because they count for the warning below. These and wrong confirmations have 60 a minute and 1,000 entries of their own, so that nobody without a password can hide them. The tenth `second_factor` of an account within 24 hours writes a line into the log and sends a mail, at most once a day for each account. The right secret of a connection that comes from outside the networks of that connection is recorded as `connection_elsewhere` with the name of the connection, once an hour for each address that it comes from. It is serious as these are, and has 60 a minute of its own, so that whoever has such a secret and many addresses hides none of them. The warning about a connection does not wait for that room: the first time in a day that it is this connection, whoever looks after the site is told. The answer is that of a wrong secret. The first one of a connection within 24 hours writes a line into the log and sends a mail. A link from a mail that does not work is recorded as `voicemail_link`. The GUI shows the record on the page "Activity".
- **The log has a limit for strangers.** Requests that came without a session or a token that works get 60 lines a minute together, and so do failures of the server. The next line says how many were left out. A request that is signed in always has its line, and the server's own commands that succeed have none. A line has the address of the client, the route, the status and the code of the error, but never the path as it was sent. Connections that are closed because the head was too large or the answer was not taken have another 60 lines a minute, with the address and the limit. One that is not used, is too slow with its head, or sends what is not HTTP, has none.
- **What let someone in is checked again** when all of the request has arrived and its turn has come, because that can take half a minute, and a session, the admin token or a phone can be removed in that time. Changes made by people check it once more, inside the change itself.
- **One change at a time.** That is how the database works. Whoever is not signed in gets no turn before their code or key was found by reading. The only thing that is written for a stranger is the record of a refusal, with the limits above. If one does not come to its end for a minute, the server says so in its log and ends, and whatever runs it has to start it again: nothing else can use its connection to the database, not even to remove a phone. It notices that within two minutes, and until then nobody can remove a phone. If another program holds the database, a new start would not help. Then the server says so in its log, refuses changes with `503`, the code `database_held` and `Retry-After: 60`, also the playing of a message, because that is recorded, and goes on with everything else, such as the pages, pushes and the mail "Calls are not being recorded". Whoever is signed in can still look, unless the other program lets nobody read: then nobody can look, and sleeping apps are not woken either, because the server has to read who they are. While nothing can be saved, for this reason or because the disk is full, their use of the pages does not count, so they are signed out 30 minutes after the last use that was saved. Calls between phones that are awake need neither.
- **Only through `web.sock`.** The server has no port. It takes connections from the front and from its own commands, and closes all others unread. The front writes one line in front of each connection, see "The front", and has a second for that. The address in this line is the client's, for the limits, the log and the audit record. What a request says about addresses, such as `X-Forwarded-For`, is never read. Its own commands write such a line too, and get nothing but `GET /healthz` and `GET /calls`.
- **Only for its own name.** A request has exactly one `Host`, and that is `RUSTERISK_NAME`, with or without `:443`. For any other name it gets `421`. It gets `400` with no `Host` or with two, as HTTP/1.0, with a whole address in its first line, and for `CONNECT` or `*`. Both have the code `bad_request`, and end the connection. So does a request that says its length in two ways. Without a valid `RUSTERISK_NAME`, the server answers nobody but its own commands, its health check fails, and the log says why. Phones go on as before.
- **Guessing pairing codes and link keys.** After 10 failed attempts from one address in a minute, more get `429` with the code `too_many_attempts`. Attempts that work do not count.
- **Encryption.** If `RUSTERISK_URL` is `https://`, every answer has `Strict-Transport-Security` for a year. The address given to mobile apps must be `wss://`. Plain `ws://` is accepted only for this machine, for development. The address is `RUSTERISK_WS_URL`. Without it, pairing gets `409` with the code `no_app_address`.
- **Slow or many connections.** The front has 256 places for pages, and shares them out among its clients. The server has 272. It gives the front at most 264 of them, because a place that has just become free there can still be taken here, and 8 are for the server's own commands alone, so these always get in. One connection more from the front waits up to a second for a place, and holds none meanwhile. If there is none by then, it is closed. At most 128 wait, and the next one is closed at once. The head of a request has 10 seconds to arrive, and at most 16 KB and 64 headers. One that is larger gets `431`, and what is not HTTP gets `400`, both without a body. A client has to take more of its answer within 30 seconds, and all of it within 10 minutes. The kernel tells the server only in large steps how much a client has taken, so it can be a minute until such a connection is closed, and one that takes less than about 2 KB a second can be closed too. The server asks the kernel to hold 32 KB for each connection, and Linux then holds up to 64, so that slow clients do not fill the memory. One client can have 64 requests at the same time, and 32 of them can still be arriving. For one more it gets `429` with the code `too_many_requests`. The server's own commands do not count. Admins, phones and pairing each have their own places for requests, and signing in and setup have places for checking passwords. A request takes one only when all of it has arrived.
- **The admin token** is for command-line use on the same machine, before the first account exists. It must never be entered in a browser. A request with it comes through the front like every other one, so a script on the machine asks for the address of the site, for example with `curl --resolve pbx.example:443:127.0.0.1 https://pbx.example/api/v1/extensions`. It does not work from inside the server's container, because the server's own user gets nothing but `GET /healthz` and `GET /calls`. The file belongs to that user, so only that user and `root` can read it.

### Signing in

People sign in to the web GUI with a named account, a password and a code from an authenticator app (TOTP). There is no default account or password, and no way to turn the second factor off.

**Nothing here stops the phones.** At its start the server first reads `/data/totp-key`, because the engine needs the passwords of the lines, and connects to the engine whether or not that works. Only then it looks at `RUSTERISK_URL`, `/data/setup-code` and the keys for pushes. If the address is missing or wrong, or a file is damaged or cannot be read or written, the log says which. The server carries on without signing in: `GET /api/v1/session` says `off`, the GUI explains it, and everything that checks a password answers `503 sign_in_off`. Phones, the admin token and people who are signed in already carry on. Without an address, those people can only look, because the server cannot tell its own pages from those of another site. A damaged `/data/admin-token` stops only that token, and a damaged account only that account. A file that is missing is made at the start, but none is made or deleted while an update is being tried, because only the database goes back with the release before.

- **First account.** While there is no account, the GUI shows the setup page. It asks for the code in `/data/setup-code`, which only someone with access to the machine can read. The file is deleted when it has been used. Nothing is saved until the person has shown that their authenticator works. The `enrolment` from the first step is a 256-bit secret that lasts 10 minutes and allows five wrong codes. Deleting or resetting an account also cancels the setup codes it made, and so does changing its password or authenticator, because someone else may have made them.
- **Every account is an administrator** in the first release. An audit entry names the account. A refused sign-in is recorded with the name only if that account exists, because people type passwords into the name field by mistake.
- **Stored secrets.** Authenticator secrets and the passwords of lines are encrypted with the key in `/data/totp-key` (mode 0600), so that a copy of the database alone does not reveal them. Each is tied to its account, or to its line and the server of the provider. **Planned:** a backup has it as well, locked with a key that is not on the machine. Any other copy should keep the two apart. A snapshot of the whole disk has both, so whoever can read snapshots can read the secrets. Without it the authenticators stop working, but recovery codes still do, and the passwords of lines have to be entered again.
- **Lost authenticator or password.** A recovery code replaces the authenticator code once. Recovery codes go on working after a change of the password. Nobody can sign in with them alone, and if they ended with it, whoever has them on paper would find that out on the day when they need one. Whoever thinks that somebody has seen them replaces the authenticator, which makes new ones. To replace the authenticator for good, a signed-in person uses the account page. Someone with access to the machine can also run `rusterisk-server reset-account <name>`. It keeps the name, cancels the password, authenticator, recovery codes and sessions, and prints a setup code that works for that name only. It can be repeated, it is audited, and it works while the server runs. While an update is being tried it changes nothing and says so.
- **Damaged accounts.** If the stored name or ID of an account makes no sense, nobody can sign in to it or reset it. The others still work, and such an account does not count when someone wants to delete the last one that can sign in. If all accounts are damaged, the way back in is `reset-account`, with any name. It shows their names, asks for a `yes`, and then removes them, which is audited. When the server starts the next time, it offers a setup code as it did the first time. Extensions and phones stay. This never happens by itself or over the network, because otherwise someone who can damage an account could make a new one.
- **Cookie.** `__Host-rusterisk`, with `Secure`, `HttpOnly`, `SameSite=Strict` and `Path=/`. A session ends after 30 minutes without use, and after 12 hours in any case. One that was last used in the future ends too, because the clock was wrong. Requests that a page sends by itself carry `X-Rusterisk-Background: 1` and do not count as use, and neither does `GET /api/v1/session`. The session ID changes at every sign-in.
- **Requests from other sites.** `RUSTERISK_URL` is the address of the site, `https://` except on this machine. Every changing request without a bearer token, including setup and sign-in, must have `Content-Type: application/json` and exactly that `Origin`. Anything else gets 403. `Host` is not used for this, because requests that other sites cause have the right one too. Pairing is exempt, because the app sends no `Origin` and uses no cookie. Without the setting nobody can sign in.
- **Confirmed routes** also need `confirm` in the body, with `{"password","totp"}` or `{"password","recovery_code"}`, however recent the sign-in is. A wrong confirmation counts as a wrong sign-in, and five of them end the session. **Changes to offices, to lines and to what they need are tried first and taken back.** If something is wrong with one, the answer says what, whether there is a `confirm` or not and whether it is right. So a mistake costs no code, and nobody learns anything about one from it. If only the confirmation is missing, the answer is `403 confirm_needed`. With it, the code is used up and the change is saved in one transaction, or neither is. Each such change is in the audit record with what it was before, and a mail to `RUSTERISK_WARNING_MAIL` says so.
- **Guessing.** A TOTP code works once, and only for the current half minute and its neighbours. Wrong attempts slow down further attempts for that name and for that address, up to a minute. An account is never locked. So that a stranger cannot keep the owner waiting either, a browser that has signed in before keeps a random `HttpOnly` cookie, stored hashed. It gives that browser its own delay and its own place for password hashing, and never any access. An unknown name is delayed in the same way and takes as long as a wrong password. Only a few password hashes run at once, with separate places for confirmations and for known browsers. At most 64 sign-ins from browsers that are not known wait for their turn. One more gets `429` at once with the code `too_many_sign_ins` and `Retry-After: 5`, and does not count as a wrong attempt.
- **Page protection.** The server sends the GUI with a content security policy that allows only its own files: no inline script or style, no other sites, no framing. Recordings are played from the memory of the page, for which it has `media-src blob:`. They are never in the browser's cache. No secret is kept in the browser's storage, in an address or in a log. A page of another site that opens ours in a window gets no hold of it (`Cross-Origin-Opener-Policy`). Every answer has `X-Robots-Tag: noindex`, which honest search engines go by. It keeps nobody else away.

## Calls

What someone dials is looked at in this order. The first that fits decides.

1. An emergency number, in any form. See "Emergency calls".
2. A feature code. There is one: `*99`, the sound check. The engine answers it by itself and plays a tone for ten seconds, or until the phone hangs up. Only a phone of the site gets it, nobody can be transferred to it, and the journal has no entry for it.
3. An extension, or a group with a number of its own.
4. A number of the public network, if the site allows its kind or has opened its country.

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

The words of each 503 are `Not Connected`, because some phones show them, also to somebody who has called for help.

**When nobody takes a call.** Extensions, groups and numbers outside each have `seconds`, how long they ring, and `then`, where the call goes after that.

- **`then`** holds when nobody answers, when everyone is busy or declines, when no phone can be reached, and when somebody is `away`. If nothing has led to a person, the caller hears the reason that says most: busy before no answer. If somebody could have answered for the whole time, everything before that no longer counts. We take that for granted only if a phone has said that it rings.
- **`seconds`** begin when the first phone says that it rings, and never without one. If none says so, they have 15 seconds, whatever the site says. Then the call goes on to `then`, or ends. So five such steps can be 75 seconds in which the caller hears nothing. A phone that rings and never says so has only these 15 seconds as well, and whoever answers within them gets the call. So that a lost packet hardly ever does this, a phone that has said only 100 gets the same `INVITE` again, 1, 3, 7 and 11 seconds after that, and replies with its 180 if it rings (RFC 3261, 17.2.1). Otherwise a 180 that got lost would come again only after a minute. 17.1.1.2 says that we should not repeat the `INVITE` then. We do it on purpose, because the phone cannot tell it from the case that its 100 was lost. This is only for phones over UDP, and for a call to 000 on a line, see "A line that does not reply".
- **`away`** means that the phones of this person do not ring, also not in a group, and no push goes out either. Only the person, their app or a connection switches it, over the API: once in 10 seconds and 100 times a day at most, with an event and an entry in the audit record. A site that differs only in `away` does not begin its minute anew, or somebody could keep every site from becoming a good one.
- **In a group,** the phones of all members ring at once, for the `seconds` of the group. That is up to 32 phones. When few places are free, it is fewer, so that 40 places are left for other calls, but up to five ring as long as there are places at all. The same holds for one person with more than five phones. Phones that seem gone come last, and `sip` refuses them, see "Asking phones": those that have replied to our questions before, and not to the last one. Among all others, the first phone of each member comes before the second of any. In which order those are tried that seem gone is not promised. The `then` of a member does not count there. If all members are away, the `then` of the group is next at once.
- **The phone that calls never rings itself.** If its owner is a member of a group that the call comes to, the other phones of that person do not ring either, because nobody is there to take the call. If nobody else is left, the `then` of the group is next at once. Whoever dials their own number does ring their other phones. That is on purpose. If a `then` leads back to the caller's own extension, no phone of that person rings, and the call goes on to the `then` of that extension, or ends.
- **At most five steps.** `check` refuses a longer way and a circle. The engine counts them once more at each call and ends the call after the fifth, because a site from its own disk is used even if it breaks a rule.
- **Messages.** If the way of a call leads to the messages of an extension, the engine takes the call itself, and whoever calls can leave a message. See "Voicemail". If none can be taken, the call ends as it would without: 486 or 480. The engine goes there only where the site says so. The server says so for every extension that takes messages and sends such calls nowhere else: its `then` is its own messages. So a call that nobody there answers, that everyone declines, or that finds no phone, ends in a message, and one that is sent on to somebody else ends in the messages of the last one on its way, if that one takes them. The messages count as a step. Where they would be the sixth one on a way that somebody has set, that way stays, the last extension on it gets no messages from any call, and the pages say so.

- **A call in progress can change.** Either side can put it on hold, go on or change its address with a new offer. Whoever does that agrees on it with the engine alone. The other phone is asked only if it may send a codec for sound that is to go, if packets need another length, or if a phone that wanted our offer has taken keypad digits and the other one has none yet, unless it has left them out itself. The two kinds of G.711 count as one there. If a phone leaves out the keypad digits while it holds the call, as some do, the other one is not asked because of that and keeps its own. If it goes on without them, the other one is asked once for a change without them, so that it sends its tones as sound, and again when they are back. A phone that holds the call is not asked because of them. If both make an offer at once, one of the two is made again a moment later.
- **Whoever waits hears music.** If one of two holds the call, the other one hears soft chords that the program makes itself, from their beginning and again and again. That is the same whichever phone holds, so what a phone plays itself meanwhile is not passed on. Somebody outside who holds the call and still sends sound has music of their own, and that is heard. If both hold the call, neither hears anything. In a call to 000 nobody hears music.
- **A line is heard before somebody answers.** Many providers play the ringing tone themselves, or say in words why a number cannot be reached. So whoever has called hears the line as soon as it sends sound, if both can use it. A caller on a line hears none of that, only their own provider's tone. If that line then gives way to another one or to a phone, the ringing tone comes from us.
- **A change can fail.** One that the other phone refuses is still made for the phone that asked, if the sound of both still fits. Otherwise that phone hears 488, and what was agreed before stays.
- **A call can be transferred,** by whoever has called and by whoever was called. Their phone hears that it is done, and is out of the call at once. The one who is left over hears music, and a ringing tone from the moment when a phone rings, until somebody takes the call. There are two ways:
  - **Without asking first.** The call goes where it would go if the phone that transfers it had dialled the number: to an extension, a group or a number outside, and on to their `then` or to messages. Whoever is called sees who waits for them, and not who has transferred the call.
  - **After asking first.** Somebody has two calls, and the two others talk to each other from then on. If the second one only rings, whoever is left over waits there in their place. If it has come to messages, whoever is left over hears them from their beginning and can leave one.
- **A transfer that cannot be done changes nothing.** The number does not exist, or this phone may not call it, or one of the two calls is not up yet. The phone hears no, and its calls go on.
- **A transfer that nobody takes comes back.** If the whole way ends with nobody, the phone that transferred the call rings: for 30 seconds, also if its owner is `away`, and without `then`. It shows "Back:" and who waits. An app that a push can wake is woken for it as for any other call, also if it has no connection by then, and so is every other app of that person: whichever wakes rings. If nobody is there either, the call ends.
- **A transfer may never do more** than the phone behind it, and a caller number gives nobody any right. A line that it needs is one of whoever transferred, with their limits and their minutes. The 4 hours of a call go on.
- **Phones cannot forward calls** (302). Forwarding belongs to the site, where the limits hold: only `if_unreachable` of an outside number and an `Outside` in a `then` call someone outside.
- **Lines stay apart.** A call that comes in through a trunk reaches what the site says for its number, and never another line. The one exception is a call that the site diverts, see "When no phone can be reached". Calls from a trunk are accepted only from its `networks`. A call that comes in on a line is never one to 000, whatever number it is for.
- **A removed phone** loses its registration and the calls that it is in within 5 seconds, except an emergency call. An app or a page keeps its connection for that call, can do nothing else on it, and loses it when the call has ended. So does a phone with a new password, because someone else may have the old one, and one that is of another kind now. Two calls with the outside that it has joined and left end as well. A call that it has passed to a colleague goes on, because the colleague's phone is in it.

## Offices, lines and numbers

**An office** has a name, an area code, the networks of its phones, and at least one line of its own, whose number the provider has registered for the address of that office. The office decides which line a call takes, and which address emergency services see. For a phone over UDP, the first of these that there is counts:

1. The office whose network the phone calls from, also for a phone whose sign-in fails or that was carried to another office.
2. The office that the phone names, `office`. Only a desk phone can have one.
3. The office of the number that the extension shows.
4. The first office.

For everything that comes over TLS, so also for apps and browsers, the first one is left out, because an address that the front has passed on chooses no office, whatever it looks like. **Planned:** if that address fits another office than the one that the phone names, the status warns, and nothing more. For a call to 000 over TLS without a sign-in, the other three go by the phone whose name was given. Nobody has proved that name, and the record says so. If there are several offices, the status warns while there are desk phones that name none and that no network fits. It says the numbers of ten extensions at most, and how many more there are.

### How a line talks to its provider

| Message | From | To | Contact |
|---|---|---|---|
| `REGISTER` | The sign-in name at the provider's domain | The same | `rusterisk` at the public address, with this line's port |
| Call out | The sign-in name at the provider's domain, or the shown number there if `shown_in` is `From` | The number at the provider's domain | The same |
| A line without sign-in | The shown number at the public address, or `from_user` there if `shown_in` is not `From` | As above | The same |

- **The provider's domain** is `domain`, or else `server`. **The name in From** is `from_user`, or else the sign-in name. A line without a sign-in has the shown number there if it has no `from_user`.
- **`shown_in`** says where the provider looks for the number that we show: `From`, `AssertedIdentity` (`P-Asserted-Identity`), `RemotePartyId` (`Remote-Party-ID`), or `Nowhere`, when it always shows the main number. The address with the number has the same host as the one in `From`.
- **`sends`** says how numbers are written: `0733334444`, `733334444`, `61733334444`, or `+61733334444`. The first two have `0011` in front of a number overseas, and 13, 1300 and 1800 numbers stay as people dial them.
- **`inside`** is for a line in our own network, such as an adapter in the office. It is told the office address, and every other line the public one. No part guesses that from an address. The `server` of such a line is always an address and never a name, and no other line can have a private one.
- **`our_port`** stays the same as long as the line exists. Removing one line moves no other.
- **A line that gets another provider** loses its ordinary calls, like one that is removed. That is so if `server`, `port`, `inside` or `our_port` changes, or if one of its `networks` does not lie whole inside one of the new ones. A wider network ends no call, and neither does any other field. A call to 000 goes on. `crates/link` decides it for the engine and for the server, so that a page can say it before the change is saved.
- `REGISTER` asks for 120 seconds and is renewed after 60. A small packet every 20 seconds keeps the way back open. Signing in and calling do not depend on each other: a line whose `REGISTER` is refused can still be tried.
- **A line that lacks its password** (see "The site") sends no `REGISTER`. Its state is `SignInFailed`, and `lacks_password` says why. No ordinary call takes it. A call to 000 tries it in its turn, without a signature. If the provider asks for one, this line has refused, and the next one has its turn. All that it sends has the sign-in name, as if the password were there. Calls from the provider are taken as on every other line.
- A new call on a line has at most 1,300 bytes, because some networks lose larger packets. If it has more than 1,000, it goes without the name of the caller, so that there is room for a signature. An ordinary call that is still longer than 1,300 bytes is not sent, and counts as refused by this line. A call to 000 goes out however long it is. What we send later in a call has no such limit.
- A caller who hides the number shows no name either, except to 000.
- In a call, each machine of the provider gets its replies where it has asked from. What we begin goes to the server that was called.
- If our public address changes while a line rings, a `CANCEL` and the `ACK` of a refusal still name the address that their `INVITE` has named (RFC 3261, 9.1 and 17.1.1.3). What begins after that names the new one.

**Which of our numbers was called:** the Request-URI, if it names a number of the site and does not only repeat our `Contact` or sign-in name. Else `To`. Else the main number of the line, and the page "Lines" shows the number that is not in the site. **Who calls** is in `P-Asserted-Identity`, then `Remote-Party-ID`, then `From`, and `Privacy: id` hides it.

**A number that rings nobody.** The engine has no recordings yet that say why. So it refuses the call, and whoever calls hears what their own provider says then: `404` for a number that is not in use, and `480` if the office is closed, or if the call is for a mailbox that takes no message now. **Planned:** recordings for both.

### Which number is shown, and which line a call takes

The call shows what the extension `shows`, or else the main number of the first line of the caller's office, or of the site if that office has none. It takes the line of that number, and then the others in the order of the site: at most 3 lines and 12 seconds in all. On another line it shows the main number of that line. If nobody answers for 2 minutes, it ends.

| | |
|---|---|
| Next line | It has no address or lacks its password, is full, is at its limit, or does not reply in any way for 4 seconds. Before it rings also 400, 401 or 407 after our answer, 402, 403, 408, 484, 488 and 5xx |
| Not the next line | 100 and a challenge are replies and stop the 4 seconds. Busy, no such number, a refusal by the person, and whatever comes after it rings |
| A line that is out of order | Comes last, but is never left out |
| A late answer of an earlier line | Gets `ACK` and `BYE` at once |

### Hours

A number, or a `then`, can lead to one of two places by the hours of a schedule (`ByHours`). A schedule has a time zone of its own, openings for the days of the week, and special days. A special day counts in place of the week. If it has no opening, it is closed all day, and so is a day of the week that has none.

- An opening has begun with its first minute, and at its end it is over. One that goes on after midnight is written as two: until `24:00`, and from `00:00` on the next day.
- **The clock on the wall counts,** in the zone of the schedule. When the clocks are put back, an opening in the hour that comes twice counts twice. When they are put forward, one in the hour that is left out does not happen.
- `is_open` in `crates/link` decides it for the engine and for the server, so a page says the same as the calls do.
- `crates/calls` has no clock of the world, and is told which schedules are closed. The engine looks after each new site and at each full minute, and says it when something has changed. So once somebody has put the clock of the machine right, the hours are right within a minute.
- What nobody can work out counts as open, such as a zone that this release does not know. A phone that rings is better than a call that reaches nobody.
- The hours count at the moment when a call gets there. One that rings or talks already stays where it is when the hour strikes.

### When no phone can be reached

Each outside number can have `if_unreachable`, another number of the public network, such as a mobile. It holds when no phone on the whole way of the call can be reached, and comes before every `then` on it. A person who is `away` counts as reachable, because they have chosen not to be rung. Only a group whose members are all away, and that has no `then`, goes there as well. It does not hold for a way without any phone on it, such as one that goes straight to messages or a sentence. It is decided for each call:

- No phone is there, and no app could be woken: at once.
- No phone has sent any reply for 4 seconds, and no push went out. If one went out: after 15 seconds without ringing.
- Once a phone has replied, the call goes its normal way.

While the number outside rings, the phones go on ringing, and the first answer wins. The time for ringing begins anew. It shows the number that was called, on the line of that number.

There is one such call at a time for a number, and never to a number of the site, to an emergency number, or to one that is closed. Its minutes have a share of their own, as if the number were an extension.

**A number outside in a `then`** (`Outside`) is called by the same rules, with the same limit of one at a time and out of the same share. If a colleague calls and no number outside was called, it is as if the person whose `then` it is had dialled: with their line, the number that they show, and their minutes.

An outside number can have a `name`, such as "Orders". The phones show it in front of the caller.

### Limits on calls to the outside

The owner pays for whatever is dialled, also after a break-in. An answered call counts in full minutes and as at least 2, because a call to a 13 number costs the same however short it is.

| Limit | Set |
|---|---|
| Minutes for the site, and for each line | When a line is added. There is no default |
| Minutes for each extension | The same. An extension can have a limit of its own, which can be higher than that of the others. It belongs to the ID of the extension, so a new number does not begin a new share. With 0 it calls nobody outside but emergency services |
| Minutes overseas | 0 until an administrator opens a country |

- All of them count the last 24 hours, by a clock that nobody sets while the engine runs.
- At 80, 100 and 120 percent a mail says so, with all that was used up within the last 24 hours. After one, the next waits for 15 minutes. **Planned:** an event says so as well. At 100 percent new calls to the outside are refused with 503. **Planned:** a desk phone hears why. At 120 percent calls overseas end. National ones go on until the longest time of a call.
- **Minutes count while a call is up,** each as it begins, and not only when the call ends. Otherwise 100 percent would come hours too late. What is up at that moment goes on, so there can be up to 240 minutes more for each of these calls. That is why two things at the provider belong to the limits: how many calls it carries at once, and a limit of its own for a day. Ask for both when you order a line. The mails about minutes come from the server, and the engine writes the same into its log.
- Of the limits of an extension, the site and the line, the smallest holds. The site is not refused if they do not fit each other, or lowering a limit in a hurry could fail.
- An administrator can raise a limit with a confirmation, up to `RUSTERISK_MOST_MINUTES_A_DAY` and `RUSTERISK_MOST_OVERSEAS_MINUTES_A_DAY` in the settings. More takes someone who can sign in to the machine.
- **The engine reads these two settings itself,** and they hold whatever the site says. A site that has more is taken as it is, and the engine counts with the smaller number. It does not refuse such a site, or a phone could not be removed until the numbers fit, and it does not change it, so the whole number holds again once the setting allows it. The percentages are those of the smaller number. The status warns as long as the two differ. The minutes that are used up belong to the engine and not to a site, so neither a new line nor another database begins them anew.
- Two calls to the outside that somebody has joined and left belong to that person: to their minutes, and to their 2 calls to the outside.

**None of this holds for a call to 000,** see the end of the next section.

## Emergency calls

The numbers are 000, 0000 (for people used to dialling 0 for a line), 106, 110, 111, 112, 117, 118, 119, 911, 933 and 999.

They are part of the program. No setting can add or remove one. `+61` in front of one of them is ignored, and so is a `#` behind it, because many phones send a number with that key. A trunk is sent 106 for 106, and 000 for all others, because 112 does not work from fixed lines.

**Who may call them.** Every phone that is signed in. A phone on a local network whose sign-in fails may as well, once it has answered one challenge with anything, because that proves its address. Such an answer is good for one call: the same one again gets 401 with `stale=true`, and is no call and has no entry. Only while all callers without a sign-in together have used up what they have in a second, it gets 503 and counts like every other call over that limit. If the table of addresses is full, see "The record", that is not known of a new address, and its call goes on. `RUSTERISK_EMERGENCY_WITHOUT_SIGN_IN` is on by default. `no` holds only once the engine has the whole last site: from the server, or from its disk if the server has sent no later one and nothing of it was left out. In what is left of a site (revision 0) phones can be missing, so until then a phone on a local network may call 000 all the same. Whoever is at the address of a trunk always has to sign in, also for 000 and also while nobody can. This does not hold for a trunk whose `networks` on a local network have more than four addresses together, because that is most likely an office. Over TLS an address proves nothing, so other rules hold there, see "Desk phones over the internet".

**Never refused for its form.** `urn:service:sos` counts as 000. Of a message with several parts, such as a location, only the one about the sound is read. If nobody can read it, the phone gets our offer. It does not matter what the message requires, whether it has one usable `Contact`, or whether there are headers behind the address (`?x=y`). And a call that a signed-in phone has made and that cannot be carried at all is written down like every other one. Three things are left out, and have no entry: a message that cannot be read, one of another version of SIP, and one with the tag of a call that we do not know. That last one changes an old call, for example after a restart, and must never become a new call to 000. It gets 481. The two others get 503 without `Retry-After`, so that the phone hears at once that this call goes nowhere. So does a call to 000 that is too large or has too many headers, and it has no entry either. For the reply the engine reads the first 8 KB and the first 100 headers, leaves out every line that is no header, and needs `Via`, `From`, `To`, `Call-ID` and `CSeq`. Without one of these there is no reply, and none if it would be longer than the call. The log says so at most once a minute, and how many there were in between. Any other message that is too large, has too many headers or is too broken to answer gets no reply at all.

No limit for ordinary calls applies, on number, time or money. The only limits are those of this section, so that one phone cannot use up what is kept free for all.

Ports, legs and memory for 20 emergency calls are always kept free.

**Which line, and when.**

| When | What |
|---|---|
| Order in an office | Lines with a route and room by our count. Then lines with a route that are full by our count. Then those without a route. None is left out, not even one that is out of order. The caller's office first, then the others. The page does not let anybody think that an office is ready while its lines have no route |
| A line refuses, or rings and then refuses, or answers with sound that we cannot use | The next line of this office at once. In the last case it gets `ACK` and `BYE` |
| No reply of any kind for 2 seconds, or a reply and no ringing for 5 | The next line of this office as well |
| No reply of any kind for 4 seconds | The line counts as given up, so others can begin. The attempt goes on, and ends only when another line needs its place |
| It has replied, and has not rung 40 seconds after that | It ends, also if nobody needs its place, and counts as refused. The provider may first wait 32 seconds for a way of its own that is dead, but not for ever |
| Each line of the office has refused or counts as given up, or 10 seconds without ringing | The lines of the other offices, by the same rules. An office without a line of its own begins here, and the page warns all the time |
| A line rings | Nothing new begins. Every number from 101 to 199 counts as ringing, also early sound, because 000 may begin with a recording |
| It has rung for 30 seconds | The next line begins as well. The one that rings is not touched |
| Two ring already | Nothing begins. If the second place is held by a line that does not ring, that one gives way |
| At most | Two lines at once, and never two attempts on one line. The first answer wins, and the other one ends |
| The last attempt of this phone rang for 30 seconds without an answer, and it dials again within 5 minutes | It begins with another line of the same office. If only another office has one, that line begins together with the one that rang, never instead of it, because 000 should see the right address first |

Emergency services always see the main number of the line, because that one has an address. A wrong address is better than no call, because the person at 000 asks.

**A line that does not reply.** For 000 our `INVITE` is repeated at least every 4 seconds while a line does not reply, so that a line that comes back hears of it soon. An attempt that has to give way before its line has said anything is not repeated any more. If the line replies to it after all, we end it at once. The same holds for an attempt that has ended by itself, because nothing came back. The next round may begin a new one there.

RFC 3261 (17.1.1.2) wants the pauses between repeats to double. For 000 we leave that rule on purpose: the pauses would grow to 16 seconds, and a line that is back would hear nothing for as long. It is the same message each time, so the other side takes it as a repeat and never as a second call (17.2.3).

A line that has said only 100 to a call to 000 gets the same `INVITE` again as well, 1, 3, 7 and 11 seconds after that, because what it said next may have got lost. An ordinary call on a line does not do this, because nobody knows what each provider makes of it. For 000 it is worth that risk.

**Room on a line.** When it is the turn of a line that is full by our count, its newest ordinary call ends, one that may be 000 calling back last of all, and 000 is tried there up to three times, 500 ms apart, because the provider may not have seen the end of that call yet. If only calls to 000 are up there, it is tried all the same.

- **A guess:** the line refuses although our count says that it has room. Then the same, but once in 10 minutes for each line, whoever calls, on at most two lines for each call, only in the first round, and never for somebody without a sign-in.
- **Never after a number that does not speak of room:** 404, 484, 604 (the number dialled), and 3xx, 400, 401, 407, 415, 420, 421, 482, 483, 488, 505, 606 (our message). For those the next line begins at once.
- **At most one ordinary call ends for each line and each call to 000,** over all rounds. For those without a sign-in once a minute, for all of them together, and only by our count.
- **The place that was made stays closed to ordinary calls,** in and out, until 10 minutes after the call to 000 has ended. If several calls to 000 were on that line at the same time, one empty place there stays closed and not one for each of them. The next call to 000 takes it and ends nobody's. So does a call to the number that was shown, because for 24 hours that may be 000 calling back. After a guess it stays closed only if the line then rings or answers, because otherwise it has refused for some other reason. What a guess says about how many calls the provider allows holds until 10 minutes after the call that has guessed, whoever dials 000 after that.

**Planned: the sentence.** The moment for it is the first of these: there is no line, or each line has refused or counts as given up, or 15 seconds have passed without ringing, or the caller has no place for a line, see "Who has a place, and who gives way".

| Who calls | At the moment |
|---|---|
| Desk phone | The sentence, again and again: "This phone cannot reach emergency services. Hang up, and use a mobile phone." If that cannot start within 200 ms: 503 |
| App, browser, and everybody who has dialled 106 | 503, and the attempts end. The app then hands over to the mobile's own dialler. A voice is no use to somebody with a teletypewriter |

- **While it is heard,** the attempts go on, and every 10 seconds, six times at most, there is another round with the lines that the site has then. A new round begins no count again, and on a line whose last attempt still goes on it begins nothing. One in which nothing begins does not count.
- **It stops as soon as a line rings.** Then the caller hears a ringing tone, or what the line sends before its answer, because a 180 is no use after we have answered. If that line refuses after all, the sentence begins again at its first word. If it answers, they are connected.
- **The phone is told to show `NOT CONNECTED`** beside the emergency number, if the site has no line. Otherwise it would show 000 and a clock, and somebody else in the room could believe that help is on its way. That goes out in a 180 and in the 200 straight after it, in `P-Asserted-Identity` and in `Remote-Party-ID`, because phones differ in when they read it and where. At a site with a line the phone is not told to, because we know of no phone whether the words would go away once the line answers.
- **It ends** 2 minutes after the last attempt has ended, or after the sentence has begun if there was no attempt. These 2 minutes never end a line that rings.

**A call to 000 that is connected** goes on if the phone never confirms our answer with its `ACK`, and also if the phone or the provider says that it does not know the call (481). Neither says whether the two still hear each other. If its line changes or goes from the site, the call keeps the port and the networks of that line until it ends. So the provider can still reply, make an offer and hang up. Whatever else comes from networks that only such a call keeps gets no reply and begins nothing.

**Whoever may call 000, and is neither connected nor hears the sentence, gets 503,** without `Retry-After`. With that header a phone is told to send us nothing for a while, also not the next call to 000. Whoever has to sign in first and has not, or has not answered the challenge, gets 401, as for any other call. For the messages that "Never refused for its form" leaves out, that paragraph says what they get.

**When nobody can sign in.** The engine has taken no site from the server since its start, and no desk phone counts in the one from the disk, or there is none. So it is if `devices.json` is missing or cannot be read, and also if an older site is in use and none of the desk phones in `devices.json` is in it with the same password. With `emergency.json`, all desk phones in `devices.json` count. The newest site is a list of phones, also when it has none, so with that one it is never so. The calls and the warning in the status go by this one rule, and not by the file alone.

**There is one exception, while nobody can sign in.** Then a call that has to be signed gets 503 once it has answered a challenge of ours that is still good, also without `Retry-After`. A `REGISTER` that has answered one gets no reply at all, because some phones stay away for 20 minutes after a refusal, and ask again soon if they hear nothing. Nothing of a `REGISTER` is kept. Over UDP the phone repeats it for half a minute, and if there is a list again by then, that signs it in. Otherwise it asks again after its own pause. Only 000 on a local network goes through. The password may be right, and only we cannot check it. After a second 401 a phone may never try it again by itself. **Planned:** all of this holds over TLS as well, where a phone does not repeat a `REGISTER` and always asks again after its own pause. For 000 over TLS, see "Two ways in without a sign-in".

**What a device's home is.** The limits for calls to 000 count a device twice: once at its home, and once at all its other addresses together. The home of a desk phone is the address where it has signed in first. If the phone has not signed in there for 30 days, its home moves to the next address where it stays for an hour. A new password ends the home, and the next sign-in gives a new one. An app or a browser has no home, so it counts once, wherever it is. **Planned:** a desk phone over TLS has a home as well, the address that the front says, and the same address without TLS is another one. Nothing else goes by the home: a phone rings where it is signed in.

**Who has a place, and who gives way.**

| | Signed in | Not signed in |
|---|---|---|
| At once | 2 for a device at its home, and 2 for all its other addresses together | 1 for an address, 4 in all. 20 in all while nobody can sign in |
| New calls in a second. One more gets 503 and takes nobody's place | 20 for a device at its home, and 20 for all its other addresses together | 2 for an address, 20 in all for each way in. An address that has had a call within the last 30 seconds gets another one only while fewer than 10 of all were taken in that second |
| In all, signed in or not, and by whichever way | 20 | The same 20 |
| Transfer | Yes | No |

60 legs are kept for these 20, three for each call.

The limits for new calls in a second are there already, for whoever is signed in and for everybody on a local network. A call over them is in the record like every other one.

A new call that is over its own limit takes the place of an older one of the same device and the same address, in this order:

1. One that hears the sentence.
2. One that no line has answered yet.
3. One whose phone has sent neither sound nor a report for 10 seconds, and does not know the call any more or has not replied to our question within 4 seconds. A report (RTCP) is a short message about the sound. Phones send one every few seconds, often also while they are muted or on hold. If only reports come again after a silence, the phone still counts as silent for up to 10 seconds. For somebody without a sign-in, 481 counts as "does not know it", in this one case.

A call with anything else is never cut. Then the new caller hears the sentence, and a line is tried for them in the next round if a place is free by then.

**Whoever calls from behind one address counts as one,** such as all the handsets of a cordless base, all the sockets of an adapter, or a branch behind a router that hides its addresses. Without a sign-in, such an address can hold two calls to 000 at once. If the first is connected, the second caller hears the sentence, and the third gets 503.

- **Over a limit for all** (4, 20) nobody loses a call to somebody else, except one that has heard the sentence whole at least once and has no round left, or one whose caller has used up the time in the next point. If there is none: 503 and an entry. Whole means the silence in front, the sentence and the pause after it: 10.5 seconds, and after a ringing tone counted anew. So a place is free for somebody else after 10.5 seconds at the earliest, unless that time is used up, and until then a new caller gets 503.
- **Each address and each device has 21 seconds in 10 minutes** during which its calls are protected while they hear the sentence, however many calls there are. A call whose sentence begins before these are used up is protected until it has been heard whole. After that a call gives way at once while it hears the sentence, if somebody needs the place who still has time left. The time runs from the moment the engine asks for the sentence until the sentence stops, and twice as fast for two calls at once. For a device it stands twice: once at its home, and once for all its other addresses together. The 10 minutes begin with the first such call, and after they are over with the next one. A line that rings or has answered is never cut by this or by the point above, and neither is an attempt from which something can still be expected: in its first 4 seconds, and for 15 seconds after the first reply of its line, until that line refuses. Up to three tries on a full line are one attempt: the 15 seconds run from the first reply to the first try, and do not begin anew with each try. Once the time is used up, a round that is still to come protects nobody. What "Two ways in without a sign-in" says about a call over TLS takes precedence over this point and the one above it.
- **A line that is full of calls to 000:** everybody gets one before anybody has two. If a phone that is signed in has no call to 000 on any line, a place is made for it, by number 2 or 3 above, before the lines of other offices are tried. Only two kinds can lose theirs: the second call of a device, and those without a sign-in while they hold two or more, of both ways together: one over TLS first, and otherwise the newest. For somebody else's call, number 3 holds only if the phone is gone, as "Asking phones" says: it has replied before and now replies neither in the call nor outside it, or it says 481 after it has started again. One that never replies, or only outside a call, does not count as gone: it may be the phone of a person who cannot speak. For a phone without a sign-in, only the question in the call counts.

**Two ways in without a sign-in,** each with counts of its own.

| | On a local network | Over TLS. Planned, with port 5061 |
|---|---|---|
| What is asked first | One challenge, answered with anything | The same, and the name of a desk phone of the site. A name that is not in the list gets 401 |
| `RUSTERISK_EMERGENCY_WITHOUT_SIGN_IN` is `no` | 401 once the engine has the whole last site. Until then such a call is taken all the same, and the status says that the setting does not hold | 401 |
| While nobody can sign in, see "When nobody can sign in" | Always taken, whatever the setting says | Never taken, because the engine knows no names then. Whatever the setting says, a call to 000 gets 503 once it has answered a challenge, and 401 before. The challenge is one that we sent on this connection, and its answer works once: the same answer again gets 401. It is an answer and nothing else: no leg, no place and no entry. It counts among the 20 dials a second that are taken over TLS without a sign-in, and the log says at most once a minute how many there were |
| One by one they count by | Address | The name that is given. Such a call never counts for the phone that has this name, not in its places, not in its 21 seconds, not in its entries and not in its wait |
| All together at once | 4, and 20 while nobody can sign in | 4, never more |
| Making room, whole entries, the wait of 2 seconds | Counts of their own | Counts of their own |

"All without a sign-in together" means one of these two columns. **Planned, up to the end of this paragraph:** only two rules look at both at once: the 20 in all, and a line that is full of calls to 000. There, one over TLS gives way before one on a local network. A call over TLS without a sign-in never takes the place of a call to 000 that is signed in or on a local network. Over TLS a new call ends an older one only if that one gave the same name, was not signed either, and its phone has sent neither sound nor a report for 10 seconds, see number 3 above.

**A call to 000 cannot be transferred,** and no other call can be transferred to it. The phone hears no, and its call goes on. **Planned: a transfer to 000.** It has no time limit any more. If it fails, the call goes back to the phone that transferred it. It never reaches voicemail.

**The record.** Every attempt of somebody who may call 000 is in it, connected or not, on the disk of the engine and then in the server's copy of the journal: in an entry of its own, or in the `more` of a later one. An entry says when the call was, also if it was written later. For a call that could not be taken, that is when the exchange heard of it, which can be later than the call. The audit record and the page "Activity" show the number that was called, that time and `more`. The audit record keeps the newest 1,000 entries about 000 and besides them the first and the last one of each phone, of all phones together that were not in the database when the entry came, of all calls without a sign-in together, and of those that the server cannot read. What stays goes by the order in which the entries came, and never by a time. In the record is also a call that is refused because `RUSTERISK_EMERGENCY_WITHOUT_SIGN_IN` is `no`, once it has answered a challenge and the sign-in was wrong. **Planned:** over TLS only if it names a desk phone of the site. Writing it never delays the call.

An entry that is not written at once waits in the memory of the engine: at most 10 minutes, and at most 20 if it is from somebody who has not signed in. If the engine breaks down, the journal lacks what was waiting: of each phone the last entry, and how many calls came before it since the one that is written. An ordinary stop writes all of it. After a start the counts go on from what the disk has of the last 24 hours. If it does not answer in time, they begin anew, and what it has is added once it has answered and there is a site.

The 10 minutes and the 24 hours of this table do not slide. They begin with the first call or entry after the last ones are over, so around such an edge there can be twice as many.

| What | How it is written |
|---|---|
| A call, with a line or without, answered or not, whoever ended it | The first 20 calls of a device in 10 minutes whole, and the first 5 of an address without a sign-in. Then one a minute, and after 200 entries in 24 hours one in 10 minutes. After 60 entries in 10 minutes everything only counts, except what has waited for 10 minutes |
| One call | One entry for each line, and one more if it answers, however many rounds there are |
| For whom | A device at its home. All its other addresses together. Each address without a sign-in. All without a sign-in together: 50 in 10 minutes, then the same steps |
| Left out | `more` counts these calls, and `more_tried` those of them that had reached a line. `more_connected` counts each call that was answered and whose entry about that is left out, also if the call has one for its line |
| Always whole. This stands above every other line of this table | The first attempt on each line in 24 hours, and the first without one, at once: of a device at its home, of its other addresses together, and of all without a sign-in together. The last one is written when its minute, or its 10 minutes, are over |
| **Planned:** in the store `Lines` | `LineBegan` and `LineEnded` of a use for 000 are written when its entry is, and not otherwise |
| Tables | Two places for each device of the site. Addresses have a table of their own, with 1,000 places, as many as a site can have phones. If that is full, a new one counts only in the common number. One call at once for each address holds all the same, and so does the protection of its sentence. No counter makes room for another |

**The wait of 2 seconds.** If a caller has ended six calls of their own within a minute, after they had reached a line and before anybody answered, the next one waits for 2 seconds before it goes out.

- It counts for each device at its home, for its other addresses together, for each address without a sign-in, and for all of those together from the 21st in a minute.
- Never counted: a call that a line refused, one that heard the sentence, one that broke. An answered call sets the count back to nothing.
- Always 2 seconds, never more, and never a refusal. The phone gets 180 at once. Only one attempt of a phone waits, and if it dials again, the new one takes over what is left. Once the 2 seconds are over, the next call goes out at once, also if the caller has hung up in the meantime. Only another call that was hung up on a line brings another wait.

**When 000 calls back.** For 24 hours after an attempt that went out on a line, every call to the number that it showed rings the phone that dialled, the extension in `callback` and whatever the number leads to, whatever the hours and also if somebody is `away`. At most 32 phones ring, in this order: the phone that dialled last, the extension in `callback`, the other phones that dialled, the newest first, and then whatever the number leads to. "Dialled" means on the line whose number is called, and by a phone that is signed in. Any other attempt changes nothing in this order. For each line the last 32 phones that dialled there are kept. A phone that stands in the list twice takes one place, and one that is not signed in and cannot be woken takes none. An app that a push can wake is woken, and rings at once as well where it registered last. One that has only not replied to our last question is rung all the same. They ring for up to 2 minutes, and no `then` counts. If none of them can be reached or none has answered by then, `if_unreachable` holds. That call does not ask which numbers the site allows, or a limit set in a hurry could cut off the way back. It goes only to the one number that the owner has set, and is written down. No limit refuses or ends that call. Its minutes are added to those of the line and of the site all the same, because the provider charges them. After that the number goes its normal way. An attempt that never reached a line begins nothing. The journal keeps this over a restart, and such a call comes in even when memory is short.

| | Minutes | The 4 hours | When 000 needs the line |
|---|---|---|---|
| A call to 000, and a leg while it is joined to one | Not counted, never refused, never ended | None | Never ended, except as "Who has a place, and who gives way" says |
| A possible call back | The same | None | Goes last |
| The `if_unreachable` of a possible call back | Counted, never refused, never ended | None | Goes last |
| After somebody has transferred it | A new leg to the outside is an ordinary one, of whoever transferred | Begin with the transfer | The leg from outside still goes last |
| Every other call | Counted | From the answer on | The newest goes first |

**When an office is ready for 000.** The page says so only if a line of this office with a route answers, and nothing is missing on the first one of them: somebody is rung when emergency services call back, and an administrator has tried the line and confirmed that, see "A line that somebody has tried". "Not ready" is only for people and never stops an attempt.

**The app never sends an emergency call here first.** It hands these numbers to the mobile's own dialler, which knows where the caller is.

**As long as a site has no line,** every emergency call is refused, and every web page says so in its first words.

## SIP

The engine speaks SIP over UDP with desk phones and with the providers of lines, and over a WebSocket behind the front with apps and with pages in a browser. **Planned:** over TLS with desk phones on the internet. It understands `REGISTER`, `INVITE`, `ACK`, `CANCEL`, `BYE` and `OPTIONS`, and from phones that are signed in also `REFER`, for transfers. `Allow` and `Supported` name only what works. A method that we do not have gets 405. A request that begins something and requires more than we can do gets 420, except a call to 000. During a call we ignore what a request requires, because the call matters more.

- **Transfer.** A phone sends `REFER` in one of its calls, and has to sign it like a new call. The number is in `Refer-To`, and the other one of its two calls in `Replaces` there. Everything else in that address is ignored, and with more than 1,024 bytes it is not read. The phone hears 202, then one `NOTIFY` with `200 OK` as soon as its part is done, unless it does not want that (`Refer-Sub: false`), and then `BYE`, which waits at most a second for the reply to the `NOTIFY`. Whether anybody answers is not said there. A no is always 403, because some phones take 404 or 481 for the end of the call, and 500 is for a phone that asks too early or gets no decision within 5 seconds. An `INVITE` with `Replaces` is a new call, and `Supported` does not name it. On a line there is no `REFER`: it gets 405.
- **Signing in.** Every `REGISTER` and `INVITE` is challenged, except on a connection that was opened with a ticket: Digest with MD5, because that is what desk phones know, `qop=auth`, and the realm `rusterisk`. A challenge is good for 5 minutes and for the address it was sent to, and an answer works once. In a call to 000, the signature may be for any address of emergency services. An unknown device, a wrong password and the name of a browser look alike. While nobody can sign in, everyone on a local network looks alike, also with the right password: once a challenge is answered, a call that has to be signed gets 503, and a `REGISTER` gets no reply. **Planned:** the same over TLS, see "Emergency calls".
- **Phones that are refused.** The phone hears only that it is refused, or nothing at all. The log says from which address it came and why: a wrong name or password, a signature that is not what we asked for or not for this request, a `Contact` that cannot be used, a message that cannot be used, or a network where no phone may be. There is one line for each of these kinds in 10 seconds at most, and it says how many were left out. A call to 000 that cannot be read has a line of its own, once a minute at most. For a network where no phone may be it is one line in an hour, with the number of packets and of addresses. Of a username, the log has only the first four characters, whether or not the site has such a phone, see "Desk phones over the internet". If it does not have the form of ours, the line also says how long it is, because people type the password into the wrong field.
- **Nothing is remembered** of a UDP sender that has not answered a challenge. It gets one reply, at most twice as large as its request, and only if it is on a local network.
- **Who may change a call.** Later requests must come from the same device, by its address, its connection or a new sign-in. The identifiers of a call prove nothing.
- **Where messages go.** To the address that the phone signed in from, never to one that a message names. The port there is the one that the phone sends from if it asks for that with `rport`, and otherwise the one in its `Via`, or 5060 (RFC 3261, 18.2.2). Some phones listen on another port than they send from. On purpose we leave that rule if `Via` has another address than the one that the packet came from: then a router on the way has changed the address and the port, and only the port that the packet came from leads back through it. On a line, everything goes to the server that was called, or in a call that came in, to where its `INVITE` came from. `Contact` and `Route` are in what we send, as the rules want it, and choose no address. If the name of the line's server gives an address that is missing in `networks`, the page warns until somebody has added it. Names in a message are never looked up.
- **One phone, one place.** A new registration replaces the old one. It lasts as long as the phone asks, from 1 to 5 minutes, and the reply says so in `Contact` and in `Expires`. The phone is kept, and is rung, for 32 seconds longer, because its next request can be late or get lost. Some phones ask for an hour and keep to it, whatever they hear. So a phone that replies to our questions stays for the time that it asked for, up to an hour. One that has not replied, has stopped replying, or came back in time before is held to ours. The log says when a phone did not sign in again in time. For a browser the registration lasts as long as its connection. The address in its `Contact` can have 512 bytes, and with a longer one the phone gets 400. Over UDP, whoever gets the address of a phone that has just been switched off gets its questions and its calls until its registration ends, which can be an hour if it replies to our questions.
- **Asking phones.** Every 30 seconds the engine asks each desk phone with `OPTIONS` whether it is there, not all at the same moment. Any reply will do. A phone that has replied before and says nothing until the next question is not rung until it replies again, signs a request or answers a call. Only a call that may be emergency services calling back rings it all the same. In an ordinary call `calls` still tries it, after all other phones, and `sip` refuses it at once. The log says when a phone is gone and when it is back, at most once an hour for each phone, and how often it happened in between. Some phones never reply to such questions, and others stop replying although they work. A phone that signs a request or answers a call after it was silent counts as one of them until it replies again. They are asked every 5 minutes, are rung as long as they are signed in, and the log says once which ones they are. An app or a browser has a connection instead. **Planned:** the other end of a call is asked in the same way. There, 481 ("no such call") counts as a reply as well, unless the phone has started again since the call began and has left a question without a reply for several seconds in that time. For somebody without a sign-in, 481 alone means that the phone is gone, and so it does for a line in a call to 000. Of a line, only a yes counts as a reply. A phone that does not reply in a call is gone, outside or mute. It is "gone" if it has replied before, and now replies neither in the call nor to the usual question outside it, or if it says 481 after it has started again. Both questions are asked at the same time, and the reply outside counts only if the phone is signed in at the address that the call comes from. A phone that was silent when it was signed out still counts as silent there, until it signs something. It is "outside" if it replies only outside the call, or signs in, at the address that the call comes from. So it can still be reached. Every other one is "mute", such as a phone that has never replied. The call of both goes on, because somebody may be there, so after a power cut an ordinary one can stay up until the longest time for a call is over. In a call to 000 this is decided 4 seconds after the question has gone out, and the question waits for an offer of ours that is under way. There, being outside or mute costs a call its place only when the same phone calls again, and never for the call of somebody else, see "Who has a place, and who gives way".
- **`X-Rusterisk-Call`** has the name of the call, in every `INVITE` to a phone and, once the call has begun, in every reply to an `INVITE` of a phone, except where the engine refuses a change by itself (415, 481, 491 and 500). It never goes to a line. `X-PBX-Call-ID` is something else, see "Waking a mobile phone".

### Desk phones over the internet

**Planned.** A desk phone at home or in another office, and every desk phone if the machine is in a data centre, connects with TLS to TCP 5061, at the name in `RUSTERISK_PHONES_NAME`. At the phone's end, nobody has to open a port or set up a VPN. UDP 5060 stays for local networks only. Phones behind a VPN use it too, if `RUSTERISK_LOCAL_NETS` has their network. Where a rule here differs from one above or from "Limits", this one holds for these phones. Everything counts by connection and by phone, never by address, because a whole office can come from one. Only the home of a phone is an address here as well, see "What a device's home is".

- **TLS 1.2 or 1.3** ends in a front of its own, apart from the one for web pages, with its own user and its own certificate. So a fault or a crowd at the web pages never touches a desk phone. It reads no SIP, and passes the bytes to the engine through `phones.sock`, after the first line that "The front" describes. The phone has to check our certificate. Some makers leave that off, and then somebody on the way can take our place.
- **Being connected proves nothing.** Every `REGISTER` and every `INVITE` that begins a call is challenged. A challenge is good only for the connection that it was sent on. Another name on the same connection has to sign for itself.
- **A sign-in belongs to its connection** and ends with it. It lasts 60 seconds, and is never written to `registrations.json`. Only the home of the phone is. The engine asks each of these phones every 30 seconds, and any reply will do. After two questions without one the phone counts as gone. Every SIP message to the phone goes over that connection and nowhere else, whatever `Via` or `Contact` say. A phone that is removed loses its connections within 5 seconds, except during a call to 000.
- **A call does not end with its connection,** because the sound does not go through the front. The phone connects again and goes on.
- **Who may change a call.** Without a signature, only the connection that its leg is on. On any other one a request gets 401, and the call moves there once the phone of that leg has signed. A reply never moves a call, and no call moves from TLS to UDP.
- **Before a correct signature** every request gets 401, whatever it asks for, and whether or not there is such a phone or such a call, except while nobody can sign in: then a call gets 503 and a `REGISTER` no reply, once it has answered a challenge. Only a call to 000 can go on without one, see the next point. `ACK`, `CANCEL` and replies that belong to nothing get no answer. What cannot be read closes the connection.
- **A call to 000 without a correct signature** is taken if it names a desk phone of the site and has answered one challenge with anything. There is one at a time for each phone, and four in all. These four are apart from those for phones on local networks, so nobody on the internet can take a place from a phone in the office. It never ends a call to 000 that was signed, and ends an earlier one of the same phone only if nothing has come in it for 10 seconds, neither sound nor one of the short reports about it (RTCP) that phones often send also while they are muted. `RUSTERISK_EMERGENCY_WITHOUT_SIGN_IN` switches this off as well. While nobody can sign in, no phone over TLS can call 000, because the engine knows none of their names. Such a call gets 503 once it has answered a challenge, and 401 before, whatever the setting says.
- **The name of a phone is half a secret,** because of the rule above. No log shows it whole, only the extension or its first four characters. This goes by the form of the name and not by the list of the site. So it holds for all desk phones, also for those on a local network, because their names open the same way to 000.
- **A test number** goes over the same connection as a call to 000, has to be signed, and plays a sentence. It needs no line and calls nobody.
- **`Via` names TLS, and `Contact` the name in the certificate:** `RUSTERISK_PHONES_NAME`, port 5061, `transport=tls`. With an address in numbers, a phone that connects again would refuse the certificate.
- **Empty lines** between messages are skipped. Two in a row get one back (RFC 5626, 5.4), because phones find out in this way whether they are still connected.
- **The engine ends a phone by closing its connection.** If it only takes nothing more, the connection goes on until it closes, 10 seconds at most.
- **What the engine says last before it closes a phone reaches the phone only if the kernel takes all of it at once.** The phone then has two seconds for it, see "The front", also if it says something itself in the same moment. Otherwise the connection is reset, and what has not arrived is lost, also of what the engine said before. The kernel takes only so much for a phone, and less while it still holds something for that phone. If a piece still waits when the engine has ended, the connection is reset within a second, and the phone is not told that this was the end. Saying that it sends no more counts as a close. The engine never stops only reading from a phone: if it did, what the phone says would be lost, and the connection would be reset after 10 seconds. A piece that a phone does not take has 10 seconds, and then the front ends the connection.

## Sound

Each packet is passed on when it arrives, and nothing is stored. Only the two kinds of G.711 are exchanged, if the phones have not agreed on the same one, see below. The one exception is a message that someone leaves, see "Voicemail". A lost packet stays a gap with its number, so that the phone can hide it as usual.

| Codec | For |
|---|---|
| G.711, A-law and µ-law | Everyone, and the only one for lines |
| G.722 | Desk phones, the app and browsers, between each other |

**A-law and µ-law are exchanged with a table,** 256 bytes each way, with the values of G.711. For the choice of a codec the two count as one. Every offer of ours to a phone names both, whatever the other phone has answered, and begins with the one that the other phone named first. Some phones answer with one codec only, and G.722 alone fits no line. If two phones have no sound in common, each keeps its own kind.

**Planned,** so that nobody hears silence without a converter:

- **A line is only ever offered G.711,** and never gets a new offer because of the codec, because providers often refuse that.
- **Our own sentences and the music are in the program twice,** in A-law and in G.722. So holding a call needs no new offer.
- **To record somebody or to play their own greeting takes G.711.** If the engine answers itself, its answer says so. If a call comes in by transfer, the phone gets a new offer first, and if it refuses, the call goes back.

An answer names every codec that both phones can do, the one in use first, because each side may send any of them. If a phone has given up one kind of G.711, it hears the other one instead. Anything else that it has given up is not passed on.

Keypad digits follow RFC 4733. The app encrypts its sound (DTLS-SRTP), and its certificate has to match what it said over its connection. Desk phones over UDP do not encrypt, so they belong on a local network, or behind a VPN.

**Planned, with every point of this list:** sound of desk phones over TLS is encrypted with SRTP (RFC 3711), and so are the reports about it. The one exception is a call to 000 from a phone that offers no key. The key is in the SDP (RFC 4568), which TLS protects on its way.

- **One suite:** `AES_CM_128_HMAC_SHA1_80`. We offer `RTP/SAVP`. We also take `RTP/SAVPF`, and `RTP/AVP` with a key, because some phones write it so, and we answer in the same form. If a phone offers sound with a key and without one, we take the one with the key.
- **An ordinary call without a key gets 488.** It is never "encrypted if possible", because nobody would notice when it is not. Only a call to 000 is taken without a key as well. Its sound then goes only to the address of the phone's connection, and is accepted only from there.
- **Our key** is random, and one leg keeps it for its whole life. An offer that names our own key is refused. The sender itself refuses to use the number of a packet twice with one key, because that would give the sound away. No log shows a key.
- **A new key of the phone** can come with each offer. The one before counts until a packet fits the new one, and stays if the offer fails. A key that has ended does not come back.
- **What comes in** is checked in this order: size, header, signature, and whether it has been here before. Nothing changes before the signature has proved correct. A leg with a key never takes a packet without encryption.
- **The format of the packets is our own code, and the ciphers are not.** Tests compare it with the examples in RFC 3711 and with a second implementation.
- **The engine can hear it.** Each phone agrees on keys with us and never with the other phone, and the engine encrypts again for the other side. A line and a phone over UDP get the sound without encryption.

**Sound goes only to an address that has been proven:**

- **Desk phone:** at once to the address that it signed in from. To another one only after sound has come from there, and only on a local network.
- **Planned: desk phone over TLS.** The address in its SDP gets at most 10 packets until one with a correct signature has come from the phone. It gets none if that address is private, on a local network, of this machine, for many machines at once, or not on the internet at all. The first correct one says where the phone is. After that the sound moves only when 5 correct ones in a row have come from a new place, each newer than all before.
- **Trunk:** only to its `networks`, and never to an address of this machine, also if `networks` holds it. The engine asks the system for all of them at its start and once a minute. When we call, at once. When the trunk calls, nothing before its ACK, because a forged call could aim our sound at someone. From the answer on, the engine sends silence and reports of its own whenever nothing has come for the line for a second, also during a hold, because a firewall in front of us lets sound in only from where we have sent some, and because some providers end a call without sound. In a call to 000 we also send to the address that the provider names: the call must not stay silent because a list is incomplete. Never to one that is private, on a local network, of this machine, for many machines at once, or not on the internet at all. The same holds for a possible call back, after its ACK. An answer of a line counts only if it has a codec, a port and an address to which we may send. In a call to 000 any address will do if sound of the line has come already, because then we know where it is. Otherwise the next line has its turn in a call to 000, and any other call ends. If a line moves to an address that does not count, an ordinary call refuses that and stays as it is. A call to 000 goes on with the old place.
- **App and browser.** The addresses that they offer are ignored. We answer only connection checks that are signed with the password of this call, and then check that address ourselves, at once or as soon as we know what the other side has said about itself. Until it answers, it gets our answer and our check, and nothing else: no sound goes there, and no handshake begins from there. Our check goes again up to six times, and a new round of them begins only when the last one is over. However many addresses ask for one call, those that have not answered get five checks a second between them. A check that has come from one address is not taken from another: of the last 1,024, the engine knows where each came from first. An app is told both addresses of ours. A browser is told one: the public one, or the office address if its connection comes from a local network.
- **An address that `networks` lacks.** If the list of a line lacks one address of several, one call in many is cut off, and without a word about it nobody would find out why. So `unlisted` in the status of the line, the entry `LineEnded` and a mail to `RUSTERISK_WARNING_MAIL` say which line and which address. The mail comes once a day for each line and has its last ten addresses, so nobody can cause many by naming many. They do so as well for a call to 000, where the address counts all the same. The page asks people to compare it with what their provider has written, and has no button that adds it, because anybody can have named it.

Sound of a desk phone over UDP is accepted only from its own addresses. The first packet of a round fixes address and port until the next one. The place that the phone named in its SDP can still take over until a second has passed and 50 packets have come from the first one.

## Limits

[`crates/types/src/limits.rs`](../crates/types/src/limits.rs) has every number of calls, signalling and sound, and no file of those three crates repeats one, which a test holds them to. The front has its own, in [`crates/front/src/limits.rs`](../crates/front/src/limits.rs), because it uses no crate that has others behind it. The server, the engine's own files and the sealed sound keep theirs beside the code that uses them.

| What | Limit |
|---|---|
| Legs in all | 200, which is 100 calls between two people. 60 more are only for emergency calls |
| One leg | 512 KB of memory |
| Calls that a device starts | 4 at once, while it is in them, and 2 of them to the outside. Calls that it has transferred do not count among these. At most 4 of those can have a line for which somebody here pays |
| Ringing outside | 2 minutes, but never for 000 or a transfer to it |
| A new call on a line | 1,300 bytes, and for 000 no limit |
| Phones that ring for one call | `min(32, free, max(5, free - 40))`, where `free` is how many of the 200 legs are free. The caller gets 503 only if none is |
| Longest call | 4 hours |
| Call without sound | After 60 seconds, 30 for an app or a page in a browser, and in a call to 000 after 10, the engine asks the phone, and again after the same time as long as it is quiet, also while it is on hold. A phone that sends only reports (RTCP) is not quiet. A line is asked only in a call to 000. An ordinary call ends only if the phone is gone, and goes on if it is outside or mute, see "Asking phones". One that may be emergency services calling back ends only when somebody hangs up. A call to 000 that is connected ends by itself only when both ends could not be reached for 10 minutes, or when neither has sent sound or a report for 4 hours, whatever they reply. An end that is heard is asked nothing. "Who has a place, and who gives way" says when it ends for another one |
| SIP message | 8 KB over UDP, 32 KB from the app, 100 headers, 16 KB of SDP |
| Requests of a device | 20 a second. `BYE` and `CANCEL` are not counted |
| Requests in a call of a line, or of a phone without a sign-in | 20 a second for each call. One more gets 500, and the call goes on. `BYE` and `CANCEL` are not counted |
| Replies on the port of a line to what belongs to no call | 100 a second for each port. A `REGISTER` gets none |
| Offers in one call | 20 waiting |
| New sounds of a leg before the answer | 8. The sound of the answer always counts |
| Failed sign-ins | After 10 in a minute, that device gets one answer in 5 seconds at that address. An emergency call is not held up by this |
| What is left of a call after its end | 4 KB for 32 seconds, and 500 of them for calls for help and 500 for all others. Those in which everything is said go first |
| Sound | 1,500 bytes for a packet, 150 packets a second for a leg |
| Apps and pages connected | 200, of which pages in browsers have 150 together, so that an app that a call wakes gets in whatever another system does with its pages. At most 3 for each. A new connection closes the older ones once it has signed in |
| Tickets of browsers | 5 open ones for a device, where a new one pushes out the oldest, and 500 in all. Each is good for a minute |
| Desk phones over TLS | **Planned.** 3 connections for each phone that have signed and 3 that have not, 300 in all. 100 more that have named no phone yet. If all places are taken, a stranger never gets that of a phone that has signed. A connection has 5 seconds to name a phone, and then 30 to sign. Without a correct signature it is closed after 20 requests. Neither ends it during a call to 000. A message has 8 KB before the first correct signature, and 32 KB after it, and one header has 64 values at most |
| Connections without a valid key | 100 in all, 10 seconds, 8 KB of headers. **Planned:** 10 for an address |
| Number sent to a trunk | 20 digits and a `+` |
| Voicemail | See "Voicemail" |

## Network and settings

| Port | For | From |
|---|---|---|
| UDP 5060, on the office address only | Desk phones | Local networks. Everyone else is dropped unread and shown in the status. Where the public address is translated to the office address, as in most clouds, that list is what protects the port |
| TCP 5061 | **Planned.** Desk phones over TLS, through a front of their own | The internet |
| UDP 5062 to 5081, one for each trunk | Trunks | The `networks` of that trunk |
| UDP 10000 to 10519 | Sound of desk phones and trunks | Local networks and providers. **Planned:** with 5061 also the internet, and from there only encrypted, except in a call to 000 |
| UDP 3478 | Sound of all apps and browsers | The internet |
| TCP 443 | Pages, apps and browsers that call, through the front | The internet |

All ports for sound are opened at the start, so none can be missing for 000. The router of the office forwards two ports to the machine, TCP 443 and UDP 3478. If no app is used outside the office, it forwards only TCP 443, for the certificates: Let's Encrypt checks there that the name is ours. With certificates of one's own, it then forwards none. **Planned:** for desk phones outside it forwards TCP 5061 and UDP 10000 to 10519 as well. On 5061 the router or firewall of an office must never drop anything silently: a refusal tells a phone at once that its connection is dead, and without one it can take minutes to notice. The firewall in front of a machine in a data centre can often only let through or drop. **Planned:** so there 5061 is open to every address, unless those of all phones are fixed. Otherwise a phone whose address changes hears nothing: it can take minutes to notice, and no new connection gets through. Signalling is marked cs3 and sound ef. IPv4 only: the names of the site have no `AAAA` record.

If the office address does not exist yet when the engine starts, it tries again every second.

### Settings of the engine

| Setting | Meaning |
|---|---|
| `RUSTERISK_ADDRESS` | The office address: the one that phones know, written into messages. By default the address of the default route |
| `RUSTERISK_LISTEN` | The address to listen on, if it is not the office address, for example behind Docker's own network |
| `RUSTERISK_LOCAL_NETS` | The networks that desk phones can be on, separated by commas, each `/8` or smaller. By default all private ranges: `10.0.0.0/8`, `172.16.0.0/12` and `192.168.0.0/16`, and none with `RUSTERISK_PLACE=cloud`. The log and the status warn if one of them is a public network, because calls from there cross the internet in the clear, and whoever comes from there counts as a desk phone. IPv4 networks have to be in their usual form, and a list without any lets no desk phone connect. The engine sees only the address that reaches it. If a router, a VPN or a container network puts its own in place of the sender's, everybody behind it counts as one phone on a local network: they share its limits, and may call 000. So UDP 5060 is never forwarded from outside |
| `RUSTERISK_EMERGENCY_WITHOUT_SIGN_IN` | `yes` or `no`. Whether a desk phone on a local network may call emergency services when its sign-in fails. By default `yes`. `no` holds only once the engine has the whole last site, see "Emergency calls". **Planned:** the same for desk phones over TLS, as "Desk phones over the internet" says. While nobody can sign in none of them can, whatever is set here, see "Two ways in without a sign-in" |
| `RUSTERISK_EXTERNAL_ADDRESS` | The public address, which goes into messages to lines. An IPv4 address. A private one is taken as well, because a provider can be reached through a network of its own. Without it, lines are told the office address. If lines outside are told an address that is not one on the internet, the status names them, because their providers may send us no sound. **Planned:** it goes into messages to phones outside as well, and can be a name that is looked up every minute, where the last good answer stays |
| `RUSTERISK_PLACE` | `office`, or `cloud` for a machine in a data centre, where the other machines in its private network are no phones. With `cloud`, only the networks in `RUSTERISK_LOCAL_NETS` are local, and without that list none is. Until phones can connect over 5061, an engine without that list has no desk phones, and the log and the status warn if its site has one. With `cloud`, the log and the status warn if the list holds an address of this machine (the office address, the one in `RUSTERISK_LISTEN` or the one of the default route), because it should name only networks with desk phones in them, such as those behind a VPN. With `office` there is no such warning: a list of the office's own networks always holds this machine. By default `office` |
| `RUSTERISK_MOST_MINUTES_A_DAY`, `RUSTERISK_MOST_OVERSEAS_MINUTES_A_DAY` | Whole numbers: the most minutes to the outside in 24 hours, and how many of them overseas, whatever the site says. See "Limits on calls to the outside". Without the first, the engine makes no call to the outside but those to emergency services, and without the second none overseas. What is not a whole number counts as 0 and does not stop the engine, because without the engine nobody can call 000. The log and the status warn of that, and of a site with lines while the first is missing. A new value counts after a new start of the engine, which ends all calls |
| `RUSTERISK_MACHINE` | Only after a move. Two machines that sign in at a provider with the same line take each other's calls. So the engine keeps the ID of its machine on its disk, and on another machine no line signs in, and the log and the status say so. Once the machine before is off for good, this is set to what `/run/rusterisk/machine` says on the new one. The engine writes that down, and the setting can go. If the ID cannot be known, lines sign in all the same, and the log and the status warn, because otherwise no call would come in. Calls to emergency services go out in any case |
| `RUSTERISK_VOICEMAIL_MB` | Space for all messages, in units of 1,000,000 bytes, from 10. Default 2000. The server gets the same |
| `RUSTERISK_SITE_FILE` | Reads the site from this file and not from the server. For trying things out, and not for a machine with a server. Without it, a new engine has no phones until the server sends a site. If the file is missing or wrong, or its revision is not 1 or more, the engine does not start |
| `RUSTERISK_LOG` | How much is logged, such as `info` or `debug`. With `debug`, the engine also writes down whom people call |

These are for tests only, and an engine in an office has none of them. If one is set, the log and the status name it:

| Setting | Meaning |
|---|---|
| `RUSTERISK_TEST_RING_SECONDS` | How long phones ring, in place of what the site says |
| `RUSTERISK_TEST_MAX_CALL_SECONDS` | The longest call, in whole seconds, in place of 4 hours |
| `RUSTERISK_TEST_SOUND_PORTS` | Other ports for sound |
| `RUSTERISK_TEST_PHONE_PORT` | Another port for desk phones |
| `RUSTERISK_TEST_LINE_PORTS` | Other ports for lines, such as `5072-5091` |
| `RUSTERISK_TEST_SOCKET` | Another place for `engine.sock` |
| `RUSTERISK_TEST_APPS_SOCKET` | Another place for `ws.sock` |
| `RUSTERISK_TEST_APP_SOUND_PORT` | Another port than 3478 for the sound of apps and pages |
| `RUSTERISK_TEST_DATA` | Another folder than `/var/lib/engine` |
| `RUSTERISK_TEST_SENTENCE` | `notes`: as long as there is no recording of the sentence, a desk phone that calls 000 in vain hears notes in its place. Only an engine that is built with the feature `faults` plays them |

The engine's program knows one word. `rusterisk-engine healthcheck` says whether the engine of this container has started well. In the first minute after a start, Docker asks it once a second until it says yes, and otherwise every 30 seconds. It ends with 0 once everything is open and all threads have been running for 10 seconds. Otherwise it says why, and ends with 1. It does not look at the server or at the disk, because calls go on without them. A thread that stands still later is not its work: the watchdog ends the program for that. It looks at process 1, so the engine cannot run with `init: true` or `pid: host`. Any other word ends with 2, and starts nothing.

### Settings of the site

| Setting | Meaning |
|---|---|
| `RUSTERISK_NAME` | The one name of the site, such as `pbx.example`. The server answers only requests for this name, and without it nobody. The front for pages and `rusterisk-certificates` do not start without it. **Planned:** the next two are made from it |
| `RUSTERISK_URL` | The address people use for the web pages, such as `https://pbx.example`. Without it nobody can sign in. Its name has to be `RUSTERISK_NAME`, and it has no port. Otherwise browsers get `421`, and the log says so at the start |
| `RUSTERISK_WS_URL` | The address that the app connects to, such as `wss://pbx.example/ws`. Without it no mobile phone can be paired |
| `RUSTERISK_PHONES_NAME` | **Planned.** The name that desk phones connect to over TLS, such as `phones.pbx.example`. Never the same as `RUSTERISK_NAME`, so that the certificate of one is worth nothing for the other. Without it, port 5061 is not used, and the front for desk phones does not start. Every container gets it |
| `RUSTERISK_TIMEZONE` | The time zone of the site, such as `Australia/Brisbane` |
| `RUSTERISK_EXTERNAL_ADDRESS` | The public address of the site, an IPv4 address. The pages show it to whoever adds a line, because the provider asks for it. Empty if no phone is used outside and no line needs it |
| `RUSTERISK_WARNING_MAIL` | Where warnings go: a change that does not work, a password that somebody else may know, the secret of another system that came from outside its networks, another system that changes or plays unusually much in a day, and that `restored` has run. And once a day, as long as it is so: the server has not worked with the call engine for longer than a minute, it has lost it three times within an hour, calls cannot be recorded, the password of a line cannot be read, the extension that is to be rung when emergency services call back has no phone, a line has not answered for longer than ten minutes, a line does not sign in because this machine may be a copy, somebody else is signed in with the name of a line, a provider uses addresses that are not in the networks of its line, an update has been tried for more than 15 minutes, the folder `/trial` is missing, the data waits for a person, less than 10 % of the disk with the server's data is free, or something is wrong with a certificate, see "The front". The first follows from what the engine says, and is at most five mails a day. Those once a day do not wait in the database, so they also go out when its disk is full. About the call engine one more mail says when it is back, that is once the server has worked with it for 10 minutes without a break. If it goes again before that, it counts as the same outage and brings no new mail. Nor does a new start of the server. That the engine is gone, that phones may work or not, and that it runs without this server are three things, and each has a mail of its own. The best sign of the last minute counts, so the mail that it is gone comes about two minutes after the last sign of it. A warning always goes out. The mail that it is back waits once four mails about the engine have gone out within a day. It goes out when there are fewer again, or once the server has worked with the engine for six hours without a break, and until then the outage is not over. That makes at most eight a day, and about 20 if the engine also works for six hours again and again. A new start of the server counts anew. If one more line does not answer, or the same one again, the next mail comes on the same day, but not within an hour. Minutes that are used up bring a mail each time, see "Limits on calls to the outside". **Planned:** what connections do. Without it, or without `RUSTERISK_SMTP_SERVER`, no warnings are sent, and they are only in the log, which says so at each start. It is a setting of the machine, so that nobody can turn the warnings off on a page |
| `RUSTERISK_START_EMPTY` | `yes` for one start of the server puts its database in the place of the one that the engine knows, also if it has no phones at all. Every phone that only the engine knew is gone then. Without it, the server sends nothing in these cases, and says so. The log reminds of it at each start, because it must not stay. See "Another database than the one that the engine knows" in "After a restore" |
| `RUSTERISK_MOST_MINUTES_A_DAY`, `RUSTERISK_MOST_OVERSEAS_MINUTES_A_DAY` | The highest limits that can be set on a page, for a line, for an extension and for the site. Without the first, or if it is not a whole number above 0, no line can be added and nothing can be raised. If it is lower than what somebody has set before, the engine gets the lower one, and the status says so. **Planned:** the second, for calls overseas. Without it, it is 0. The engine gets both as well and never allows more, see "Settings of the engine" |
| `RUSTERISK_CALLS_DAYS` | **Planned.** How long the history is kept, from 30 to 1,100. Default 400 |

The server does not stop when one of its settings is not valid. It logs the reason, carries on as if the setting were not there, and names it in `ignored_settings` of the status and on the web pages.

For development, `RUSTERISK_DEV_LISTEN` takes connections over TCP in place of `web.sock`, for example at `127.0.0.1:8080`, without the line of the front, together with `RUSTERISK_NAME=localhost`. It can only be an address of this machine. With another one the server does not start. `RUSTERISK_URL` can have a port then. Such a server needs neither the folder `/trial` nor the ID of the machine, and says at each start that it notices no trial of an update and no older copy of the data. If they are there, they count as always.

### Commands of the server

For a person on the machine, and for the scripts of an update. They run in the container of the server, for example `docker compose exec server rusterisk-server calls`. Each ends with 0 when it is content, and says on the screen what is wrong when it is not.

| `rusterisk-server` and | |
|---|---|
| `healthcheck` | Asks the server for `GET /healthz`, and waits at most 3 seconds. Docker does that every 30 seconds, and once a second after a start. **A start can take 3 minutes** before the container counts as unhealthy, because the server brings its database up to date before it answers. An update waits as long |
| `calls` | Says whether calls are up, and when the last call to 000 was. For that it waits up to 30 seconds until the engine uses the site of this server, and then asks the engine how it is. It ends with 0 if the engine has that site and no call to 000 is up, and with 9 if one is up. If the engine does not have that site, it ends with 10 while a call to 000 is up, and with 11 if none is. It ends with 1 if nobody knows, because the engine is gone or does not say how it is within 3 seconds, or because the server does not answer. An answer that is older than the question counts only if it names a call to 000, and then the command says how old it is. So 0 and 11 always say how it is now. If the server itself needs more than 3 seconds for an answer, the command asks it again, for up to 30 seconds. While it waits, the server looks for an engine that is gone once a second. It gives up when the engine has been gone for 30 seconds and did not come back within another 5, and otherwise after a minute. Its last questions can take 10 seconds more. When the last call to 000 was, nobody knows while the server cannot save what the engine has written down, or if the entry that came last has a time that is still to come |
| `check-database` and a name | For a new release, before it takes the place of the old one. The name is that of a copy in `/data`, without a path. Brings that copy up to date, reads all of it, and touches no other data. Whoever asks deletes the copy afterwards. It fails if the copy is damaged, if a newer release has changed it, or if something in it is not right that cannot be left out for the engine, such as an office. It also fails if the server would not count as healthy, or its pages would stay shut: without a valid `RUSTERISK_NAME`, with `RUSTERISK_DEV_LISTEN`, or without a place for `web.sock`, the folder `/trial` or the folder `/run/rusterisk`. Other rows that are not right, so that the engine is not told them as they are, are no reason to fail. It names them. **It ends and fails if the data is not up to date after 2 minutes,** because an update would not wait for that. A release that needs longer says in its notes what to do |
| `snapshot` | Writes a whole copy of the database to `/data/snapshot/rusterisk.db`, with mode 0600, and prints that path. The server can go on meanwhile, but nobody can change anything until it is done. A copy from before stays until the new one is whole and on the disk. Only one is made at a time, and a second `snapshot` refuses until then. Copying the file itself could take half of a change along |
| `restored` and the name of an account | See "After a restore" |
| `reset-account` and a name | See "Lost authenticator or password" in "Signing in" |

`healthcheck` and `calls` come to the server through `web.sock` as its own user, which gets `GET /healthz` and `GET /calls` and nothing else. They work whatever the name of the site is, but `healthcheck` fails without one. The others use the database beside the server.

### The front

`rusterisk-front` ends TLS and passes each connection to a Unix socket, `phones.sock` or `web.sock`, after one line that says who the client is. It reads no SIP, and of HTTP only the head of the one request with which an app or a page asks to be a phone. For pages there is TLS 1.3 only. If the engine or the server is away, a new client waits up to 5 seconds for it. On the port for pages that time begins when the client has said what it wants. **Planned:** no installation runs one yet.

**Places.** When all are taken, a new connection gets one from the address that holds the most. On 5061 only a connection whose handshake has not ended gives way: after it, the engine decides who stays. The same holds on the port for pages for an app or a page that the engine has let in as a phone: it still counts among the places, and it gives way to nobody. When the engine ends such a connection, the front ends it at once and does not wait for the client, so that it has its place here for no longer than it has one in the engine. If only such phones are left, a new connection is closed at once. Each address has only so many handshakes in store, and what comes beyond that is closed. A connection on which no byte passes either way for a minute is closed, for desk phones after two.

**Certificates** are files, one for each name: `current.pem` with the key and its chain, `previous.pem` with the one before, and for desk phones `roots.pem` with the roots that they know. For pages there is also `proof.pem`, while an authority asks whether a name is ours: it counts for an hour, for either name, and only on 443. A front looks at them once a second. It takes a new one without a restart, and only if its key fits, its name is right and it has not ended, for desk phones also only if it leads to one of those roots. Otherwise the one in use stays. Only a front that has just started and finds none that is right takes what it can get, also one that has ended: some phones do not check, and may have to call 000. What is wrong with its certificate, when that ends, and how often desk phones have refused it, a front writes into its file `problem`.

**`rusterisk-certificates`** orders the certificate for pages. It looks at the files every 10 minutes, or sooner if something is due. It renews after a third of the certificate's life, and after a failure it tries again after 1, 10 and 100 minutes and then once a day. After a success it makes no other order for a day. It never writes a certificate that the front would refuse, and it keeps the one before only if that is still good. What it has ordered for another name holds up nothing, so nobody waits after correcting a name. Of its account with Let's Encrypt it keeps only the key, `account.pem` in `/certificates`. Whoever installs it agrees to the terms of Let's Encrypt, and whoever moves `current.pem` away gets a new certificate at the next look, at most one a day. **Planned:** it orders the one for desk phones too, and after one that desk phones would refuse, it waits for a day at once. A mail says when one is refused or about to end, or when no order has worked for a day.

**Its health check** finishes a handshake from 127.0.0.1, and says yes once the front has run for 10 seconds. Nothing that comes from there is ever passed on. So a front never runs on the host's network, and nothing stands before it in its own container.

**How a connection ends.** In an ordinary end, the kernel has taken everything that was for the client, and the client is told that this is the end. It then has two seconds to take it. At most 64 connections have that at a time, and for one more the address with the most gives up its oldest. What the server says last has up to 10 seconds to get as far as the kernel. For the engine see "Desk phones over the internet". Every other end is a reset, and what has not arrived is lost. After its two seconds an ordinary one is reset too, if the client has not closed the connection by then.

A restart of a front resets its connections. **Planned:** Docker starts one that has ended again, and later each time if it ends within 10 seconds, up to a minute.

**The first line** of each connection that it passes on says who the client is: `1 192.0.2.1 50000 1.3` and a line feed. That is the version of this form, an IPv4 address, a port and the version of TLS, `1.2` or `1.3`, in ASCII and in at most 64 bytes with the line feed. After it comes only what the client sends. `crates/preface` writes and reads it, and there is one way to write each line. The engine and the server believe it only from the user of the front, the server also from its own health check, and only for limits, for records and to show it. There is one thing more: the sound of a call to 000 without a key goes to that address, see "Sound". An address in it is never a local one, chooses no office and proves nobody.

**Apps and pages that want to be phones** come to the port for pages and ask for `/ws`. The front looks at the first piece that a client sends there. If it begins with `GET /ws` and a space or a `?`, the front reads the head of that request, at most 8 KB of it and within 5 seconds, and nothing may come behind it. What is not how an app or a page asks gets `400`. A request that shows neither a key nor a ticket, or both, gets `401`, and a ticket without exactly one `Origin` gets `403`. The engine hears of none of these. For every other request the front connects to `ws.sock` and writes one line, `1 192.0.2.1 50000 1.3 app` and the key, or `1 192.0.2.1 50000 1.3 browser` with the `Origin` and the ticket. The engine answers `ok`, `401`, `403`, `429` or `503` and a line feed, and only after `ok` does the client get `101`. From then on the front passes bytes on both ways, as for everybody. Every other answer goes to the client as that status, with `Connection: close`. An engine that is away, that says nothing for 5 seconds or that says something else counts as `503`, with `Retry-After: 5`. Such a connection ends in the log with `turned_away`, or with `engine_away` when the engine could not be asked. Neither a key nor a ticket is ever in the log.

Every other client on that port is for the server, also one whose first piece is too short to tell, and nothing is taken from it. The server is connected once a client has said something. So apps and pages are phones while the server is away, and a client that says nothing holds no connection to the server.

**What it says about its certificate** is in a file with the name `problem`, which it writes and the server reads. It is in memory, in one volume for each front. The server has them read only, at `/problem/web` and `/problem/phones`. The server reads it every 15 seconds like something from a stranger: at most 4 KB, never through a link, and without trust in any number. If it cannot be read, the log says so once a day. A missing file is no problem, because a front that never ran has written none. If `/problem/web` itself is missing, the compose file lacks the line for it, and the log says so at each start. Mails go to `RUSTERISK_WARNING_MAIL`, each at most once a day:

- There is no certificate that the front could use, or it refuses the newest one.
- The certificate in use ends within 14 days, or has ended. This is for every certificate, whoever made it.
- Desk phones may refuse the certificate. Any stranger can make it look like that, so there is a mail only if a desk phone that was signed in with encryption has gone at that time or before, and has been gone for between 5 minutes and a day. After a restart of the whole machine the server does not know which phones were there, so this mail does not come then.

**How the orders for certificates go** is in the file `state.json`, alone in the folder `certificates-state`. `rusterisk-certificates` writes it, and so far only the part `web` says anything. **Planned:** the server reads it for the status and for its mails. It is JSON, at most 4 KB:

```json
{
  "form": 1,
  "phones": {
    "name": "phones.pbx.example",
    "tries": 2,
    "trying_since": "2026-12-25T01:00:00Z",
    "next_at": "2026-12-26T01:01:09Z",
    "chain_refused": "2026-12-25T01:01:09Z"
  },
  "web": {
    "name": "pbx.example",
    "tries": 0,
    "trying_since": null,
    "next_at": "2026-12-26T01:00:00Z",
    "chain_refused": null
  }
}
```

- **Each of the two certificates has its own part.** `name` is the name of the last order, and everything beside it holds only for that name. `tries` says how many orders in a row have brought no certificate that is in use, with the one that is on its way. `trying_since` is when the first of them was made, and the next one comes at `next_at` or later. `chain_refused` is when the last certificate came that desk phones would refuse. After a success only `name` and `next_at` say anything.
- **A try is saved before the order is made.** If it cannot be saved, there is no order. An authority gives out only a few certificates a week for one name, and so neither a restart nor a full disk uses them up.
- **Whoever reads it** passes over words that it does not know, and a word that is missing says nothing. The server opens it like `problem`: never through a link, and without trust in any time. A missing file is no problem and is never shown as one, because a person can bring the certificates as well.
- **`form` is the number of this form.** It goes up only if a word that is there already gets another meaning. A program that does not know the number takes nothing from the file, just as if it could not read it. The server says so in its log once a day. The certificate program begins anew, as if it had never made an order.
- **There is no secret in it and no address of the account,** because the server reads it as another user. The key of the account stays in `certificates`.

## The app and the engine

- **It shows its key first.** The app sends its connection key in the `Authorization` header when it opens the WebSocket. Without a valid one it gets 401, and no SIP is read. The connection can then sign in only as the device of that key.
- **503 never signs an app out and never makes it forget its token.** It comes from the server while an update is being tried, while the data waits, or while the database is held, and says nothing about the app. The app tries again after `Retry-After`.
- **Nor does a 429.** The app has asked too often, or somebody else at the same address has. It tries again after `Retry-After`, or after a minute if there is none.
- **A 401 is no reason to forget the key.** An engine with an older site would otherwise force everyone to pair again. The key does not stop a stolen phone. Removing the phone does.
- **After every change of network** the app connects again, registers, and restarts ICE with a new offer for the call that it is in. Without that, sound comes back only after seconds.

## Calls in the browser

**Tried in Chrome on one machine, and in no other browser yet.** What exists: administrators say who can call with a page and where pages are from, the server of another system gets tickets, the front passes such a page on, the engine lets it in with a ticket and carries its calls and its sound, and `browser/` has the script for the page. The engine is tried with a made-up page in its tests, and the script with a made-up browser and engine in its own. In the job "A phone in a real browser", two pages in Chrome check their sound and call each other through the real server, front and engine, each hears the other, and one gives its call to a third page. Firefox, Safari, a real headset and a network with a router between the browser and the engine are still to be tried.

A page of another system can be a phone of an extension. It holds no password: each of its connections is opened with a ticket.

1. The page asks its own server for a ticket, with its own way of signing in.
2. That server asks ours with `POST .../browser/tickets`. Ours makes 256 random bits, sends their hash to the engine with `Ticket`, and answers only after the engine's `Done`.
3. The page opens `new WebSocket(ws_url, ["sip", "rusterisk.ticket." + ticket])`. The ticket has 43 characters, in base64url.
4. Before any SIP is read, the engine wants exactly one `Origin` that is in the site, or it answers 403. Then it wants exactly one ticket that it knows, that is not older than a minute and that nobody has used, and no connection key beside it, or it answers 401.
5. The connection now is that device, also before its first `REGISTER`. Nothing on it is challenged. An `Authorization` header is ignored, and any other name in `From` than the `device` of the ticket gets 403.

- **Each new connection needs a new ticket,** so each one asks the other system again whether this person may still call. After 12 hours the engine closes a connection as soon as no call is up. A restart of the engine forgets all tickets.
- **The addresses of pages** protect people from foreign pages. They do not replace the ticket, because a program can send any `Origin`.
- **The connection counts as the registration,** because timers of a page in the background are slow. The engine sends a ping every 30 seconds, and two without an answer close the connection. A page cannot see those pings, and a browser can show a connection as open for minutes after a sleep or a change of network. So the page asks with `OPTIONS` every 25 seconds, and when the person looks at it again, and opens a new connection when no reply comes within 5 seconds. `REGISTER` says whether the person wants to be rung.
- **One browser for each extension.** The newest one is the phone, and the older one is closed with code 4001 and does not come back by itself. If it is in a call, it stays until that call ends.
- **A page that is closed or loaded again ends its call.** It says goodbye with code 4000. Without that, a call ends after 30 seconds without a connection and without sound. A call that the person ends while the page has no connection is ended on the page's next connection, which the page tries for a minute.
- **`*99` checks the sound** before the page says that it wants to be rung. The engine answers it, plays a tone, and leaves it out of the journal. The page hangs up as soon as its sound has a way, and nobody hears the tone. If the engine has answered and no sound has a way within 10 seconds, the network blocks UDP: the page does not sign in, so that callers reach another phone. An engine that does not answer the check tells the page nothing. Then the first call shows it: one that is answered and has no sound after 10 seconds is ended by the page, which then says that it does not want to be rung. Once sound has got through on a network, a call without sound ends alone.
- **A page cannot call 000.** It says so and sends nothing. The engine refuses it as well, with 503, and writes it down.
- **Why a call was refused** is in `X-Rusterisk-Why`: `limit` for a limit that is reached, `not_open` for a kind of number or a country that is closed.

`browser/` has the script for such a page, under the licence of this repository. The other system serves it itself.

```ts
createPhone(options: {
  ticket: () => Promise<Ticket>;        // asks the page's own server, before every connection
  ringtone?: string;
}): Phone

interface Phone {
  start(): Promise<void>;               // microphone and sign in. Also brings it back after stop()
  stop(): void;                         // away
  readonly state: PhoneState;           // off, connecting, ready, away, elsewhere, no_microphone,
                                        // network_blocked, refused; needs_click; and the calls
  onChange(listener: (state: PhoneState) => void): () => void;
  call(number: string): { type: 'call', id: string } | { type: 'emergency' };
  answer(id: string): void;             hangUp(id: string): void;
  mute(id: string, on: boolean): void;  hold(id: string, on: boolean): Promise<void>;
  keypad(id: string, digits: string): void;
  transfer(id: string, to: string): Promise<void>;       // without asking first
  transferTo(id: string, other: string): Promise<void>;  // joins two calls
  devices(): Promise<AudioDevices>;     // headset for talking, another speaker for ringing
  use(devices: Partial<ChosenDevices>): Promise<void>;
  readonly chosen: Partial<ChosenDevices>;  // those of use() that are still the chosen ones
}
```

`id` belongs to the page and is there at once. Each call also has `record`, its name in events and in the history, as soon as the engine has said it.

A script that gets into the page of the other system gets tickets as that person, and nothing here can tell the difference. So the phone belongs in a window and an origin of its own, without foreign scripts and with a strict content security policy, and the route for its tickets refuses requests from other pages.

## Other systems

Another system is a platform with users of its own, whose server talks to our API. Its pages talk only to the engine, with a ticket. No page of it ever holds a password or a secret of ours, and no call waits for it. **Planned:** events, the history, `reference`, and whatever else below says so.

### Connections

A connection is what an administrator sets up for another system: a name, rights, a range of extension numbers, the networks that its requests come from, and a secret. The server of the other system sends the secret as `Authorization: Bearer`. A secret begins with `rsk_` and has 256 random bits behind that. It is shown once, and the server keeps only its hash. A request with a secret and a session cookie gets `400 secret_and_cookie`, and there are no CORS headers, because the API is not for pages. A secret that nobody has gets `401` and a note in the audit record, and so does a right one that comes from another network than its connection names.

| Right | May |
|---|---|
| `people` | List and add its extensions, let them call in a browser, get tickets for their pages, and give one of them to a new person. **Planned:** rename and remove them, pair apps |
| `calls` | **Planned:** read calls, events, the history, and how lines and numbers are. Today it opens nothing |
| `messages` | Only together with `people`, and only for a connection that names its networks, none of which is everybody (`/0`). Its server lists, fetches, marks and deletes the voicemail of its extensions, so that its people hear it there, see "Messages for its people". **Planned:** the apps that it brings in hear it too |

- **It acts only on its own extensions:** those that it has made, in its range, and those that an administrator has handed to it. No other extension is there for it: `404`. One that it makes has no phone, and calls nobody outside until an administrator gives it minutes, whether the office had a line by then or not. **Planned:** with `calls` it reads the calls of its extensions from that day on.
- **It never reaches** accounts, connections, lines, numbers, offices, routes for 000, limits, addresses of pages, the settings of voicemail, the ways to messages that administrators, apps and links have, or the audit record: a secret gets `401` there, and `403 invalid_link` where the key of a link is asked for. No answer has a password of a phone. There is no right to dial.
- **Nothing that it does needs a confirmation.** An administrator has confirmed the connection with the password and a code, and each extension that it was handed.
- **Limits:** 20 connections, each with 5 networks at most. Each can send 5 requests at once and 600 in a minute, and gets 100 tickets in a minute. What it asks about messages is counted apart, 5 at once and 300 in a minute, so that people who listen never cost a colleague a ticket; and it is sent 10 recordings at once. It brings 20 new persons in 24 hours, counted from the start of the server. One more gets `429` with `Retry-After`. Their requests have 16 places of their own, so administrators never wait for them. **Planned:** 2 changes a second, 50 pairing codes a day, 20 times `DELETE` a day, and 100 open tickets.
- **What leaves a record:** each change, with the kind `connection` and its name, and its right secret from outside its networks, see "Audit record". Past 2,000 changes of a connection within 24 hours or 5,000 within seven days, and past as many messages that it has played, marked or deleted, a line goes into the log and a mail to `RUSTERISK_WARNING_MAIL`, at most once a day for each of the two and each connection, because the record keeps only the newest entries of other systems. This count begins anew when the server starts. **Planned:** each export, once a day how much it has read, and tickets in a list of their own with the newest 10,000. A mail to `RUSTERISK_WARNING_MAIL`, at most one an hour, when it pairs a phone, uses `new-person` or `DELETE`, comes from a new network, or reaches a limit of the day.

| | Secret | Browsers of its extensions | Its extensions |
|---|---|---|---|
| New secret | The old one works for 24 more hours | Stay | Stay its own |
| New secret, `stolen` | The old one ends at once | Each gets a new device ID and needs a new ticket | Stay its own |
| Taken back | Gone | Removed | Belong to nobody |
| One extension taken from it | Works for the others | Removed | This one belongs to nobody |
| Data restored from a copy | Gone, until an administrator makes a new one | Removed | Stay its own |
| **Planned:** an end date | Stops. A new date starts it again | Removed | Stay its own |

A browser that is removed goes from the site, so the engine closes its connection and ends its calls within 5 seconds. The engine knows nothing of connections. **Planned:** pairing codes of a connection, which end where its browsers are removed.

**A number goes to somebody else** with `POST /api/v1/extensions/{number}/new-person` and a name, which a connection sends for its own extensions as an administrator does for any. Whatever was the person's before goes, see "A new person" under "Voicemail": messages, the mail address, apps, pairing codes, and the page in a browser. So the other system lets the new person call with `PUT .../browser` afterwards, on purpose, and until then there is neither a ticket nor a message for that number. The extension stays the connection's own.

### Messages for its people

The server of the other system fetches the messages of one of its extensions, and its own page plays them from there. No page talks to this API, and nothing is new for pages.

There are four routes under `/api/v1/extensions/{number}/voicemail/messages`, and the table of the API has them with their answers: the list, and for one message its `audio`, `heard` with `PUT`, and `DELETE`.

- **Only a connection** with `people` and `messages` gets in. Without `messages`: `403 no_right`. A session, the token of a phone or the token of the first hour: `401`. A secret together with the cookie of a session: `400 secret_and_cookie`.
- **Only its own extensions,** and only where the person may call with a page: whoever may get a ticket may listen, and nobody else. An extension that is not its own or not there: `404 not_found`, the same answer word for word. Its own without a page in a browser: `409 no_browser`.
- **The number is part of every address** so that the other system asks for "this message of this person". A message of another of its extensions is `404 message_not_found` under this number, and so is one that is gone.
- **`GET /api/v1/extensions` says `new_messages`** to such a connection for each extension that has a page in a browser, so that it need not ask for each of its people. Nobody else gets that field. That request is counted with the tickets and not with the messages, so the other system asks it for all its people at once and keeps the answer for a while.
- **In the audit record** each of these stands with the kind `connection` and its name: `play_voicemail` once in ten minutes for each message and each address that asks, `mark_voicemail`, `delete_voicemail`. A recording that cannot be written down is not sent. The record does not know which person of the other system listened: that system keeps its own.
- **Never kept:** every answer says `Cache-Control: no-store`.
- A recording that is being sent goes to its end, also when the extension is taken back or the message deleted meanwhile. Each new request is checked again.
- **`messages` is given when the connection is made,** which an administrator confirms, and cannot be added later. An extension that is handed over comes with the messages that are there. The entry and the mail about the hand-over say so, and so does a mail to the address of that extension, if it has a confirmed one.
- `RUSTERISK_ADMINS_PLAY_VOICEMAIL` is about the pages of administrators. It is no wall against an administrator who can confirm changes: such a person can pair a phone of their own with an extension, or hand it to a connection that has `messages`. Both leave entries that name them.

### People

**Planned,** all of this part, beyond what "Connections" says of `new-person` today.

- **When somebody leaves,** one request is enough: `new-person`, for which a name is optional then. It takes away the browser, tickets, apps, pairing codes, messages, greetings, the mail address and the `reference`. Desk phones stay, so take away or reset one that the person has at home.
- **`reference`** is up to 64 characters of the other system for an extension, such as the ID of its user. Events and the history keep it as it was at the time of the call. The history is looked up by it, because numbers are given to new people.
- `new-person` and `DELETE` answer with `still_diverted`: the outside numbers that lead to this extension and have an `if_unreachable`. That may be the private mobile of the person who has left.
- `"applied":false` means that the engine does not have the change yet. The other system has to show that.
- Once a day the other system compares `GET /api/v1/extensions` with its own users. The header `Rusterisk-Series` of the answer changes when our data was restored from an older copy. Then it compares at once.

### Events

**Planned,** all of this part.

`GET /api/v1/events` waits up to 25 seconds for something new, and gives 100 at a time. They come from the journal, so nothing is lost while the server is away.

```json
{"events":[{"at":"2027-01-31T09:30:00.120Z","kind":"call.answered",
  "call":{"id":"5f0c6d1e2b3a49788796a5b4c3d2e1f0","way":"in","outside":"+61733334444","ours":"+61755551234"},
  "extension":"201","reference":"user-81"}],
 "next":"9c41d2.4712"}
```

- **Kinds:** `call.began`, `call.rings`, `call.answered`, `call.ended`, `line.state`, `limit.reached`, and `events.lost` when the engine had to drop entries. `call.rings` says whose phones are called, and not whether one of them does ring.
- **The cursor** is a text to give back unchanged. `409 events_went_back`: our data was restored from an older copy, and the answer has the cursor to go on with. `410 events_gone`: it is older than what we keep. `503 data_waits`: see "After a restore". So whoever asks cannot miss anything without being told.
- Only calls with the outside are told. Calls between extensions and calls to 000 are told if an administrator has chosen it.
- `outside` is null when the caller hid it, and anybody can fake it. It can help to find a customer, and must never let anyone in.
- They are kept for 30 days, and at most 100,000 of them.

### History

**Planned,** all of this part.

It is there to check the bill of a provider, and there are no prices in it. One call can use a line more than once, such as one that is passed on to a mobile. So the unit is one use of a line, as on the bill.

| Field | |
|---|---|
| `line`, `way` | Which one, `in` or `out` |
| `outside`, `ours` | The number outside, and our number that was called or shown |
| `began_at`, `answered_at`, `ended_at` | UTC in the API, and also the time of the site in the export |
| `seconds` | From the answer to the end, rounded up. 0 if nobody answered. What counts for a limit is another number |
| `extension`, `reference` | Whose call it is. Out: who dialled, or who has transferred. In: who answered first. Null for a call that `if_unreachable` has made |
| `emergency`, `why`, `call` | `call` is the name of the call that it was part of |

- `GET /api/v1/calls` gives whole calls in the order in which they ended, each with who talked from when to when (`parts`) and its uses of lines.
- If the engine was cut off during a call, its end is not known. `seconds` is null and `why` is `cut_off`.
- **Two kinds of "no room":** the engine had no place for one more call, or this phone had as many calls as it may have. The phone gets 503 for both, but `why` says which one it was, and so does the page.
- In the export, a cell that a spreadsheet would run gets a `'` in front, and numbers are written without the `+`.
- It is kept for `RUSTERISK_CALLS_DAYS`, and at most 1,000,000 uses of lines.

## Waking a mobile phone

A phone in a pocket has no open connection, so it has to be woken before it can ring.

1. Someone calls an extension. Its desk phones ring at once.
2. If the extension has an app that a push can wake, the engine sends `Ring` with a new call ID and the ID of the extension. All phones of the extension get the same ID, and within a group each extension gets its own.
3. The server sends a push to every mobile phone of that extension that has a push token. It contains only `call_id`: at the top level for Apple, and inside `data` for Google. The Google message is data-only and high priority.
4. The app shows the system call screen, connects and registers.
5. The engine rings it with an INVITE that carries the same ID in `X-PBX-Call-ID`.
6. When the ringing ends, the engine sends `RingOver` with `answered`.

**Which registration counts.** For the first two thirds of the ringing time, and for 10 seconds at most, an app rings only where it registers after the ringing has begun, because a suspended phone can look connected. After that it rings where it registered last. If the server is gone, no push can come, and the app rings where it registered last as soon as the engine knows that, which is after 5 seconds at most. A call that begins then waits for no app.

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

The two files are paths inside the container. A key itself never goes into a variable, because anyone who can look at the container can read those. Mount each file as a secret of the server's container, which is read-only. With Docker Compose, for a service `server`:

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

The compose file for an installation has these lines already, and the files are there and empty until they are used. The settings are then `RUSTERISK_APNS_KEY_FILE=/run/secrets/apns-key` and `RUSTERISK_FCM_KEY_FILE=/run/secrets/fcm-key`. On the host, the files belong to user 10001 with mode 0400, because that is who reads them in the container. They must be regular files. Anything else is refused, and so is one that cannot be read within 5 seconds, so that a drive that does not answer cannot hold up the start.

- A missing or wrong push setting is reported in the log and in `GET /api/v1/status`, as `"push":{"apns","fcm"}` with `ready`, `not_configured` or `failing`. It never stops the server. The GUI says so when something is `failing`, and when a phone is paired that nothing can wake. The keys are read at the start. The server then asks Google whether it accepts the key. With Apple, only the first push shows that. `failing` is about every phone. When Apple or Google refuses only one, for example because its token belongs to another app, that is in the log and not in the status.
- A push is worth sending only while the phone could still answer, so it expires 20 seconds after the call began, which leaves the phone 10 seconds to ring, and is tried again at most once. When there is no answer, the second attempt starts 6 seconds after the first with Apple, and 10 with Google, on a new connection.
- When Apple or Google says that a token is no longer valid, the server forgets it, unless the phone has sent a new one since.
- Keys, tokens and call IDs are never logged.
- A phone gets at most 10 pushes a minute, so that repeated calls cannot flood it. Desk phones still ring.
- **Planned:** a phone also says with `app` which app it is. If the server has no keys for that one, it gets `409 other_app`, and the pages say that nothing can wake this phone.
- For pushes, the server connects only to Apple's and Google's fixed addresses, over TLS. It never follows a redirect. The only other address that it connects to is the mail server in its settings.

**Pairing QR code:** `<server URL>/pair#code=<code>`. The code is after the `#`, so it is never sent in a web request or written to a log. `ws_url` must be a `wss://` address that phones can reach.

**Planned: pairing without a QR code.** The server of another system gets a code with its right `people` and hands it to its own app, where the user is signed in already. The address of our server is part of that app or comes from its own server, never from a message or a link.

**Feature codes** must never be `*` or `#` followed by an emergency number, such as `*112`.

## Voicemail

The engine takes messages, and is the only one that writes or deletes them. People listen to them in the app, on the web pages, from a mail, and in another system that an administrator has let fetch them, see "Messages for its people". The server reads the files and asks for changes by the ID of a message. Whatever is wrong with voicemail or mail never stops a call.

**An emergency call never reaches voicemail,** not even when it was transferred and comes back.

### Taking a message

- A message is taken only when the way of the call leads to the messages of an extension that takes them, see "When nobody takes a call". That is so for a number that leads straight to them, and for each extension that takes messages, unless its calls go on to somebody else when nobody takes them. Every new extension takes messages until somebody switches that off.
- The engine first asks its thread for recordings whether there is room, and only then takes the call. So nobody pays for a call that no message can come from. If that says no, or nothing within 2 seconds, the call ends as it would without voicemail.
- Whoever calls hears a tone as soon as our answer has reached them, and what they say from its end on is kept. **Planned:** before it a greeting of our own, or the one of the person.
- The message ends when the caller hangs up or presses `#`, after 3 minutes, or after a minute without any sound arriving, 30 seconds from an app or a page. One under 2 seconds is not kept, because then somebody has hung up at the tone.
- For the record nobody has answered such a call: it has no `Answered`, and its `Ended` says why nobody took it.
- If the engine is stopped while somebody speaks, what was said so far is kept as a message.
- The caller can press only `#`, which ends the message. There is no way from here to any other number.
- What a caller sends as a name is thrown away. Of the number, at most 20 digits and a `+` are kept.

| Limit | |
|---|---|
| Length of a message | 3 minutes |
| Messages in a mailbox | 50 new and 50 heard |
| One caller | 10 messages an hour, and at most half of a mailbox. All callers without a number count as one caller of each mailbox, so what they leave at one closes no other to them |
| At the same time | 2 for a mailbox, 2 from a caller, 20 in all. Callers without a number are one caller of each mailbox, so for them the mailbox's 2 is what counts |
| Space | 2 GB in all, but a mailbox under 20 MB may go beyond that. 1 GB of the disk always stays free |

A full disk stops voicemail and never a call.

### Files

```
/voicemail/<extension>/<message>.wav    16 bit, 8 kHz
/voicemail/<extension>/<message>.json   left_at, seconds, number, device, heard
```

`<extension>` is the ID and not the number. **Planned:** `greeting.wav` beside the messages, for a greeting of the person's own.

The folder belongs to the engine and to the group of the server. The engine makes folders in it with mode 0750 and files with 0640, and the bit for the group on `/voicemail` itself hands that group on. So the server can read everything in it and change nothing. If the folder is missing, or cannot be used, there are no messages, and calls go on. The engine looks for the folder again once a minute, so one that comes late is used without a new start.

A recording grows as `<message>.part`. At the end it is saved and renamed, then the `.json` is written, and only then does the message exist. Parts that are left over from a crash are deleted.

The server asks for a change with `MarkHeard`, `DeleteMessage` or `EraseMessages`, one after the other. The engine confirms each with `Done` when it is on the disk, or says why not. After 10 seconds without a reply, or after a no, the server asks again later, until it is done. To ask twice does no harm: a message that is gone stays gone, and that counts as done. That a message was left is in the journal, but only as a hint to look at the folder now. The server also looks once an hour. A mail goes out once for each message.

**Planned: prompts** are recordings of our own, and `prompts/` names the speaker, the date and the licence of each. A program that is released has no others. Today there is no recording in the program: the music for whoever waits is made by the program itself.

### In the app and on the web pages

- Playing does not mark a message as heard. The app does that with `PUT .../heard`. For administrators, the pages have a button for it, because a message that only they have played is still new to the person it is for. The page of a link does it once the person has started to play the message, and never because the page was opened.
- `heard` and a deletion show at once. The server asks the engine, and repeats it until the engine has confirmed it: every minute, and once an hour after five looks in a row in which the engine could not do something.
- Messages are deleted after `RUSTERISK_VOICEMAIL_DAYS`, heard or not. There is room for 50 heard ones, so from 40 on the oldest of those go earlier.
- Messages on the disk that belong to no extension of this data go as well. That happens when the data is older than the files, or when the files came from somewhere else. Nobody can hear them. The log of the server says that they are there, and they are erased once `RUSTERISK_VOICEMAIL_DAYS` have gone by since the server found them. That does not happen while the data is known to be an older copy. The server asks for a whole mailbox to be erased only while the engine goes by the newest site of this data, and the engine erases no mailbox of an extension that its own site has.
- New messages have room for 50 too. From 40 on, the server marks the oldest ones as heard whose recording it has sent by mail. It never does that to a message that nobody has received. With 45 or more new messages, `nearly_full` is true, and the pages tell the administrator.
- Voicemail is on for new extensions. It is off for extensions from before it existed, until an administrator switches it on.
- Administrators see who left a message and can delete it. They can play it only if the site allows that.
- Everything is in the audit record: `play_voicemail`, `mark_voicemail`, `delete_voicemail`, `change_voicemail` (the settings), `confirm_mail` and `new_person`.

**A new person.** `new-person` gives the number a new name and a new extension ID. Messages, greetings, the mail address, links, mobile phones, pairing codes and the page in a browser of the person before go. Desk phones stay, with their passwords. **Planned:** its tickets and the `reference` go as well, and the name is optional. Without one, the extension is called by its number.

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

## Installation, updates and backups

**Planned.** These rules hold for whatever installs, updates or restores:

- **Data has one place.** It is one file system, with nothing mounted below it. Before an update of the server its database is copied to a folder that no container sees. Once the pages have been open, going back is a restore, see "After a restore". The engine's data never goes back.
- **An older engine reads what a newer one wrote,** because it may have to go on where that one stopped. The two exceptions are `devices.json` and `emergency.json`.
- **A stop at any moment** leaves what was there before, or what was going to be there. Tests stop each script after every step.
- **Whatever starts a container takes the lock of the scripts first,** on the folder `/etc/rusterisk`. What starts by itself waits for it.
- **An update of the server or of `web` touches no call and no desk phone.** One of the engine ends calls, and one of `phones` closes the connections of desk phones, so without a person nothing replaces these two. That person then calls one phone from another. If they do not hear each other, the old one comes back, but never during a call to 000.
- **A backup counts once it has been restored.** Backups are locked, and the key is kept somewhere else.

**Planned.** The first installations run with `docker compose`, a guide and three scripts: `update-server`, `back-server`, and `replace` for every other service. The scripts are in [`deploy/`](../deploy/README.md) and are tried with every change, but they are not for use yet, because they have only run with stand-ins for the server and the engine. `replace` does not wait until there are no calls: it shows them, refuses while a call to 000 is up, and goes on only after a person has said yes. After a stop in the middle, the command that it has printed has to be typed, because until then the service may be down.

### A new server on trial

A new release of the server is tried before it stays. So that no change is lost if the one before comes back with its data, **nobody can change anything meanwhile.** Calls, phones, apps, pushes and mails go on, because the site stays as it is. **What is missing after going back is the record of calls from that time,** also of those to 000, and `calls` does not name them any more. So run `calls` first and write down when the last one to 000 was: emergency services may call back. Links in mails from that time do not work any more, and messages of the last 3 days that nobody has heard are mailed once more.

- **The file `/trial/trial` says so.** A script on the machine makes it before the new server starts, and deletes it when the release stays. The folder is mounted read only, so the server can only look. It looks at every request, so nobody has to start it again. Whatever is there under this name counts, also an empty file.
- **Without the folder `/trial` the pages are shut too,** because the server cannot know. The compose file lacks the line for it then, and the log says so.
- **What waits until it is over:** pages and API answer `503 update_on_trial`. Commands that change something refuse. No new database is made, and no file beside the database is made or deleted, but by `snapshot`. A release that needs a new file there makes it once the trial is over, without a new start, or runs without it until then.
- **If the engine names a newer site than the database has given,** a server on trial goes on with a higher number, because nobody could have changed anything. Without the folder `/trial` it sends no site at all, and the engine keeps the one that it has.
- **After 15 minutes** a mail goes to `RUSTERISK_WARNING_MAIL`, and again each day, with the day on which the copy of the data from before is deleted: a week after the time of the file. `/healthz` says `trial` from then on. If that time is in the future, the start of the server counts.

| The scripts and the guide need from the server's image | Must |
|---|---|
| `rusterisk-server snapshot` | Write a whole copy of the database to `/data/snapshot/rusterisk.db` with mode 0600, in the place of one that is there, and save it to disk |
| `rusterisk-server check-database` | Check the named copy in `/data`, bring it up to date in place, and read all of it. The copy is thrown away afterwards. Fail if it is damaged, has a migration that this release does not know or a broken row that cannot be left out for the engine, or if a setting is missing or not valid that the health check needs, such as `RUSTERISK_NAME`, or a folder that this release needs. More in "Commands of the server" |
| `rusterisk-server restored` | Take out of an older copy of the data whatever lets somebody in, and end the wait. More in "After a restore" |
| `rusterisk-server calls` | Wait up to 30 seconds until the engine has the site of this server, then ask it for its status, and print the calls that are up and when the last one to 000 was. End with 0 if the engine has that site and no call to 000 is up, and with 9 while one is. If the engine does not have that site, end with 11 in place of 0, and with 10 in place of 9. End with 1 if nobody knows, for example because no engine answers. More in "Commands of the server" |
| `rusterisk-server check` | **Planned.** Print each problem as `PROBLEM: what`, and in the next line `  To do: what`. Fail if there is one |

## After a restore

An older copy of the data brings back what was removed after it was made: phones, accounts, passwords, mail addresses. So the pages stay shut until a person on the machine has run `rusterisk-server restored` with the name of an account. Desk phones, lines and 000 work at once.

**How it is noticed.** There are two signs, and both mean the same.

- **The machine.** The server keeps the ID of the machine that its data is right for in `/data/machine`, and compares it with `/run/rusterisk/machine`. It writes that file before it makes a new database, and after that only `restored` does. If it is missing or says something else, the data waits. **Planned:** before Docker starts, a small unit writes the ID that the machine has in its firmware to `/run/rusterisk/machine`, or `none` if it has no such ID. If reading it fails, it writes nothing.
- **The engine.** If it names a newer site than the database has ever given, the data is older than what the engine has. The server then ends, and waits from its next start on.

The server looks once a second whether that has changed, and then starts anew by itself. Why it waits, the log and a mail say. The page and the API only say whom to ask.

| | |
|---|---|
| `/run/rusterisk/machine` is missing or empty | "The ID of this machine could not be read. Repair the unit. Do not run "restored" for this." Nothing is known about a copy then, and `restored` refuses |
| The two IDs differ | "This data was last used on another machine, or this machine has a new ID. Run "restored"." The server cannot tell these apart. Nobody ever copies the ID by hand, or a phone that was removed could come back without a trace |
| The engine knows a newer site | "The call engine knows newer changes than there are in this data, so it is an older copy. Run "restored"." |

On a machine without an ID both files say `none`, which is the same. A copy from another machine is not noticed there, and the log says so at each start. After a restore, a person runs `restored` by hand.

| While the data waits | |
|---|---|
| Pages and API | `503 data_waits` for everything but `GET /healthz` and the server's own `GET /calls`. No page can end it, because whoever would do that may have come back with the copy |
| The site for the engine | Has no apps and no browsers, and may be empty |
| Mail and pushes | Wait, because an address may be that of the person before. Only `RUSTERISK_WARNING_MAIL` gets a mail, once a day |
| Desk phones, lines, 000, voicemail | Work, and so does a desk phone that was removed since |

**`restored` and the name of an account** shows all desk phones and all mail addresses, asks which of them are gone, and goes on only after a `yes`. In one change it removes those, all apps, all pages in browsers, the secrets of all connections of other systems, all sessions, the links from mails, the codes for pairing, setup and recovery, and the mails that wait, and it takes the password and the authenticator from every account. No line counts as tried any more. It also deletes `/data/admin-token` and `/data/setup-code`. Then it prints a setup code for the account that was named, as `reset-account` does, and writes `/data/machine`, so that the server starts anew. The first site after it may take the last route for 000 away from an office, because older data can lack one that the call engine still has. The other accounts get a code with `reset-account`, the apps are paired again, and whoever called with a page in a browser is let in again. If the data has no account at all, the server writes a code for the first one into `/data/setup-code`. A name that no account has is refused, before anything is asked. If the command stops half way, the data goes on waiting, and the command can be run again. Run `calls` first, and `restored` only once that ends with 0 or 9: if the engine is away meanwhile, the pages can shut a second time when it comes back. If it does not get there, run `restored` all the same. At worst the pages shut a second time, and it has to run again. It refuses while an update is being tried. It is in the audit record as `restored`, and `RUSTERISK_WARNING_MAIL` gets a mail.

**Restore onto a new machine.** Whoever puts back the database or the folder with it by hand, also on the same machine, deletes `/data/machine` first, before any server starts or is updated. Then `restored` has to run. Otherwise nobody notices if only accounts or mail addresses have changed since the copy was made, because the engine knows nothing of them: an account that was removed works again, and so does an old password. Nor is a copy noticed if the data of the engine was put back with it, or if the engine has begun without what is on its disk.

**Another database than the one that the engine knows.** The engine names the database of its site. If the server has another one, it sends nothing, and the status says `other_database`. The engine goes on with its own phones, and no change on the pages counts, also not the removal of a phone. This happens when the volume of the server is lost, new or of another site. The way back is the right database from a backup. Only the server stops for that, so no call ends. If there is no backup, `RUSTERISK_START_EMPTY=yes` for one start of the server puts its database in the place of the engine's. Every phone that only the engine knew is gone then, and has to be added again with a new password. After that start the setting has to go, and the container has to be made anew, because while the setting is there, lost data takes the phones away without a question.

**Planned:** `restored` also changes `Rusterisk-Series`.

## Known limits

- Nothing protects a call from a phone that is already in it. Removing a phone ends its calls, but what was said before was heard.
- The sound of lines and of desk phones over UDP is not encrypted. Whoever can listen on the office network, or between us and the provider, can hear it.
- **Planned:** a desk phone over TLS needs the internet, the front, and a certificate that has not run out. Without one of them it cannot call anybody, not even 000. If its connection breaks and nobody tells it, it can take minutes to notice, and it cannot call 000 until then, although it looks as always. So an office with such phones needs a mobile phone even more than every other one, charged and within reach. The guide and a sticker at the phone will say: if 000 does not ring within 10 seconds, hang up and use the mobile.
- A phone without any sign-in cannot answer a challenge, so it cannot call emergency services. Some phones refuse to dial at all then.
- A backup brings back messages that were erased and phones that were removed after it was made.
- If the data of the server and of the engine are put back together into the same machine, such things come back without anybody noticing, unless the file `machine` is deleted first. See "After a restore".
- An administrator can pair a phone with an extension or change its mail address, and so get at its messages. Both are in the audit record.
