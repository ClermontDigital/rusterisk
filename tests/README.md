# Call tests

These tests start a private copy of the engine, place real calls between
softphones, and check what happens. Where people talk, the tests measure the
sound that arrives at each end, and pass only if both hear the right tone.

    tests/run.sh             run all of them
    tests/run.sh --selftest  only prove that the check of the sound catches bad sound
    tests/try.sh             start the engine with two phones, to call by hand

You need Docker, and nothing else. `run.sh` publishes nothing on your computer,
and both scripts remove what they have started. The build stays in Docker's
cache, so the next run is faster.

**Not everything runs yet.** Many tests in `calltest/` were written for an older
version that used another program for its calls. They return one by one, as the
engine learns what they test. The summary names those that wait as "later". They
never count as passed.

[`crates/office`](../crates/office) tests calls in fake time as well, with lost
packets and with many more cases. It belongs to `cargo test`. The numbers of
both agree, so `a2f` there and `2f` here are about the same thing.

If the computer sleeps during a run, calls lose sound and hit their time limit,
and tests fail that should not. The script keeps a Mac awake, but not with its
lid closed. Keep any other computer awake yourself.

`command/` and `production/` test the installation on a server: the command
`rusterisk`, updates, backups and the proxy. They wait for the engine as well.

## Adding a test

1. Write it in `calltest/calls.py`. Use `softphone.py` when the sound matters,
   and `sip.py` when the exact messages do. If the message could get lost or
   cross another one, write one in `crates/office` as well.
2. Give it extensions of its own in `NUMBERS`, because tests run at the same
   time. Never use an emergency number.
3. Name it in `calltest/results.py`. A test that is named there and does not run
   counts as failed.
4. Start it from `calltest/suite.py`. If it was one that waited, move its line in
   `results.py` from `LATER` to `TESTS`.
5. Prove that it can fail: break the thing it checks, and see that this test
   fails and the others do not.
