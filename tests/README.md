# Call tests

These tests start a private copy of the engine, place real calls between
softphones, and check what happens. Where people talk, the tests measure the
sound that arrives at each end, and pass only if both hear the right tone.

**Never dial 000 or another emergency number to try something,** also not when your site
has no line. A mobile, or a phone with a second account, can call it by another way. The
tests in [`crates/office`](../crates/office) do that without a phone, in fake time and
without a network.

    tests/run.sh             calls with the engine alone
    tests/run.sh --server    the engine with a server that comes, goes and makes mistakes
    tests/run.sh --both      the engine with the real server, and each of them stops and comes back
    tests/run.sh --disks     the same, with disks that are full, slow, broken or older copies
    tests/run.sh --hostile   messages that nobody should send, while two phones talk
    tests/run.sh --faults    an engine that is broken on purpose
    tests/run.sh --stand-ins phones that other people have written
    tests/run.sh --long      100 calls at once, again and again for half an hour
    tests/run.sh --selftest  only prove that the checks of the sound and of the lines work
    tests/try.sh             start the engine with two phones, to call by hand

You need Docker, and nothing else. `run.sh` publishes nothing on your computer,
and both scripts remove what they have started. The build stays in Docker's
cache, so the next run is faster.

Before `--both`, run `sudo sysctl -w net.core.wmem_max=1048576` on the Linux that
Docker runs on, so that the engine gets the buffer for sending that it asks for.

**Not everything can be tested yet.** `LATER` in `calltest/results.py` lists what
the engine still has to learn. The summary names those tests as "later", and they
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

## What proves which rule

What the engine promises so far, each with the tests that fail when it does not
keep it. Names such as `2e` and `s2` are tests of `run.sh`, all others belong to
`cargo test`. The names of those begin with the crate, or with the file in
`crates/office/tests`. `leaks` is [`crates/office/leaks`](../crates/office/leaks),
which is not in the workspace:
`cargo test --manifest-path crates/office/leaks/Cargo.toml`.

