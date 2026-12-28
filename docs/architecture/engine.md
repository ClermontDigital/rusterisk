# The engine

> This page shows the first release as it will be. The [README](../../README.md) says what works today.

The engine is a Rust program made of small crates. The crates that think do not touch the outside world, and the one crate that touches it does not think.

## The crates

```mermaid
flowchart TD
    engine["engine<br/>sockets, clock, threads, disk"]
    office["office<br/>a whole office in fake time,<br/>only for tests"]
    sip["sip<br/>speaks to phones"]
    calls["calls<br/>decides"]
    sound["sound<br/>passes on the sound"]
    sealed["sealed<br/>sound of apps and pages"]
    link["link<br/>the site and its rules"]
    types["types<br/>numbers, names, limits"]
    steady["steady<br/>the log's queue, the watchdog"]
    server["server"]

    engine --> sip & calls & sound & steady
    office --> sip & calls & sound
    server --> link
    sip --> link
    calls --> link
    link --> types
    sound --> types & sealed
    sealed --> types
```

An arrow means "uses", and all in the picture but `steady` use `types`. `calls`, `sip` and `sound` do not know each other. They share only the messages in `crates/types`, so each can be read, tested and replaced alone. A check in CI fails if one of them starts to use something new.

`crates/messages`, for voicemail files and the rules for who may leave a message, joins them with the voicemail stage. `crates/names` reads what a name server says about the name of a provider. It uses nothing at all, and the engine has the socket. `crates/preface` is one line of text with an address in it, and uses nothing at all. Every connection from the proxy will begin with it. `crates/steady` is the queue of the log and the watchdog. It uses nothing at all either, so that other programs can have both. `crates/sealed` is the encrypted sound of apps and of pages in a browser: it has no sockets and waits for nothing, and the engine gives it the packets. `crates/webs` is what goes through a WebSocket. It uses only `preface`, and the front and the engine both read with it.

## Told what happened, answer with what to do

`calls`, `sip` and `sound` have no sockets, clock, threads or async code. Each is an ordinary value with a few functions. It gets something that happened together with the time, and fills a list with what should be done:

```rust
exchange.handle(now, Input::Signal(event), &mut out);
```

`crates/engine` calls these functions and carries out the answers. This has three effects:

- **Every situation can be tested.** Two phones that answer in the same millisecond, or a goodbye that gets lost, are a few lines in a test and happen the same way each time.
- **Tests are fast.** Half a minute of ringing takes no time at all, because the clock is a number.
- **There is one place for each question.** Who rings is in `calls`. What a phone gets to read is in `sip`.

## The threads

```mermaid
flowchart LR
    phones(["Phones, providers"]) <-->|"SIP"| network
    network["Network<br/>owns Sip"]
    exchange["Exchange<br/>owns every call"]
    sound["Sound<br/>owns Sound"]
    link["Link"]
    disk["Disk, two threads"]
    server(["server"])

    network -->|"SignalEvent"| exchange
    exchange -->|"SignalOrder"| network
    sound -->|"SoundEvent"| exchange
    exchange -->|"SoundOrder"| sound
    sound <-->|"RTP"| phones2(["Phones, providers"])
    link <-->|"site, journal"| exchange
    server <-->|"engine.sock"| link
    exchange --> disk
```

A watchdog looks after all of them, and ends the process if one stops moving. Docker then starts it again.

**One thread owns every call.** Many rules concern several calls at once: a transfer, a group, or an emergency call that takes the line of another call. With one owner there are no locks, and no two threads that disagree. The work for each event is tiny, and the sound does not pass through here.

**Sound has a thread of its own,** because it must never wait. In a thread shared with other work, packets went out late in our trials.

### Two lanes

Between two threads there are always two queues. One is for emergency calls and is emptied first, the other is for everything else. A leg stays in the lane it began in, so its messages never overtake each other. **Planned:** there is one exception. An end that makes room for an emergency call goes into the lane for emergencies. If it overtakes the beginning of its own call there, that call never goes out.

Both queues have a fixed size. A few places at the end are only for messages that end something, so hanging up always fits. When an ordinary queue fills up, new ordinary calls are refused before anything is stored about them.

## A call takes a step

Everything that happens to a call goes through the same steps:

1. The call is taken out of the table, together with its timer.
2. The step runs, and collects what it wants to do.
3. The call goes back into the table, unless it is over.

If the step panics, the call is not in the table, so nothing half finished stays behind. What the step wanted to do is thrown away, and the legs of that call are ended. All other calls go on. A connected emergency call is the exception: its two phones stay connected until one of them hangs up.

Nothing counts up and down. How many calls a phone has is counted from the legs that exist, so a count cannot be wrong for long.

## IDs that are never used again

Each leg has an ID that is used once. When a leg ends, both sides forget it, and whatever still arrives for it is ignored. That one rule removes a whole family of faults, in which a late message reaches the wrong call.

A round of offer and answer about sound has an ID as well, so an answer that comes too late cannot be taken for the answer to a newer offer.

## Where to change what

| You want to change | Look at |
|---|---|
| Who rings, and what a caller hears | `crates/calls/src/plan.rs`, then `call.rs` |
| What counts as an emergency number | `crates/types/src/number.rs` |
| Which country a number is in, and what is closed | `crates/types/src/numbering.rs` |
| Any limit of calls, signalling and sound | `crates/types/src/limits.rs`. No file of those three crates repeats one |
| What is refused before it is read | `crates/sip/src/gate.rs` |
| How phones sign in | `crates/sip/src/auth.rs`, `registrar.rs` |
| Whether a phone is still there | `crates/sip/src/asking.rs` |
| What a phone hears and says in a call | `crates/sip/src/leg.rs`, from its first message to its last. What changes in between, such as hold, is in `leg/rounds.rs`. How often a message is repeated, and when we give up, is in `transaction.rs` |
| Codecs, and where sound is sent | `crates/sound/src/sdp.rs`, `relay.rs` |
| Sockets, threads, settings | `crates/engine/src` |
| What a site may contain | `crates/link/src/site.rs`, and its rules in `check.rs` |

## How it is tested

| Level | What it finds |
|---|---|
| Tests in each crate, also with random input | A rule that is wrong |
| `crates/office`: made-up phones, a network that loses, doubles and delays packets, fake time | Faults between the crates, and messages that cross. A seed repeats a run exactly |
| `tests/`: real softphones in containers against the real engine | What we misunderstood about real phones, and whether people hear each other |
| Real desk phones and providers | Everything that no document mentions |

In `crates/office` a referee watches all the time. A test fails if a phone has something to complain about, or if anything is left of a call after its end.
