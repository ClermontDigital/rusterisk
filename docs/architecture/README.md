# Architecture guide

How Rusterisk is put together, and why. Start here if you are new to the code or want to run it.

These pages explain. [ARCHITECTURE.md](../ARCHITECTURE.md) is the contract, with every message, limit, port and setting. If the two disagree, the contract is right.

> **The engine is being built.** These pages show the first release as it will be. The [README](../../README.md) says what works today.

| Page | Answers |
|---|---|
| This page | What are the parts, and what happens when one of them fails? |
| [The engine](engine.md) | How is the call engine built, and where do I change what? |
| [Calls, step by step](call-flows.md) | What happens when someone dials, calls 000, or rings a phone that is asleep? |
| [Security](security.md) | Who can reach what, and what stops them? |
| [Decisions](decisions.md) | Why is it built like this, and what does that cost? |

## The parts

```mermaid
flowchart LR
    desk["Desk phones"]
    app["Mobile app"]
    browser["Browser"]
    provider["Phone provider"]
    outside["Mail server,<br/>Apple and Google"]

    subgraph machine["One Linux machine"]
        proxy["proxy<br/>TLS"]
        engine["engine<br/>makes the calls"]
        server["server<br/>pages, accounts, mail"]
        sites[("Engine's disk<br/>site, journal")]
        voicemail[("Voicemail")]
        db[("SQLite")]
    end

    desk <-->|"SIP and sound"| engine
    desk -->|"from outside:<br/>SIP over TLS"| proxy
    provider <-->|"SIP and sound"| engine
    app <-->|"sound, encrypted"| engine
    app -->|"SIP in a WebSocket"| proxy
    browser -->|"HTTPS"| proxy
    proxy -->|"ws.sock, phones.sock"| engine
    proxy -->|"HTTP"| server
    server <-->|"engine.sock"| engine
    server -->|"mail, pushes"| outside
    engine --- sites
    engine -->|"writes"| voicemail
    server -->|"only reads"| voicemail
    server --- db
```

**The engine** makes the calls. It speaks to phones and providers, decides who rings, passes on the sound and records voicemail.

**The server** is everything around the calls: the web pages, accounts, the database, mail, and waking mobile phones. It tells the engine what the office looks like, and the engine tells it what happened.

**The proxy** is the only part that the internet reaches over TCP. It holds the certificate, and passes pages to the server and apps to the engine. It will be a small program of our own in Rust, whose design is not finished.

Each runs in a container of its own. The engine uses the network of the machine directly, and the other two share a private one.

## What the server tells the engine

The server cannot make the engine ring a phone, run something or read a file. It sends **the site**: one document with every office, extension, phone, line, number and emergency route, and with what may be called. The engine checks it, saves it to its own disk and uses it from then on.

So the engine always knows the whole office, and never depends on having received every change in the right order. It is also why calls go on without the server.

## What happens when a part fails

| What fails | Goes on | Stops until it is back |
|---|---|---|
| The server | All calls, emergency calls, recording messages | Web pages, mail, waking phones, changes to the office. What happened is kept in the engine's journal and fetched later |
| The proxy | Desk phones, and the sound of calls that apps are already in | Web pages. Apps cannot connect |
| The internet | Calls inside the office | Lines and apps that need it, mail, pushes |
| The engine | Web pages | All calls. Docker starts it again, and it remembers where the desk phones are |
| Power | Nothing | Afterwards, the engine starts from the last good site on its disk. It needs no server, no DNS and no correct clock |
| The disk is full | All calls | Voicemail |

## Words used here

| Word | Meaning |
|---|---|
| Extension | A number in the office, such as 101. It belongs to a person or a place, and can have several phones |
| Device | One phone: a desk phone, the app on one mobile, or a page in a browser |
| Office | A place with phones, such as a branch. It has a line of its own, whose number has the address of that place |
| Trunk | A line to the outside, from a phone provider |
| Leg | One phone in one call. Two people talking are two legs |
| Site | Everything the engine has to know about the office |
| Journal | What the engine writes down for the server: calls, uses of lines, emergency calls, changes of trunks |
| Connection | The access of another system to our API |
| Ticket | What a page in a browser needs to become a phone, once |
| SIP | The language that phones use to start and end calls |
| SDP | The part of a SIP message that says how and where to send sound |
| RTP | The packets that carry the sound |
