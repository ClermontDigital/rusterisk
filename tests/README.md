# Call tests

These tests start a private copy of Rusterisk, place real calls between
softphones, and check what happens. Where people talk, the tests measure the
sound that arrives at each end, and pass only if both hear the right tone.

**The engine cannot make calls yet.** Until it can, only the check of the sound
runs. The tests in `calltest/` were written for an older version that used
another program for its calls. They return one by one, as the engine learns
what they test.

    tests/run.sh --selftest  prove that the audio check catches bad audio

You need Docker, and nothing else.

If the computer sleeps during a run, calls lose sound and hit their time limit,
and tests fail that should not. The script keeps a Mac awake, but not with its
lid closed. Keep any other computer awake yourself.

`command/` and `production/` test the installation on a server: the command
`rusterisk`, updates, backups and the proxy. They wait for the engine as well.

## Adding a test

1. Write it in `calltest/tests.py`. Use `softphone.py` when the sound matters,
   and `sip.py` when the exact messages do. For a mobile phone they have
   `MobilePhone` and `AppPhone`.
2. Give it extensions of its own in `NUMBERS`, because tests run at the same
   time. Never use an emergency number.
3. Name it in `calltest/results.py`. A test that is named there and does not run
   counts as failed.
4. Start it from `calltest/suite.py`. A test that takes longer than 20 seconds
   belongs in the phase `long`, which runs beside the others.
5. Prove that it can fail: break the thing it checks, and see that this test
   fails and the others do not.
