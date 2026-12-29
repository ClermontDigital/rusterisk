//! What happens when messages cross or get lost at the worst moment.
//!
//! | | Race | Here, unless another file is named |
//! |---|---|---|
//! | R1 | An offer that comes late | `office/rounds.rs`: `a_late_offer_in_the_first_invite`, `a_late_offer_during_a_call`. With its `ACK` lost: `r5_*` |
//! | R2 | Both sides offer at once | `office/rounds.rs`: `both_want_something_at_once`, `both_have_their_answers_soon`, `an_offer_that_never_left_counts_as_well` |
//! | R3 | An answer crosses our `CANCEL` | `office/calls.rs`: `a2f_the_caller_gives_up_as_the_phone_answers`, `a2g_the_answer_comes_as_the_time_runs_out` |
//! | R4 | Two phones answer | `office/calls.rs`: `a2h_three_phones_and_two_answer_at_once` |
//! | R5 | The `ACK` or the 200 is lost | `r5_*`, `a_change_right_after_the_answer`, `a_change_right_after_another_one` |
//! | R6 | Hold and resume, 1,000 times, with packets of another length now and then | `r6_hold_and_resume_a_thousand_times` |
//! | R7 | `BYE` from both sides at once | `r7_both_hang_up_a_moment_apart`, `hanging_up_right_after_the_answer` |
//!
//! The library rsipstack (MIT) has a long list of races that it once lost. This is what became of
//! each group of them here. `sip` stands for the tests in `crates/sip/src/tests`, and `sound` and
//! `calls` for those of these crates.
//!
//! | Race there | Here |
//! |---|---|
//! | `test_accept_before_handle` | Cannot happen: the exchange hears of a call before it can answer it, and one thread does both |
//! | `test_ack_answer` | R1; sip: `a_caller_who_wants_our_offer`, `a_phone_that_wants_our_offer` |
//! | `test_bye_during_ack` | `hanging_up_right_after_the_answer`; sip: `a_phone_hangs_up_before_we_know_that_it_has_answered`, `the_end_before_the_ack_waits_for_it`, `the_end_before_an_ack_that_never_comes` |
//! | `test_cancel_2xx_race` | R3; sip: `an_answer_crosses_our_cancel`, `a_late_answer_after_our_cancel_still_gets_its_bye_repeated`, `the_end_before_the_first_reply_waits_for_it`, `the_end_before_a_phone_that_never_replies` |
//! | `test_cancel_destination`, `cancel_connection` | sip: `a_phone_that_changes_its_port`, `a_phone_that_has_just_moved_rings_where_it_is_now`. A leg has one address for everything, and names are never looked up |
//! | `test_cseq_concurrency` | Cannot happen: a leg counts its own requests, in one thread. The made-up phones check every number |
//! | `test_forked_2xx_bye`, `test_forked_2xx_ack`, `fork_ack_cache` | sip: `two_phones_behind_one_address_answer`, `a_hundred_phones_behind_one_address_answer` |
//! | `test_in_dialog_provisional` | sip: `a_phone_that_does_not_come_to_an_end_with_our_offer` |
//! | `test_info_during_waitack` | `a_change_right_after_the_answer`, `a_change_right_after_another_one`; sip: `an_offer_while_the_last_one_has_no_answer`, `a_request_that_we_do_not_know` |
//! | `test_invite_overlap` | R2; sip: `an_offer_while_the_last_one_has_no_answer`, `offers_wait_in_order_and_not_too_many`, `our_offer_waits_until_the_call_has_begun`, `offers_that_wait_for_a_lost_ack_meet_one_of_the_phone` |
//! | `test_reinvite_control` | `office/rounds.rs`: `someone_hangs_up_during_a_change`; sip: `a_phone_takes_its_offer_back`, `the_end_while_our_offer_is_out`, `the_end_before_the_phone_confirms_a_round` |
//! | `test_remote_cseq`, `dialog_remote_cseq` | sip: `an_offer_with_an_old_number`, `an_ack_for_another_request_is_none` |
//! | `test_state_after_terminated`, `test_dialog_states` | sip: `a_dead_leg_stays_dead`. The referee of this crate fails every test in which a part speaks of a leg that is over |
//! | `test_target_refresh` | sip: `a_phone_that_says_anew_where_it_is`, `a_request_from_another_port_moves_the_call` |
//! | `test_uas_ack_timeout`, `test_server_invite_ack` | `r5_nobody_ever_confirms`; sip: `an_answer_is_repeated_until_the_phone_knows`, `an_ack_that_never_comes`, `a_phone_that_never_confirms_a_round`, `a_new_offer_shows_that_our_last_answer_arrived` |
//! | `test_accepted_lifecycle`, `test_auto_ack_2xx` | `r5_a_message_is_lost_a_few_times`; sip: `a_repeated_200_gets_the_ack_again` |
//! | `test_ack_flow_reuse` | sip: `a_repeat_from_another_port_is_the_same_call`. A reply goes to where its request came from |
//! | `test_matching`, `dialog_registry_identity` | sip: `nobody_else_can_end_a_call`, `nobody_else_can_change_a_call`, `an_older_phone_answers_without_a_tag` |
//! | `test_non_invite_retransmissions`, `test_transaction_states` | sip: `waits_get_longer_as_the_rfc_says`, `a_bye_that_nobody_answers`, `timers_that_come_late_do_not_lose_the_bye` |
//! | `test_provisional_responses` | sip: `the_caller_is_told_several_times_that_a_phone_rings` |
//! | `test_server_cancel` | sip: `the_caller_gives_up`, `giving_up_after_the_answer_changes_nothing`, `giving_up_a_call_that_is_not_there` |
//! | `test_server_invite_drop` | sip: `a_refusal_that_nobody_confirms`, `a_fault_ends_one_leg_and_leaves_nothing_of_it`. Nothing here is cleaned up by being dropped |
//! | Deadlocks between two threads | Cannot happen: `sip`, `calls` and `sound` have no locks and no threads |
//! | `PRACK`, `UPDATE`, `REFER`, `SUBSCRIBE`, session timers | We do not say that we can do any of these, and refuse them with 405; sip: `a_request_that_we_do_not_know` |
//! | TCP, TLS and WebSocket, connections that break | Nothing here has a connection yet. Desk phones use UDP |

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::{cell::Cell, rc::Rc, time::Duration};

