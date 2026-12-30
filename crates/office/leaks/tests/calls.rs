//! Calls and sign-ins leave nothing behind in the engine's own parts: not one piece of memory.
//!
//! Six desk phones in fine weather, always the same three pairs. What strangers send, lines,
//! pages, apps and messages are not on this path.

use std::time::Duration;

use office::{Office, PhoneId, Setup, State, TakesCalls, meter::Part};
use office_leaks::{Counts, Held, held};

#[global_allocator]
static COUNTS: Counts = Counts;

const SECOND: Duration = Duration::from_secs(1);
/// After a round, so that the next one begins while the engine still knows of the last. That is how
/// calls follow each other in an office.
const REST: Duration = Duration::from_secs(5);
/// Of three calls each.
const ROUNDS: usize = 480;
const PHONES: isize = 6;
/// Rounds. A sign-in lasts an hour, which is about as long as the whole test.
const SIGN_IN_EVERY: usize = 3;
/// What each of the three may grow by, and not by a single piece. A text or a list that a phone
/// has may still reach its size: a few bytes for each phone. A list that takes in eight bytes in
/// every second round has 640 more by then, and takes 1,024 more for them, because it doubles its
/// room. What grows by less than a byte for each call is not seen, and neither is what goes into
/// room that is already there.
///
/// `Sound` keeps its legs in tables whose order is random. Their room depends on that only once
/// there are more than a few legs at a time, which is not so here.
const ONCE: isize = 64 * PHONES;

fn is(office: &Office, phone: PhoneId, state: State) -> bool {
    office.state(phone) == Some(state)
}

fn has_ended(office: &Office, phone: PhoneId) -> bool {
    matches!(office.state(phone), None | Some(State::Ended(_)))
}

/// One call that is answered and one that the caller gives up in turns, one that the phone hangs up
/// on, and one to a phone that is busy. In every third round all phones sign in again, long before
/// they would have to. Returns what the parts hold while calls are up.
fn round(office: &mut Office, n: usize) -> [Held; 3] {
    let patience = office.patience();
    let is_answered = n.is_multiple_of(2);
    let signs_in = n.is_multiple_of(SIGN_IN_EVERY);
    let until: Vec<_> = office.phones.iter().map(|it| it.registered_until).collect();
    if signs_in {
        office.sign_in();
    }
    office.dial(0, "202");
    office.dial(2, "204");
    office.dial(4, "206");
    office.wait("two phones to ring and one to be busy", patience, |o| {
        is(o, 1, State::Ringing) && is(o, 3, State::Ringing) && has_ended(o, 4)
    });
    if is_answered {
        office.answer(1);
    } else {
        office.hang_up(0);
    }
    office.answer(3);
    office.wait("everyone to talk who is going to", patience, |o| {
        let first = match is_answered {
            true => is(o, 0, State::Talking) && is(o, 1, State::Talking),
            false => has_ended(o, 0) && has_ended(o, 1),
        };
        first && is(o, 2, State::Talking) && is(o, 3, State::Talking)
    });
    office.run(2 * SECOND);
    let during = held();
    if is_answered {
        office.hang_up(0);
    }
    office.hang_up(3);
    office.wait("all calls to end", patience, |o| {
        (0..4).all(|phone| has_ended(o, phone))
    });
    office.run(REST);
    // The office does not wait for it, because every phone is signed in already.
    for (phone, until) in office.phones.iter().zip(until) {
        assert_eq!(phone.refused_to_register, None, "in round {n}");
        let is_new = phone.registered_until > until;
        assert!(
            is_new || !signs_in,
            "a phone has not signed in again in round {n}"
        );
    }
    // These come from the three parts, and the office keeps them for the tests that ask what was
    // written down. Here they would count as held.
    office.journal.clear();
    office.told.clear();
    office.to_lines.clear();
    during
}

/// The least that one part has held in some rounds. A phone that signs in again just then holds a
/// little for a moment, and that is not in every round.
fn least(seen: &[[Held; 3]], part: usize) -> Held {
    let of_part = || seen.iter().filter_map(move |all| all.get(part));
    Held {
        bytes: of_part().map(|it| it.bytes).min().unwrap_or_default(),
        pieces: of_part().map(|it| it.pieces).min().unwrap_or_default(),
    }
}

#[test]
fn calls_leave_nothing_behind() {
    let numbers = ["201", "202", "203", "204", "205", "206"];
    assert_eq!(numbers.len(), PHONES.unsigned_abs());
    let setup = Setup {
        extensions: numbers.map(|number| (number, 1)).into(),
        ..Setup::default()
    };
    let mut office = setup.open();
    let busy = office.phones.get_mut(5).expect("six phones");
    busy.habits.takes_calls = TakesCalls::Never(486);
    office.sign_in();
    let before = held();
    let mut seen = Vec::new();
    for n in 0..ROUNDS {
        let during = round(&mut office, n);
        // Whoever takes the mark off the work of a part finds out here: each of them needs
        // something for a call that it did not need before.
        for (part, (before, during)) in Part::ALL.into_iter().zip(before.into_iter().zip(during)) {
            assert!(
                during.pieces > before.pieces,
                "{part:?} holds nothing more during calls: {before:?} before, {during:?} with them"
            );
        }
        seen.push(held());
    }
    assert_eq!(office.wrong(), Vec::<String>::new());
    // The first third is for tables that grow to their size, and for what is kept for a while.
    let (_, later) = seen.split_at(ROUNDS / 3);
    let (middle, last) = later.split_at(ROUNDS / 3);
    let mut left = Vec::new();
    for (n, part) in Part::ALL.into_iter().enumerate() {
        // For whoever has to find what grows.
        let steps: Vec<_> = seen.chunks(ROUNDS / 12).map(|it| least(it, n)).collect();
        let steps: Vec<_> = steps.iter().map(|it| (it.bytes, it.pieces)).collect();
        println!(
            "{part:?}, bytes and pieces, the least of each {} rounds: {steps:?}",
            ROUNDS / 12
        );
        let (middle, last) = (least(middle, n), least(last, n));
        assert!(middle.bytes > 10_000, "nothing of {part:?} is counted");
        if last.bytes > middle.bytes + ONCE || last.pieces > middle.pieces {
            left.push(format!(
                "{part:?}: {} bytes in {} pieces",
                last.bytes - middle.bytes,
                last.pieces - middle.pieces
            ));
        }
    }
    // First, because an office that ends with a panic says everything that happened in it.
    office.close();
    assert!(
        left.is_empty(),
        "the parts hold more in the last {0} rounds than in the {0} before them: {left:?}",
        ROUNDS / 3
    );
}