| | Rule | Tests |
|---|---|---|
| 2 | Two phones call each other and hear each other. Whoever gives up, declines or is not there costs nothing | `2a` to `2j`, `10`. office: `calls.rs` |
| Way | A call that nobody takes goes where the site says, in at most five steps. Nobody rings in a circle or without an end, not even with a site that breaks the rules | calls: `a_call_that_nobody_takes_goes_on`, `a_circle_has_an_end`, `what_cannot_be_done_yet_ends_the_call`. link: `circles`, `how_far_a_call_can_go`. office: `a2k_a_call_that_nobody_takes_goes_on` |
| Groups | All phones of all members who are here ring at once, but never the one that calls | calls: `a_group_rings_all_members_who_are_here`, `a_large_group` |
| Hold | Whoever holds a call, goes on or moves its sound agrees on that with the engine alone. The same goes for its kind of G.711. The other phone is asked only when packets need another length | `t1`, `t2`, `t9`. office: `hold_and_resume`, `the_sound_of_a_phone_moves`, `whoever_changes_the_kind_of_g711_does_that_alone`, `longer_packets_need_both_phones` |
| 4 | A wrong password gets nothing, and nobody learns which phones there are | `4`. office: `a4_a_wrong_password_and_an_unknown_phone_look_alike` |
| 5 | Nobody calls without the password of a phone | `5`. office: `a5_nobody_calls_without_the_password` |
| 6 | A number that nobody has rings nobody, however it is written | `6` |
| 11 | A phone starts four calls at most. Those that it receives do not count, and a call for help is none of them | `11`, `9b`. calls: `a_phone_starts_four_calls_at_once` |
| 12 | A call ends for both once it has lasted as long as it may | `12a`. calls: `no_call_is_endless` |
| 14 | A phone cannot send its calls to another number or address | `14`. sip: `a_phone_that_says_no` |
| 19 | A phone of the site that dials `*99` gets a tone from the engine itself, for ten seconds or until it hangs up. Nobody else gets it, nobody is transferred to it, it takes a place like any call, and the journal has no entry for it. A page calls it before it says that it can be rung, and does not say so if no sound gets through | `19`. calls: `a_phone_hears_whether_sound_gets_through`, `the_tone_of_a_sound_check_waits_until_the_phone_has_our_answer`, `a_sound_check_has_no_place_among_the_calls_for_help`, `whoever_hangs_up_in_a_sound_check_leaves_nothing_behind`, `only_a_phone_of_the_site_checks_its_sound`, `a_sound_check_keeps_to_the_limits_of_its_phone`. office: `p10_a_phone_and_a_page_check_their_sound`. browser: `before it says that it is here, a page finds out whether sound gets through`, `a network that lets no sound through is known before anybody calls` |
| A1 | A message has at most 8 KB and 100 headers, and only what is needed of it is kept | `h2`. sip: `packets_have_a_largest_size`, `messages_have_a_largest_number_of_headers`, `what_a_phone_has_received_is_not_kept` |
| A3 | A stranger gets one reply, at most twice as large as the request, and only on a local network. Nothing is kept of it | `h3`. office: `a_stranger_gets_one_reply_at_most`, `a_stranger_gets_at_most_twice_what_it_sent`, `nobody_outside_the_office_gets_a_reply` |
| B2 | A challenge is good for 5 minutes, one address and one use. An unknown phone and a wrong password look alike | sip: `a_challenge_is_good_for_one_address_and_five_minutes`, `a_signature_is_good_once`, `counters_go_up_and_old_challenges_are_forgotten`. office: `a4_a_wrong_password_and_an_unknown_phone_look_alike` |
| B3 | Who guesses passwords gets one answer in 5 seconds, but can always call for help | sip: `whoever_guesses_gets_one_answer_in_five_seconds`, `a_phone_that_gets_the_right_password_can_go_on`, `an_emergency_call_is_not_held_up` |
| B4 | A phone that is removed or gets a new password is out within 5 seconds, except from an emergency call | `s2`. calls: `a_phone_with_a_new_password_is_out_of_its_calls_at_once`, `a_new_site_does_not_end_an_emergency_call` |
| B5 | A phone that was removed does not come back with an older site from the disk. With the list of desk phones alone, nobody outside can be called but emergency services. The engine does not use this yet | link: `only_the_sum_says_which_site_is_the_newest`, `a_list_that_is_newer_than_the_site`, `a_site_that_is_newer_than_the_list`, `without_a_sum_a_site_is_never_the_newest`, `without_a_list_no_phone_counts`, `only_a_whole_site_makes_a_list`, `a_desk_phone_that_has_moved`, `a_desk_phone_is_where_the_list_says`, `the_small_site_with_its_desk_phones`, `a_list_that_makes_no_sense`. office: `a2g_with_the_list_of_desk_phones_nobody_outside_can_be_called_but_help` |
| C1 | 200 legs of 512 KB, 20 rounds that wait, 20 requests a second. Refused offers leave nothing | `s6`. sip: `a_leg_keeps_to_its_budget`, `offers_wait_in_order_and_not_too_many`, `a_device_can_ask_twenty_times_a_second`, `ten_thousand_refused_offers_leave_nothing` |
| C2 | Only the phones of a call can change or end it | office: `nobody_else_can_end_or_change_a_call`, `nobody_else_can_cancel_a_call`. sip: `nobody_else_can_answer_a_call` |
| C3 | Messages go only to where a phone has signed in from, and its `Contact` comes back as it was | sip: `what_a_called_phone_is_sent`, `a_phone_that_has_just_moved_rings_where_it_is_now` |
| D2, D3 | Sound comes from and goes to the phone of the call, wherever a router puts it, and nobody else | sound: all of `relay/tests/ways.rs`, `the_address_for_sound`. office: `nobody_else_is_heard_in_a_call` |
| D4 | A packet of sound has at most 1,500 bytes, and there are 150 in a second | sound: `packets_have_a_largest_size`, `packets_in_a_second` |
| G1 | Only the server's user gets in at `engine.sock`, once at a time | `s4`. engine: `nobody_else_gets_in`, `the_container_can_do_no_more_than_it_has_to` |
| H1 | The container is not root, cannot write and has no rights | engine: `the_container_can_do_no_more_than_it_has_to` |
| P1 | A fault ends one call and no other, and nothing is left of it. A call for help goes on | `f1`, `f5`. engine: `a_fault_ends_one_call_and_no_other`. sound: `an_emergency_call_goes_on_after_a_panic`, `a_panic_in_a_report_that_is_due`. calls: `an_emergency_call_that_breaks_stays_connected_until_someone_hangs_up` |
| P2 | A pause ends no call, and does not cost the server its connection. If the exchange fails or stalls, phones hear that their call is over. Whatever stalls, they can call again within 10 seconds | `f2`, `f3`, `f4`. engine: `a_thread_that_stalls_ends_the_program_soon`, `phones_hear_that_their_call_is_over_when_the_exchange_has_failed`, `phones_hear_that_their_call_is_over_when_the_exchange_hangs` |
| P3 | Room for the end of every call is kept free, and a leg that only one part knows is found and ended | engine: `the_end_of_every_possible_leg_still_fits`, `what_does_not_fit_ends_its_leg`, `a_leg_that_only_one_side_knows_does_not_stay` |
| M1 | 100 calls at once need at most 5 MB, and half of one processor. They leave at most 2 MB behind, and after 300 calls that the engine has forgotten, 300 more cost at most 0.3 MB. Half of their sound is through the engine within 0.2 ms, and 999 of 1,000 packets within 5 ms. Placed again and again for half an hour, they need at most 8 MB with the calls that have just ended, every call is in the journal, and memory is no more than 0.15 MB larger at the end than in the middle of that time | `s6`. Once a week: `l1` |
| M2 | The image has at most 6 MB, and the engine is ready for calls half a second after its start, with a site and without one | `0r`, `s7` |
| M3 | Calls between desk phones and their sign-ins leave not one piece of memory behind in signalling, in the exchange and in sound: an allocator marks each piece with the part that took it, and the last third of 1,440 calls is compared with the third before it. A text or a list that a phone has may reach its size, 64 bytes for each phone in each of the three. Lines, pages, apps, messages and what strangers send are not counted yet, and neither is the rest of the engine | leaks: `calls_leave_nothing_behind` |
| R1 | An offer may come late, in the first `INVITE` and in every other one | `t3`. office: `a_late_offer_in_the_first_invite`, `a_late_offer_during_a_call` |
| R2 | Both sides want something at the same moment, and both get it | office: `both_want_something_at_once`, `both_have_their_answers_soon` |
| R3 | An answer that crosses our `CANCEL` leaves no call behind | office: `a2f_the_caller_gives_up_as_the_phone_answers`, `a2g_the_answer_comes_as_the_time_runs_out` |
| R4 | Of two phones that answer, one has the call | `2h`. office: `a2h_three_phones_and_two_answer_at_once` |
| R5 | A lost `ACK` or 200 comes again. If it never comes, the call is over after 32 seconds. A phone need not wait for it before it wants the next thing | `t4`. races: `r5_a_message_is_lost_a_few_times`, `r5_nobody_ever_confirms`, `a_change_right_after_the_answer`, `a_change_right_after_another_one` |
| R6 | After 1,000 times hold and resume, now and then with packets of another length, there is as much of everything as before | races: `r6_hold_and_resume_a_thousand_times` |
| R7 | Both may hang up at once. Every `BYE` gets a reply (`r7_both_hang_up_a_moment_apart`), and ours waits for the `ACK` (`hanging_up_right_after_the_answer`) | races: these two |
| Hostile | Every case of RFC 4475 gets the right reply or none, nonsense as fast as it goes disturbs no call, and no bytes stop a parser | `h1`, `h2`. office: `every_case_of_rfc_4475_while_two_phones_talk`. The jobs "Five minutes" |
| Together | The engine and the server find each other again by themselves, whichever of them was stopped, killed or away. Calls go on meanwhile, unless the engine is killed | `b1`, `b4`, `b5`, `b11`, `b12` |
| Together | What the server says about a change is true: whether it is in use, whether it is on the disk of the engine, and what is wrong | `b2`, `b3`, `b5`, `b7`, `d7`, `d8` |
| Together | The phones of another database do not take the place of those that the engine has, unless somebody has said so. An older copy does, but nobody can change anything until `restored` has run in the container of the server | `b6`, `b7`, `b8` |
| Together | When the engine goes back to an older site, a removed phone stays out (`d3`). If its disk took nothing of the change, the phone works again, and the server names it (`d8`, `b13`). It does not send the same site for ever | `d3`, `d8`, `b13` |
| Together | An engine that is killed while it begins to use a site, and has no other one, does not give that site up. If it was saved, phones can call again as soon as the engine is back. If not, the server sends it again at once. The fourth time in a row, the engine begins without a site, and no phone can sign in. The server says so and does not send that site again, and the next change ends it | `d11`, `d12`, `d13`. engine: `a_site_that_was_saved_begins_again_although_its_mark_is_still_there`, `the_first_site_is_not_given_up_after_one_failure`, `a_saved_site_that_fails_each_time_goes_after_the_fourth` |
| Together | A database that another program holds does not end the server. One that is stuck does, and Docker starts it again | `b9`, `b10` |
| Journal | Each call gets into the database once, wherever the server is killed. If the engine is killed, only calls can be missing that ended in the moment before or that waited in memory | `d1`, `d2`, `d4` to `d6`, `d8`, `d9` |
| Journal | What is damaged or gone on the engine's disk costs only what was in it. The engine begins with the rest, and the server brings the site | `d10`. engine: `a_fault_costs_only_the_line_that_it_is_in`, `without_its_names_the_journal_begins_anew_and_removes_nothing` |
| Others | Phones by other people can call, hold, change the codec and hang up, and nothing is left. They understand it when we ask them for a change | `t1` to `t9`. The last part: `t9` |
| Front | The program in front ends TLS, says in one line who is calling, and copies bytes. A wrong name sees no certificate. Nobody holds more than a place, and no more memory than a test has counted. Whoever hangs up in the middle gives the place back at once. Whoever comes while the server is away waits for it for 5 seconds. Whoever does not read has no place any more after a minute. When a full front ends, the server has room for as many others within a second. A new certificate is used without a restart. One connection passes on only so much in a round, the kernel keeps nothing of a connection that the front has let go of, and the log never waits for whoever reads it | front: all of `tests/program.rs` and `tests/hook.rs`, and the tests beside its code. Its image and its limits: `tests/container.rs` and `tests/limits.rs`, in the job "Front image and limits". Before the real server: `b14` to `b22`, and all others of `--both` and `--disks` |
| Release | A release has no numbers that break it on purpose, and does not come without the sentence for 000. An engine with those numbers says so | calls: `numbers_that_break_something_do_not_exist`. engine: `a_fault_that_comes_again_and_again_does_not_fill_the_log`, and a step of the job "Engine faults" |

