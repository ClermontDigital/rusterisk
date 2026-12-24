# Call tests

These tests start a private copy of the engine, place real calls between
softphones, and check what happens. Where people talk, the tests measure the
sound that arrives at each end, and pass only if both hear the right tone.

    tests/run.sh             calls with the engine alone
    tests/run.sh --server    the engine with a server that comes, goes and makes mistakes
    tests/run.sh --hostile   messages that nobody should send, while two phones talk
    tests/run.sh --faults    an engine that is broken on purpose
    tests/run.sh --selftest  only prove that the check of the sound catches bad sound
    tests/try.sh             start the engine with two phones, to call by hand

You need Docker, and nothing else. `run.sh` publishes nothing on your computer,
and both scripts remove what they have started. The build stays in Docker's
cache, so the next run is faster.

**Not everything runs yet.** Many tests in `calltest/` were written for an older
version that used another program for its calls. They return one by one, as the
engine learns what they test. The summary names those that wait as "later". They
never count as passed.

A test in `KNOWN_FAULTS` shows a fault that is not repaired yet. The summary
says so each time, and the run fails once the test passes, until it is taken off
that list.

[`crates/office`](../crates/office) tests calls in fake time as well, with lost
packets and with many more cases. It belongs to `cargo test`. The numbers of
both agree, so `a2f` there and `2f` here are about the same thing.

If the computer sleeps during a run, calls lose sound and hit their time limit,
and tests fail that should not. The script keeps a Mac awake, but not with its
lid closed. Keep any other computer awake yourself.

`command/` and `production/` test the installation on a server: the command
`rusterisk`, updates, backups and the proxy. They wait for the engine as well.

## What proves which rule

The limits and the rules for security that the engine keeps so far, each with
the tests that fail when it does not. Names with a digit such as `s2` are tests
of `run.sh`, all others belong to `cargo test`.

| | Rule | Tests |
|---|---|---|
| A1 | A message has at most 8 KB and 100 headers, and only what is needed of it is kept | sip: `packets_have_a_largest_size`, `messages_have_a_largest_number_of_headers`, `what_a_phone_has_received_is_not_kept` |
| A3 | A stranger gets one reply, at most twice as large as the request, and only on a local network. Nothing is kept of it | office: `a_stranger_gets_one_reply_at_most`, `a_stranger_gets_at_most_twice_what_it_sent`, `nobody_outside_the_office_gets_a_reply` |
| B2 | A challenge is good for 5 minutes, one address and one use. An unknown phone and a wrong password look alike | sip: `a_challenge_is_good_for_one_address_and_five_minutes`, `a_signature_is_good_once`, `counters_go_up_and_old_challenges_are_forgotten`. office: `a4_a_wrong_password_and_an_unknown_phone_look_alike` |
| B3 | Who guesses passwords gets one answer in 5 seconds, but can always call for help | sip: `whoever_guesses_gets_one_answer_in_five_seconds`, `a_phone_that_gets_the_right_password_can_go_on`, `an_emergency_call_is_not_held_up` |
| B4 | A phone that is removed is out within 5 seconds, except from an emergency call | `s2`. calls: `a_new_site_does_not_end_an_emergency_call` |
| C1 | 200 legs of 512 KB, 20 rounds that wait, 20 requests a second. Refused offers leave nothing | `s6`. sip: `a_leg_keeps_to_its_budget`, `offers_wait_in_order_and_not_too_many`, `a_device_can_ask_twenty_times_a_second`, `ten_thousand_refused_offers_leave_nothing` |
| C2 | Only the phones of a call can change or end it | office: `nobody_else_can_end_or_change_a_call`, `nobody_else_can_cancel_a_call`. sip: `nobody_else_can_answer_a_call` |
| C3 | Messages go only to where a phone has signed in from, and its `Contact` comes back as it was | sip: `what_a_called_phone_is_sent`, `a_phone_that_has_just_moved_rings_where_it_is_now` |
| D2, D3 | Sound comes from and goes to the phone of the call, wherever a router puts it, and nobody else | sound: all of `relay/tests/ways.rs`, `the_address_for_sound`. office: `nobody_else_is_heard_in_a_call` |
| D4 | A packet of sound has at most 1,500 bytes, and there are 150 in a second | sound: `packets_have_a_largest_size`, `packets_in_a_second` |
| G1 | Only the server's user gets in at `engine.sock`, once at a time | `s4`. engine: `nobody_else_gets_in`, `the_container_can_do_no_more_than_it_has_to` |
| H1 | The container is not root, cannot write and has no rights | engine: `the_container_can_do_no_more_than_it_has_to` |
| P1 | A fault ends one call and no other, and nothing is left of it | `f1`. engine: `a_fault_ends_one_call_and_no_other` |
| P2 | A pause ends no call. If a part stalls, phones can call again within 10 seconds | `f2`, `f3`. engine: `a_thread_that_stalls_ends_the_program_soon` |
| P3 | Room for the end of every call is kept free, and a leg that only one part knows is found and ended | engine: `the_end_of_every_possible_leg_still_fits`, `what_does_not_fit_ends_its_leg`, `a_leg_that_only_one_side_knows_does_not_stay` |
| M1 | 100 calls at once stay in the memory that they may have, and their sound is not late | `s6` |

What happens when messages cross or get lost: see the tables in
[`races.rs`](../crates/office/tests/races.rs).

## Adding a test

1. Write it in `calltest/calls.py`, or in `served.py` if it needs the server. Use `softphone.py` when the sound matters,
   and `sip.py` when the exact messages do. If the message could get lost or
   cross another one, write one in `crates/office` as well.
2. Give it extensions of its own in `NUMBERS`, because tests run at the same
   time. Never use an emergency number.
3. Name it in `calltest/results.py`. A test that is named there and does not run
   counts as failed.
4. Start it from `calltest/suite.py`. If it was one that waited, move its line in
   `results.py` from `LATER` to `CALLS`.
5. Prove that it can fail: break the thing it checks, and see that this test
   fails and the others do not.
