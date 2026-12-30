# Contributing to Rusterisk

Rusterisk is young, and help is welcome: code, a test, a page of the docs, or a report of a phone that does something we did not expect.

## Before you start

- **A small repair** needs no question first. Open a pull request.
- **Anything larger:** open an issue first and say what you want to change and why. The [table in the README](README.md#where-it-stands) says what works today, and the [backlog](docs/BACKLOG.md) says what is left for later.
- **A hole that somebody could use** is not described in an issue or a pull request. See [SECURITY.md](SECURITY.md).
- **Rusterisk is not for real calls yet.** Do not rely on it for emergency calls, and never dial an emergency number to try something.

## Setting up

You need Rust 1.91 or later. The call tests need Docker. The web pages and the phone for a browser need Node 24 or later.

```sh
cargo test --workspace                                       # the engine and the server, with a whole office in fake time
cargo test --manifest-path crates/office/leaks/Cargo.toml    # what calls leave behind in memory
tests/run.sh                                                 # real calls between softphones, in Docker
```

For the web pages see [web/README.md](web/README.md), for the phone in a browser [browser/README.md](browser/README.md), and for the call tests [tests/README.md](tests/README.md).

## What a change has to pass

GitHub runs all of this on a pull request, and none is joined before all of it is green. For your first one it runs nothing until one of us has let it. Run what your change touches before you push:

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --exclude rusterisk-server --all-targets --all-features -- -D warnings
cargo clippy --locked --package rusterisk-server --all-targets -- -D warnings
cargo test --workspace
```

In `web/` and in `browser/`: `npm run lint`, `npm run check` and `npm test`.

Some tests use random or hostile input, such as the fuzz targets and the tests of a whole office in a storm. When one of them fails on GitHub, the log does not say what it found, because that can be a hole that is still open. If that happens on your pull request, say so there, and do not post what the test tried. One of us can read what it found, and will tell you what you need to repair it.

## Rules of the code

- **No `unsafe` code.** The workspace forbids it. The one crate that has some is the test in `crates/office/leaks`, for an allocator that counts memory. A check looks for the words of such code in every other Rust file, and the word `unsafe` in a comment is enough for it to fail.
- **No `unwrap` outside tests,** and in `crates/` no indexing that can fail either. **No `todo!` and no `dbg!`, in tests as well.** The lints of the workspace say so. The fuzz targets have no lints, and the rules hold there all the same.
- **`calls`, `sip`, `sound` and `sealed` have no sockets, no clock, no threads and no async code.** They are told what happened and when, and answer with what to do. That is why a whole office can be tested in fake time, so keep it that way.
- **Everything that can grow has a limit,** above all what grows with what a stranger sends. The limits of calls, signalling and sound are in `crates/types/src/limits.rs`.
- **A new dependency is a decision.** Say in the commit what it is for. Its licence has to be one that [deny.toml](deny.toml) allows. What the engine, the program in front and the certificate program are built from is listed in a `crates.txt` beside each, and a check fails until a new name is in the list.
- **Nothing from another phone system:** no code, no settings and no sounds, whatever their licence.
- **No test may reach a real emergency service, a real phone provider or a real push service.** The tests that dial 000 do it where no line leads outside: there is none, or a made-up provider at its end. A test in `tests/calltest` gives no extension an emergency number. In `tests/` and in `crates/engine/tests`, where real packets are sent, every address that is written down is one that belongs to nobody (192.0.2.x, 198.51.100.x or 203.0.113.x, as RFC 5737 says) or the machine itself, written with dots.

## Tests

- **A change in what the program does comes with a test that fails without it.** Prove that it can fail: break the thing that it checks, and see that this test fails and the others do not.
- **Where a test goes:** beside the code if it is about one part. In `crates/office` if messages could get lost or cross each other. In `tests/calltest` if real packets or real sound matter. [tests/README.md](tests/README.md) says how to add one there.
- **A new promise gets a row** in the table "What proves which rule" in [tests/README.md](tests/README.md), with the tests that fail when it is not kept.
- **A limit in a test, such as a time or an amount of memory, is raised only on purpose.** Say in the commit why, and what was measured.

## Writing

- Plain words, short sentences and Australian spelling: licence, behaviour, colour.
- The docs say what is true today: what is built, what is tested, and what nobody has tried yet. If your change makes a sentence untrue, change the sentence in the same pull request.
- A comment says why the code is as it is. What it does should be clear from the code.
- No em dash, in a file or in a commit message. Use a comma, a colon or a new sentence.
- Rusterisk stands on its own, and a few pages say so. A check refuses the name of the best known other phone system everywhere else.

The job "How we write" checks the last two on every pull request.

## Commits and pull requests

- **One thing in a commit.** Its first line is a sentence that says what is true now, such as "The rules of back-server are tried by two jobs". The text below says why, and what was measured.
- **No line about a co-author or about a tool in a commit message.** A check refuses "Co-authored-by" and "Generated with" in every commit of the branch. GitHub adds the first when a suggestion is applied on its pages, so make such a change in a commit of your own.
- **A pull request goes against `main`.** Say what you have tested, and what you could not test.

## Licence

Rusterisk is under the [Apache License 2.0](LICENSE). What you contribute is under the same licence, as its section 5 says. Contribute only what you have the right to give.