When a test fails, its message and the logs of the programs are printed, and everyone
can read them. The usernames of phones are left out. Addresses are not, but they are
those of containers, which are gone after the run.

**`run.sh` rings no real telephone.** Its containers have a network without a way to any other,
and it stops before the engine starts if there is one. A site may have a line only to a
stand-in for the provider that belongs to the same run (`check_lines` in
[`site.py`](calltest/site.py)). No suite has one yet, and the real server knows no lines. The
self-test shows that this check catches all others, and that a way out would be noticed.

**The front is the real one,** wherever the server is. It runs as it is meant to be installed:
as its own user, without rights, with 128 MB and one processor. So the tests ask the server
as a browser does, with TLS and by its name, and trust an authority that `run.sh` makes for
the run. The front says in one line where a connection comes from, and the server counts,
limits and records the tests by that address (`b2`). All tests of a run are one container and
so one client. Only the crowds, from `b14` on, are several, and in `b22` everybody in them has an
address of their own. A front takes 20 new connections in a second from one address, and a store
of 64 more, so the tests keep theirs open. While the server is away, the front holds a new
connection for 5 seconds, and lets it go then. The front for desk phones starts as well (`b15`),
but the engine has no socket for it yet.

The tests of the server itself have an engine that is made up. What only those show,
because the real one takes hours for it or cannot do it yet: the longer waits for a
site that the engine goes on failing with, a site that the engine tries again by
itself, and pushes that wake a phone.

