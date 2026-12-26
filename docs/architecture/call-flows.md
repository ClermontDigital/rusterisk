# Calls, step by step

> This page shows the first release as it will be. The [README](../../README.md) says what works today.

The usual paths through Rusterisk. [ARCHITECTURE.md](../ARCHITECTURE.md) has the exact times, limits and answers.

## One phone calls another

101 dials 102. `sip`, `calls` and `sound` are the three parts inside the engine.

```mermaid
sequenceDiagram
    participant A as Phone 101
    participant sip
    participant calls
    participant sound
    participant B as Phone 102

    A->>sip: INVITE 102
    sip->>A: Prove who you are
    A->>sip: INVITE 102, signed
    sip->>calls: Called
    Note over calls: The plan: 102 is an extension,<br/>and its phone is here
    calls->>sound: Open both legs, make an offer for 102
    sound->>calls: The offer
    calls->>sip: Call 102
    sip->>B: INVITE
    B->>sip: Ringing
    sip->>calls: Rings
    calls->>sip: Progress
    sip->>A: Ringing
    B->>sip: 200 OK
    sip->>calls: Answered
    calls->>sound: Take the answer, make one for 101, join both
    sound->>calls: The answer
    calls->>sip: Answer 101
    sip->>A: 200 OK
    A-->>B: Sound, through the engine, both ways
    A->>sip: BYE
    sip->>calls: Gone
    calls->>sip: End the leg of 102
    sip->>B: BYE
    calls->>sound: Close both
```

The two phones never speak to each other directly. Each has a call with the engine, and the engine joins the two. That is why a call can be transferred, and why a phone cannot be tricked into sending its sound elsewhere.

**Several phones for one extension** all ring at once. The first to answer has the call. The others stop and are told that it was answered elsewhere, so they show no missed call. If two answer in the same moment, `calls` takes the one that it hears of first and hangs up the other.

## What decides who rings

The order is fixed in code, and the site only fills it in. The first that fits decides.

```mermaid
flowchart TD
    dialled["Someone dials"] --> emergency{"An emergency<br/>number?"}
    emergency -->|yes| e["Emergency call"]
    emergency -->|no| feature{"A feature code,<br/>such as *99?"}
    feature -->|yes| f["What the code does,<br/>such as a sound check"]
    feature -->|no| extension{"An extension<br/>or a group?"}
    extension -->|yes| x["Rings all its phones"]
    x -->|"nobody takes it"| then["Goes where the site says next,<br/>at most five steps"]
    extension -->|no| outside{"An outside number<br/>that the site allows?"}
    outside -->|yes| t["Goes out through a trunk"]
    outside -->|no| n["Refused"]
```

Emergency numbers come first, so no extension, setting or mistake can hide one.

## Someone calls 000

```mermaid
flowchart TD
    start["000 is dialled"] --> route{"Is there a line<br/>for 000?"}
    route -->|no| none
    route -->|yes| try["Try the first line<br/>of this office"]
    try --> result{"What happens?"}
    result -->|"It is answered"| connected["Connected"]
    result -->|"The line is full"| room["End its newest ordinary call,<br/>and try there again"]
    room --> result
    result -->|"Refused, or silent<br/>for too long"| next{"Another line, here or<br/>in another office?"}
    next -->|yes| other["Try that one as well"]
    other --> result
    next -->|no| none["No line can be reached"]
    none --> desk["Desk phone: a sentence says to<br/>use a mobile phone"]
    none --> mobile["App: refused at once, so the<br/>mobile's own dialler takes over"]
```

- **The line of the office comes first,** because emergency services look up the address of the number that they see. A line of another office is better than none, so it comes last.
- **It has room of its own.** Memory, ports and places in every queue are kept free for emergency calls.
- **No ordinary limit applies.** An emergency call has a type of its own, and the functions for ordinary limits do not accept it. It has a few limits made for it alone, so that one phone cannot use up what is kept free for all.
- **It never ends in voicemail,** not even after a transfer.
- **Every attempt is recorded,** and writing the record never delays the call.
- **The app does not send 000 here** in the first place. The mobile's own dialler knows where the caller is.

> Nobody may rely on Rusterisk for emergency calls before this has been proven with a real phone line. Keep another phone.

## A mobile phone is asleep

A phone in a pocket has no open connection. It has to be woken before it can ring.

```mermaid
sequenceDiagram
    participant C as Caller
    participant engine
    participant server
    participant P as Apple or Google
    participant app as Mobile app

    C->>engine: Dials 102
    Note over engine: Desk phones of 102 ring at once
    engine->>server: Ring, with a call ID
    server->>P: Push with only the call ID
    P->>app: Wakes the app
    Note over app: Shows the system's call screen
    app->>engine: Connects through the proxy and signs in
    engine->>app: INVITE with the same call ID
    app->>engine: Answered
    engine->>server: RingOver, answered
    C-->>app: Sound, encrypted between app and engine
```

The push says nothing about who is calling, because it passes through other companies. If the server is down, no phone can be woken, but desk phones and apps that are open still ring.

## Nobody answers

An extension or a group says where such a call goes next: to a colleague, to a group, to a number outside or to somebody's messages. With messages, this happens:

1. The engine plays the greeting and records. The file grows under a temporary name, so half a message is never taken for a whole one.
2. When the caller hangs up or presses `#`, the file is saved, and only then does the message exist.
3. The engine writes to its journal that there is a new message.
4. The server looks in the folder, sends the mail, and shows the message on the pages and in the app.

Only the engine writes and deletes messages. When someone deletes one on a page, the server asks the engine, and asks again until the engine has confirmed it.

## An administrator changes something

```mermaid
sequenceDiagram
    participant admin as Administrator
    participant server
    participant engine
    participant disk as Engine's disk

    admin->>server: Adds extension 103
    Note over server: Checks the whole site<br/>with the engine's own rules
    server->>server: Saves it in the database
    server->>engine: Apply: the whole site
    Note over engine: Checks it again
    engine->>disk: Saves it
    engine->>server: Applied
```

Both sides run the same check from `crates/link`, so what the server accepts does not surprise the engine. If the engine cannot be reached, the server keeps the change and sends the site when it is back. If a site breaks a rule, the engine refuses all of it and keeps the one before.