use office::{
    End, Office, Open, PhoneId, Setup, State, Way, Weather,
    message::Start,
    phone::{Change, Direction},
    talk::{ALAW, ULAW},
};

// The other tests need more of it.
#[allow(dead_code)]
#[path = "office/common.rs"]
mod common;

use crate::common::{SECOND, both_talk, check_sound, close, connect, has_ended, is, open};

const PHONES: [PhoneId; 2] = [0, 1];
/// Whoever waits for an `ACK`, or for a reply to an `INVITE`, does so for 32 seconds.
const GIVE_UP: Duration = Duration::from_secs(33);

/// Which message gets lost.
#[derive(Debug, Clone, Copy)]
struct Target {
    way: Way,
    /// `BYE` for the request, `200 BYE` for its answer.
    what: &'static str,
}

const fn target(way: Way, what: &'static str) -> Target {
    Target { way, what }
}

/// Loses the first copies of it, as many as `copies` says. The result counts them.
fn lose(office: &mut Office, target: Target, copies: u32) -> Rc<Cell<u32>> {
    let lost = Rc::new(Cell::new(0));
    let count = Rc::clone(&lost);
    // The `ACK` for a refusal looks the same, and has nothing to do with a call.
    let mut refused = None;
    office.lose(move |way, message| {
        let number = message.cseq().map(|(number, _)| number);
        let what = match &message.start {
            Start::Request { method, .. } => method.clone(),
            Start::Reply { code: 300.., .. } => {
                refused = number;
                return false;
            }
            Start::Reply { code, .. } => format!("{code} {}", message.method()),
        };
        let is_it = way == target.way && what == target.what;
        if !is_it || count.get() >= copies || (what == "ACK" && refused == number) {
            return false;
        }
        count.set(count.get() + 1);
        true
    });
    lost
}