[`races.rs`](../crates/office/tests/races.rs) says more about messages that cross
or get lost, and where each race is tested that the library rsipstack once lost.
A test that needs a repair of the engine first is marked: with `should_panic` in
`crates/office`, with `KNOWN_FAULTS` in `results.py`, and with `= still` in
[`odd_messages.txt`](calltest/odd_messages.txt). But a fault that an outsider could
use is never marked, because everyone can read this. It is repaired first, and
its test comes with the repair.

Three things take too long for every change. They run once a week, and whenever
someone starts them on GitHub. So a green check on a change says nothing about
them: a change that leaks a little with each call, or that breaks one storm in
some hundred, shows on the next Saturday at the earliest, and only once it is on
`main`, because GitHub starts nothing by the clock from any other branch. Of the
three, a change gets only the five minutes of fuzzing. Before a release, start
all three by hand on what is to be released.

- `fuzz.yml` throws bytes at each parser for an hour. On every change it is five
  minutes. What it finds is encrypted, because it can be a hole that is still
  open. The same goes for whatever else tries things at random or on purpose, when it
  fails on GitHub: `run.sh --hostile`, `crates/office`, and each test in `proptest!`,
  which [`random-tests.sh`](../.github/random-tests.sh) finds by itself. See
  [`quietly.sh`](../.github/quietly.sh). What it keeps begins with a `PROPTEST_RNG_SEED`,
  and with that a test in `proptest!` tries the same again. To try a target yourself,
  with cargo-fuzz and a nightly Rust:
  `cargo fuzz run --fuzz-dir crates/sip/fuzz whole -- -len_control=0 -max_len=9000`
