# Call tests

These tests start a private copy of Rusterisk, place real calls between
softphones, and check what happens. Where people talk, the tests measure the
sound that arrives at each end, and pass only if both hear the right tone.

    tests/run.sh             build everything and run every test
    tests/run.sh --selftest  only prove that the audio check catches bad audio

You need Docker with Compose 2.24 or later, and nothing else. The first run
compiles Asterisk and the server, which takes a while. After that, the tests
themselves take about a minute.

Each run has its own project name and publishes no ports, so it can run beside
a copy that is in use. It removes only what it created. If a test fails, the
logs and recordings are kept in `tests/output/`.

Keep the computer awake during a run. If it sleeps, calls lose sound and hit
their time limit, and tests fail that should not.

## What is different from a real site

- `test-trunk.conf` adds a trunk to a copy of the real dialplan, so that calls
  to emergency numbers have somewhere to go. They reach another test phone, and
  never leave the computer. Only a few test extensions can use it.
- Phones ring for 3 seconds instead of 30, and the longest call is 15 seconds
  instead of 4 hours. Both are set in `compose.test.yaml`. The limit applies to
  every call in the tests, so no test may talk for longer than that.

## What is not tested here

- **The limit on call legs in the whole system.** Reaching it takes hundreds of
  calls at once, which is too heavy for every run. It belongs to the load check
  of the Asterisk image. The limit for one device is tested here.
- Real trunks and real emergency calls. There are none yet.
- Phones behind NAT, and mobile networks. The mobile phone here is a WebRTC
  softphone on the same network.
- What people think of the sound. The tests measure tones, not quality.

## Adding a test

1. Write it in `calltest/tests.py`. Use `softphone.py` when the sound matters,
   and `sip.py` when the exact messages do.
2. Give it extensions of its own in `NUMBERS`, because tests run at the same
   time. Never use an emergency number.
3. Name it in `calltest/results.py`. A test that is named there and does not run
   counts as failed.
4. Start it from `calltest/suite.py`.
5. Prove that it can fail: break the thing it checks, and see that this test
   fails and the others do not.