fn office_with(seed: u64) -> Office {
    open(Setup {
        seed,
        // For one call only, so that nobody can get another one while something is left of it.
        sound_legs: 2,
        ..Setup::default()
    })
}

/// 101 dials 102, and that phone rings.
fn ring(office: &mut Office) {
    office.dial(0, "102");
    office.wait("the phone to ring", SECOND, |o| is(o, 1, State::Ringing));
}

/// What each of them sends.
fn codecs(office: &Office) -> [u8; 2] {
    PHONES.map(|phone| office.call(phone).unwrap().voice.as_ref().unwrap().codec)
}

/// How many milliseconds this phone hears in a packet of the other one.
fn length(office: &Office, who: PhoneId) -> u32 {
    let ear = &office.call(who).unwrap().ear;
    ear.heard[&(1 - who as u16)].length
}

fn wants(office: &mut Office, who: PhoneId, change: Change) {
    office.do_with(who, |phone, now| phone.offer_again(now, 0, change));
}

fn wait_for_replies(office: &mut Office, who: PhoneId, limit: Duration, codes: &[u16]) {
    office.wait(format!("{codes:?} for phone {who}"), limit, |o| {
        o.call(who).unwrap().later_offers == codes
    });
}

fn both_are_free(office: &mut Office, limit: Duration) {
    office.wait("both to be free", limit, |o| {
        PHONES.iter().all(|phone| has_ended(o, *phone))
    });
    office.wait("legs and sound to be free", limit, Office::is_free);
}

/// What says yes to an `INVITE`, and what says that this has arrived.
const YES: [Target; 4] = [
    target(Way::From(1), "200 INVITE"),
    target(Way::To(1), "ACK"),
    target(Way::To(0), "200 INVITE"),
    target(Way::From(0), "ACK"),
];

/// They are lost once, twice or four times, when a call begins and when it changes. A phone that
/// wants longer packets makes the office ask the other one, so each of the four has its turn.
#[test]
fn r5_a_message_is_lost_a_few_times() {
    for (n, lost) in YES.into_iter().enumerate() {
        for copies in [1, 2, 4] {
            for offers_late in [false, true] {
                let mut office = office_with(n as u64);
                office.phones[0].habits.offers_late = offers_late;
                let count = lose(&mut office, lost, copies);
                ring(&mut office);
                office.answer(1);
                // The fourth copy comes after 3.5 seconds, and the fifth after 7.5.
                office.wait("both to talk", 8 * SECOND, |o| both_talk(o, 0, 1));
                office.wait("sound for both", 8 * SECOND, |o| {
                    o.heard(0, 1) > 0 && o.heard(1, 0) > 0
                });
                // An `ACK` can get lost while both talk already.
                office.run(8 * SECOND);
                assert_eq!(count.get(), copies, "{lost:?} of the call");
                check_sound(&mut office, 0, 1, Weather::Fine);

                let count = lose(&mut office, lost, copies);
                office.phones[0].habits.length = 40;
                wants(&mut office, 0, Change::GoOn);
                wait_for_replies(&mut office, 0, 16 * SECOND, &[200]);
                office.run(8 * SECOND);
                assert_eq!(count.get(), copies, "{lost:?} of the change");
                check_sound(&mut office, 0, 1, Weather::Fine);
                assert_eq!(length(&office, 0), 40, "{lost:?}");
                assert_eq!(office.open_now().rounds, 0);
                close(office);
            }
        }
    }
}

/// None of them ever arrives. Then the call ends, and nothing is left of it.
#[test]
fn r5_nobody_ever_confirms() {
    for lost in YES {
        for (is_change, offers_late) in [(false, false), (false, true), (true, false)] {
            let mut office = office_with(1);
            office.phones[0].habits.offers_late = offers_late;
            if is_change {
                assert!(connect(&mut office, 0, "102", 1));
                office.run(SECOND);
            } else {
                ring(&mut office);
            }
            let count = lose(&mut office, lost, u32::MAX);
            if is_change {
                office.phones[0].habits.length = 40;
                wants(&mut office, 0, Change::GoOn);
            } else {
                office.answer(1);
            }
            let what = format!("{lost:?}, a change: {is_change}, a late offer: {offers_late}");
            office.wait(&what, 2 * GIVE_UP, |o| {
                PHONES.iter().all(|phone| has_ended(o, *phone)) && o.is_free()
            });
            assert!(count.get() > 3, "{what}: lost {} times", count.get());
            close(office);
        }
    }
}