- `storms.yml` runs `crates/office` with 20 times as many storms. For one test:
  `OFFICE_TIMES=20 cargo test --package office <name>`. On GitHub each run has other
  storms. To repeat one, take the `OFFICE_LUCK` that it says at the beginning.
- `long.yml` runs `tests/run.sh --long`: all 100 calls that there can be at once, with
  sound, hung up and placed again, for half an hour. The limits for sound, for the
  processor are those of `s6`. Every call has to be in the journal, and memory must not
  be larger at the end than in the middle of the time. It settles in the first seven
  minutes, so a run of less than 15 says nothing about that, and says so:
  `LONG_MINUTES=5 tests/run.sh --long`.

## Adding a test

1. Write it in `calltest/calls.py`, in `served.py` if it needs a server that does what
   the test says, or in `both.py` or `disks.py` if it needs the real one.
   Use `softphone.py` when the sound matters, and `sip.py` when the exact
   messages do. If the message could get lost or cross another one, write one in
   `crates/office` as well.
2. Give it extensions of its own in `NUMBERS`, because tests run at the same
   time. Never use an emergency number.
3. Name it in `calltest/results.py`. A test that is named there and does not run
   counts as failed.
4. Start it from `calltest/suite.py`. If it was one that waited, move its line in
   `results.py` from `LATER` to `CALLS`.
5. Prove that it can fail: break the thing it checks, and see that this test
   fails and the others do not.