/// The `ACK` of the caller never arrives. Until the call ends it has its sound, and it ends 32
/// seconds after it was taken (RFC 3261, 13.3.1.4), for both.
#[test]
fn r5_a_call_that_the_caller_never_confirms_has_its_sound_for_32_seconds() {
    let mut office = office_with(1);
    ring(&mut office);
    let count = lose(&mut office, target(Way::From(0), "ACK"), u32::MAX);
    office.answer(1);
    office.wait("both to talk", SECOND, |o| both_talk(o, 0, 1));
    for _ in 0..3 {
        check_sound(&mut office, 0, 1, Weather::Fine);
    }
    office.run(SECOND);
    assert!(both_talk(&office, 0, 1), "it has ended too early");
    office.run(2 * SECOND);
    for phone in PHONES {
        let end = office.state(phone);
        assert_eq!(end, Some(State::Ended(End::HungUpThere)), "{phone}");
    }
    assert!(count.get() > 3, "lost {} times", count.get());
    close(office);
}

/// Our 200 to a change is lost, and the phone hangs up. Its `INVITE` still needs that reply (15.1.2),
/// or it waits until it gives up.
#[test]
fn r5_the_reply_to_a_change_is_lost_and_the_call_ends() {
    for change in [Change::Hold, Change::Ask] {
        let mut office = office_with(2);
        assert!(connect(&mut office, 0, "102", 1));
        office.run(SECOND);
        let count = lose(&mut office, YES[2], 1);
        wants(&mut office, 0, change);
        office.wait("the 200 to be lost", SECOND, |_| count.get() == 1);
        office.hang_up(0);
        office.run(GIVE_UP);
        let codes = &office.call(0).unwrap().later_offers;
        assert_eq!(*codes, [200], "the INVITE never had its reply");
        close(office);
    }
}

/// How often we have asked this phone for a change, and it said yes.
fn asked(office: &Office, phone: PhoneId) -> u32 {
    office.call(phone).unwrap().changes
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wish {
    Hold,
    /// Only this one of the codecs that the answer has named, as many phones do.
    Keep(u8),
    LongerPackets,
}

/// The call is a few milliseconds old, and one of them asks for something, perhaps before the `ACK`
/// of the answer has arrived. Only if it wants longer packets, we have to ask the other phone as
/// well.
#[test]
fn a_change_right_after_the_answer() {
    let losses = [None, Some(YES[1]), Some(YES[3])];
    let wishes = [
        Wish::Hold,
        Wish::Keep(ALAW),
        Wish::Keep(ULAW),
        Wish::LongerPackets,
    ];
    let cases = PHONES.map(|who| wishes.map(|wish| (who, wish)));
    for (who, wish) in cases.concat() {
        for (n, lost) in (0..13).flat_map(|n| losses.map(|lost| (n, lost))) {
            let mut office = office_with(n);
            office.phones[1].habits.answers_all = true;
            ring(&mut office);
            if let Some(lost) = lost {
                lose(&mut office, lost, 1);
            }
            office.answer(1);
            office.run(Duration::from_millis(n));
            let habits = &mut office.phones[who].habits;
            match wish {
                Wish::Hold => {}
                Wish::Keep(codec) => habits.codecs = vec![codec],
                Wish::LongerPackets => habits.length = 40,
            }
            let change = match wish {
                Wish::Hold => Change::Hold,
                _ => Change::GoOn,
            };
            wants(&mut office, who, change);
            let what = format!("phone {who} wants {wish:?} after {n} ms, {lost:?}");
            // While the other side waits for that `ACK`, it may ask for a little patience.
            office.wait(format!("a yes, {what}"), 16 * SECOND, |o| {
                o.call(who).unwrap().later_offers.last() == Some(&200)
            });
            office.run(2 * SECOND);
            let ways = PHONES.map(|phone| office.call(phone).unwrap().terms.way);
            assert_eq!(ways[1 - who], Direction::BOTH, "{what}");
            assert_eq!(office.open_now().rounds, 0, "{what}");
            let times = u32::from(wish == Wish::LongerPackets);
            assert_eq!(asked(&office, who), 0, "{what}");
            assert_eq!(asked(&office, 1 - who), times, "{what}");
            if wish == Wish::Hold {
                assert_eq!(ways[who], Direction::SENDS, "{what}");
                wants(&mut office, who, Change::GoOn);
                office.run(2 * SECOND);
            } else {
                assert_eq!(ways[who], Direction::BOTH, "{what}");
            }
            check_sound(&mut office, 0, 1, Weather::Fine);
            if let Wish::Keep(codec) = wish {
                // The other one goes on with what it has: the caller with the first codec of the
                // answer, and the phone that has answered with the last.
                let mut expected = [ALAW, ULAW];
                expected[who] = codec;
                assert_eq!(codecs(&office), expected, "{what}");
            }
            assert_eq!(length(&office, who), 20 + 20 * times, "{what}");
            close(office);
        }
    }
}

/// The phone wants the next thing as soon as it has its answer. So the office gets that together
/// with the `ACK`, or before it if that is lost, and stops repeating the first answer. Only if that
/// `ACK` would bring what the phone answers to our offer, the phone has to ask again (14.2).
#[test]
fn a_change_right_after_another_one() {
    let turns = [
        (Change::Hold, Change::GoOn),
        (Change::GoOn, Change::Hold),
        (Change::Hold, Change::Hold),
        (Change::Hold, Change::Ask),
        (Change::Ask, Change::Hold),
    ];
    for who in PHONES {
        for (copies, (first, second)) in [0, 1].into_iter().flat_map(|n| turns.map(|t| (n, t))) {
            let mut office = office_with(4);
            assert!(connect(&mut office, 0, "102", 1));
            office.run(SECOND);
            let count = lose(&mut office, target(Way::From(who), "ACK"), copies);
            wants(&mut office, who, first);
            wants(&mut office, who, second);
            let what = format!("phone {who}: {first:?}, {second:?}, {copies} lost");
            if (first, copies) == (Change::Ask, 1) {
                wait_for_replies(&mut office, who, SECOND, &[200, 500]);
                // As long as the 500 says.
                office.run(2 * SECOND);
                wants(&mut office, who, second);
                wait_for_replies(&mut office, who, SECOND, &[200, 500, 200]);
            } else {
                wait_for_replies(&mut office, who, SECOND, &[200, 200]);
            }
            office.run(8 * SECOND);
            assert_eq!(count.get(), copies, "{what}");
            let ways = PHONES.map(|phone| office.call(phone).unwrap().terms.way);
            assert_eq!(ways[1 - who], Direction::BOTH, "{what}");
            assert_eq!(office.open_now().rounds, 0, "{what}");
            if second == Change::Hold {
                assert_eq!(ways[who], Direction::SENDS, "{what}");
            }
            if second == Change::GoOn {
                assert_eq!(ways[who], Direction::BOTH, "{what}");
                check_sound(&mut office, 0, 1, Weather::Fine);
            }
            close(office);
        }
    }
}

/// Afterwards there is as much of everything as before. In every third turn, the phone wants packets
/// of another length as well. Only then we ask the other phone.
#[test]
fn r6_hold_and_resume_a_thousand_times() {
    const TIMES: usize = 1000;
    let mut office = office_with(6);
    assert!(connect(&mut office, 0, "102", 1));
    office.run(SECOND);
    let before = office.open_now();
    let one_call = Open {
        legs: [2; 2],
        with_sound: 2,
        rounds: 0,
    };
    assert_eq!(before, one_call);
    let mut times_asked = [0; 2];
    for turn in 0..TIMES {
        // One holds the call, then the other one, and now and then both.
        let who = turn % 2;
        let both = turn % 5 == 0;
        if turn % 3 == 0 {
            let length = &mut office.phones[who].habits.length;
            *length = 60 - *length;
            times_asked[1 - who] += 1;
        }
        for change in [Change::Hold, Change::GoOn] {
            for who in [Some(who), both.then_some(1 - who)].into_iter().flatten() {
                wants(&mut office, who, change);
                // More than 20 requests a second are too many, for each phone.
                office.run(Duration::from_millis(150));
            }
        }
    }
    office.run(2 * SECOND);
    assert_eq!(PHONES.map(|phone| asked(&office, phone)), times_asked);
    for who in PHONES {
        let codes = &office.call(who).unwrap().later_offers;
        // Its own turns, and one in five of the others.
        assert_eq!(codes.len(), TIMES + TIMES / 5, "phone {who}");
        assert!(codes.iter().all(|code| *code == 200), "phone {who}");
    }
    assert_eq!(office.open_now(), before);
    check_sound(&mut office, 0, 1, Weather::Fine);
    for who in PHONES {
        assert_eq!(length(&office, who), office.phones[who].habits.length);
    }
    office.hang_up(0);
    both_are_free(&mut office, SECOND);
    let nothing = Open {
        legs: [0; 2],
        with_sound: 0,
        rounds: 0,
    };
    assert_eq!(office.open_now(), nothing);
    // The two ports are free again as well, because there are no others.
    assert!(connect(&mut office, 1, "101", 0));
    check_sound(&mut office, 0, 1, Weather::Fine);
    close(office);
}

/// A quarter of a millisecond later each time, until the second one has always heard of it before.
/// Each of the messages is lost once.
#[test]
fn r7_both_hang_up_a_moment_apart() {
    const TIMES: u32 = 33;
    let mut losses = vec![None];
    for phone in PHONES {
        for way in [Way::From(phone), Way::To(phone)] {
            losses.extend(["BYE", "200 BYE"].map(|what| Some(target(way, what))));
        }
    }
    let mut lost_something = 0;
    for n in 0..TIMES {
        for lost in &losses {
            let mut office = office_with(n.into());
            assert!(connect(&mut office, 0, "102", 1));
            office.run(SECOND);
            let count = lost.map(|lost| lose(&mut office, lost, 1));
            let first = usize::from(n % 2 == 1);
            office.hang_up(first);
            office.run(n * Duration::from_micros(250));
            office.hang_up(1 - first);
            both_are_free(&mut office, SECOND);
            // Some of it is still under way.
            close(office);
            lost_something += count.map_or(0, |count| count.get());
        }
    }
    // Each time, the first phone says it and gets an answer, and so does either the other phone or
    // the office. If there are more, those two have crossed as well.
    assert!(
        lost_something > 4 * TIMES,
        "only {lost_something} were lost"
    );
}

/// The caller may be ringing still, or know of the answer while the office does not know that.
#[test]
fn hanging_up_right_after_the_answer() {
    let losses = [None, Some(YES[1]), Some(YES[2]), Some(YES[3])];
    for who in PHONES {
        for (n, lost) in (0..13).flat_map(|n| losses.map(|lost| (n, lost))) {
            let mut office = office_with(n);
            ring(&mut office);
            if let Some(lost) = lost {
                lose(&mut office, lost, 1);
            }
            office.answer(1);
            office.run(Duration::from_millis(n));
            office.hang_up(who);
            both_are_free(&mut office, 3 * SECOND);
            close(office);
        }
    }
}

/// Whoever says "hello" at once is heard. The answer goes to the caller and the two are connected at
/// the same time, in two threads, and here each of them can be 3 ms behind. A packet from a caller on
/// the same network can win against that, but the one after it cannot.
#[test]
fn the_first_sound_of_a_caller() {
    let mut missed = [0; 2];
    for seed in 0..200 {
        let mut office = office_with(seed);
        assert!(connect(&mut office, 0, "102", 1));
        office.run(SECOND);
        for (listener, speaker) in [(1, 0), (0, 1)] {
            let ear = &office.call(listener).unwrap().ear;
            let first = ear.heard[&(speaker as u16)].missed_at_first;
            assert!(
                first <= 1,
                "{first} packets of phone {speaker} came to nobody"
            );
            missed[speaker] += first;
        }
        close(office);
    }
    println!("of 200 callers, {} missed their first packet", missed[0]);
    println!("of 200 phones that answered, {}", missed[1]);
}
