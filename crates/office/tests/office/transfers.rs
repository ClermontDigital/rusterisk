//! Somebody gives their call to somebody else. Whoever is left over must never be lost, and hears
//! something from the office until somebody takes the call.

use std::{collections::BTreeSet, time::Duration};

use link::{Entry, Party, Site};
use office::{
    End, GivenAway, Habits, Office, Phone, PhoneId, Setup, State, TakesCalls, Weather, Who,
    phone::Change,
    talk::{ALAW, ULAW},
};

use crate::common::{
    SECOND, both_talk, check_sound, close, connect, has_ended, has_left_a_message, in_all_weathers,
    is, open_with, speaks_after_the_tone, takes_messages,
};

const NUMBERS: [&str; 4] = ["101", "102", "103", "104"];

/// What phones do differently when they give a call away. Between them, the seeds have all of it.
fn habits(seed: u64) -> Habits {
    let wants_no_news = seed % 4 == 3;
    let given_away = match seed % 3 {
        0 => GivenAway::Waits,
        1 => GivenAway::HangsUp,
        // It would wait for something that it does not want.
        _ if wants_no_news => GivenAway::HangsUp,
        _ => GivenAway::HangsUpAfterNews,
    };
    Habits {
        given_away,
        wants_no_news,
        swaps_tags: seed % 5 == 4,
        keeps_challenge: seed % 2 == 1,
        forgets_at_once: seed % 7 == 6,
        ..Habits::default()
    }
}

/// Four extensions with a phone each.
fn open(given: Setup) -> Office {
    let habits = habits(given.seed);
    let extensions = NUMBERS.map(|number| (number, 1)).to_vec();
    let given = Setup {
        extensions,
        ..given
    };
    open_with(given, |office| {
        for phone in &mut office.phones {
            phone.habits = habits.clone();
        }
    })
}

/// Everybody talks before the weather gets worse. Then 101 and 102 do.
fn talking(given: Setup) -> Office {
    let fine = Setup {
        weather: Weather::Fine,
        ..given
    };
    let mut office = open(fine);
    assert!(connect(&mut office, 0, "102", 1));
    office.run(SECOND);
    office
}

/// The one who gives the call away, and the one who is left over. Either of them has called.
fn who(seed: u64) -> (PhoneId, PhoneId) {
    match seed % 2 {
        0 => (0, 1),
        _ => (1, 0),
    }
}

/// Gives this call away, and waits for what the office says. Whoever does that before the office
/// knows that they have its answer has to do it again. `None`: the call was over before any reply.
pub fn give(
    office: &mut Office,
    giver: PhoneId,
    call: usize,
    how: impl Fn(&mut Phone, Duration),
) -> Option<u16> {
    let patience = office.patience();
    let last = move |office: &Office| {
        let it = &office.phone(giver).calls[call];
        let last = it.transfers.last().cloned();
        (last, matches!(it.state, State::Ended(_)))
    };
    loop {
        office.do_with(giver, &how);
        office.wait("a reply about the transfer", patience, |office| {
            let (transfer, has_ended) = last(office);
            has_ended || transfer.is_none_or(|it| it.code.is_some() || it.has_news)
        });
        let (transfer, has_ended) = last(office);
        let transfer = transfer?;
        match transfer.code {
            Some(500) if !has_ended => office.run(2 * SECOND),
            code => return if transfer.has_news { Some(202) } else { code },
        }
    }
}

/// In a storm, the reply can be missing, or the call was over before a copy of the request came.
fn is_taken(code: Option<u16>, weather: Weather) {
    let is_right = match weather {
        Weather::Fine => code == Some(202),
        Weather::EveryThird => matches!(code, None | Some(202 | 481)),
        Weather::Storm => code != Some(403),
    };
    assert!(is_right, "{weather:?}: {code:?}");
}

/// Whoever is left over hears a tone or music until the next one answers, and then the two talk.
/// `false` if a storm was in the way.
pub fn waits_and_talks(
    office: &mut Office,
    left: impl Into<Who>,
    next: impl Into<Who>,
    weather: Weather,
) -> bool {
    let (left, next) = (left.into(), next.into());
    let patience = office.patience();
    office.wait("the next one to ring", patience, |office| {
        is(office, next, State::Ringing) || has_ended(office, left)
    });
    if !is(office, next, State::Ringing) {
        return false;
    }
    let before = office.heard_recording(left);
    office.run(3 * SECOND);
    let least = match (left, weather) {
        // Between two tones there is silence, and at the end of a line that counts as nothing.
        (Who::Outside(_), Weather::Storm) => 0,
        (Who::Outside(_), _) => 20,
        (_, Weather::Fine) => 145,
        (_, Weather::EveryThird) => 90,
        (_, Weather::Storm) => 30,
    };
    if weather == Weather::Storm {
        // The office may not know yet where this phone listens, if that was in what got lost.
        office.wait("some music", patience, |office| {
            let has_heard = office.heard_recording(left) - before >= least;
            has_heard || has_ended(office, left) || !is(office, next, State::Ringing)
        });
        if !is(office, next, State::Ringing) {
            return false;
        }
    }
    if has_ended(office, left) {
        return false;
    }
    let heard = office.heard_recording(left) - before;
    assert!(heard >= least, "{left:?} has heard {heard} of 150 packets");
    office.answer(next);
    hear_each_other(office, left, next)
}

/// `false` if a storm was in the way.
fn hear_each_other(office: &mut Office, a: impl Into<Who>, b: impl Into<Who>) -> bool {
    let (a, b) = (a.into(), b.into());
    let before = [office.heard(a, b), office.heard(b, a)];
    let patience = office.patience();
    let do_so = move |office: &Office| {
        let now = [office.heard(a, b), office.heard(b, a)];
        both_talk(office, a, b) && now.iter().zip(before).all(|(now, before)| *now > before)
    };
    office.wait("the two to hear each other", patience, |office| {
        do_so(office) || has_ended(office, a) || has_ended(office, b)
    });
    do_so(office)
}

/// Whoever has given it away is out of it, whichever of the two has hung up.
fn is_out(office: &mut Office, giver: PhoneId, weather: Weather) {
    office.run(match weather {
        Weather::Fine => 2 * SECOND,
        _ => 20 * SECOND,
    });
    for call in &office.phone(giver).calls {
        let is_over = matches!(
            call.state,
            State::Ended(End::HungUpHere | End::HungUpThere | End::Cancelled)
        );
        assert!(is_over || weather == Weather::Storm, "{:?}", call.state);
    }
}

/// Who has had the call after whom, by their numbers. The first one has just answered.
fn answers(office: &Office) -> Vec<(String, Option<String>)> {
    let number = |party: &Party| match party {
        Party::Extension { number, .. } => number.as_str().to_owned(),
        other => format!("{other:?}"),
    };
    let entries = office.journal.iter().filter_map(|(_, entry)| match entry {
        Entry::Answered { by, instead_of, .. } => {
            Some((number(by), instead_of.as_ref().map(number)))
        }
        _ => None,
    });
    entries.collect()
}

fn calls(office: &Office) -> usize {
    let is_new = |entry: &Entry| matches!(entry, Entry::Began { .. });
    let entries = office.journal.iter().map(|(_, entry)| entry);
    entries.filter(|entry| is_new(entry)).count()
}

#[test]
fn a_call_goes_to_somebody_else() {
    in_all_weathers(|given| {
        let (weather, seed) = (given.weather, given.seed);
        let (giver, left) = who(seed);
        let mut office = open(given);
        let mut is_good = connect(&mut office, 0, "102", 1);
        if is_good {
            let code = give(&mut office, giver, 0, |it, now| it.transfer(now, 0, "103"));
            is_taken(code, weather);
            is_good = waits_and_talks(&mut office, left, 2, weather);
        }
        if is_good {
            check_sound(&mut office, left, 2, weather);
            is_out(&mut office, giver, weather);
            let instead_of = Some(NUMBERS[giver].to_owned());
            let wanted = [("102".to_owned(), None), ("103".to_owned(), instead_of)];
            assert_eq!(answers(&office), wanted);
            assert_eq!(calls(&office), 1);
        }
        close(office);
        is_good
    });
}

/// It goes through every hand, and then back to one who had it before.
#[test]
fn a_call_goes_from_one_to_the_next() {
    for (weather, seeds) in [(Weather::Fine, 12), (Weather::EveryThird, 24)] {
        for seed in 0..seeds {
            let mut office = open(Setup {
                weather,
                seed,
                ..Setup::default()
            });
            assert!(connect(&mut office, 0, "102", 1), "{seed}");
            for (giver, next) in [(1, 2), (2, 3), (3, 1), (1, 3)] {
                let call = office.phone(giver).calls.len() - 1;
                let number = NUMBERS[next];
                let how = |it: &mut Phone, now| it.transfer(now, call, number);
                is_taken(give(&mut office, giver, call, how), weather);
                assert!(waits_and_talks(&mut office, 0, next, weather), "{seed}");
            }
            check_sound(&mut office, 0, 3, weather);
            assert_eq!((answers(&office).len(), calls(&office)), (5, 1));
            close(office);
        }
    }
}

/// Each of them says its own about sound, so whoever is new needs other words than the one before.
#[test]
fn whatever_the_phones_can_the_next_two_hear_each_other() {
    let another = |kind: u64, habits: Habits| match kind {
        0 => habits,
        1 => Habits {
            codecs: vec![ULAW],
            ..habits
        },
        2 => Habits {
            codecs: vec![ALAW],
            length: 40,
            ..habits
        },
        3 => Habits {
            offers_late: true,
            ..habits
        },
        _ => Habits {
            codecs: vec![ULAW, ALAW],
            answers_all: true,
            has_keys: false,
            ..habits
        },
    };
    in_all_weathers(|given| {
        let (weather, seed) = (given.weather, given.seed);
        let (giver, left) = who(seed);
        let given = Setup {
            extensions: vec![("101", 1), ("102", 1), ("103", 1)],
            ..given
        };
        let mut office = open_with(given, |office| {
            for (phone, kind) in office.phones.iter_mut().zip([seed / 2, seed / 3, seed]) {
                phone.habits = another(kind % 5, habits(seed));
            }
        });
        // Two of them may want something of a phone at the same moment.
        office.offers_may_cross = true;
        let mut is_good = connect(&mut office, 0, "102", 1);
        if is_good {
            let code = give(&mut office, giver, 0, |it, now| it.transfer(now, 0, "103"));
            is_taken(code, weather);
            is_good = waits_and_talks(&mut office, left, 2, weather);
        }
        if is_good {
            // What they have to tell the phones is over by then.
            office.run(5 * SECOND);
            is_good = hear_each_other(&mut office, left, 2);
        }
        close(office);
        is_good
    });
}

/// Holds the first call, and asks a colleague. Then the two others talk.
#[test]
fn somebody_joins_their_two_calls() {
    in_all_weathers(|given| {
        let (weather, seed) = (given.weather, given.seed);
        let (giver, left) = who(seed);
        let mut office = talking(given);
        let holds = [Change::Hold, Change::Pause][(seed / 2) as usize % 2];
        office.do_with(giver, |it, now| it.offer_again(now, 0, holds));
        office.run(SECOND);
        assert!(connect(&mut office, giver, "103", 2));
        office.run(SECOND);

        office.weather(weather);
        // It can ask for that in either of the two.
        let (call, other) = if seed % 4 < 2 { (0, 1) } else { (1, 0) };
        let how = |it: &mut Phone, now| it.join(now, call, other);
        is_taken(give(&mut office, giver, call, how), weather);
        let is_good = hear_each_other(&mut office, left, 2);
        if is_good {
            check_sound(&mut office, left, 2, weather);
            is_out(&mut office, giver, weather);
            assert_eq!(calls(&office), 2);
            let entries = office.journal.iter();
            let joined = entries.filter(|(_, entry)| matches!(entry, Entry::Joined { .. }));
            assert_eq!(joined.count(), 1);
            let (by, instead_of) = answers(&office).pop().unwrap();
            assert!([NUMBERS[left], "103"].contains(&&*by), "{by}");
            assert_eq!(instead_of.as_deref(), Some(NUMBERS[giver]));
        }
        close(office);
        is_good
    });
}

/// They do not wait until the colleague answers. Whoever is left over waits in their place.
#[test]
fn somebody_joins_a_call_that_still_rings() {
    in_all_weathers(|given| {
        let (weather, seed) = (given.weather, given.seed);
        let (giver, left) = who(seed);
        let mut office = talking(given);
        office.do_with(giver, |it, now| it.offer_again(now, 0, Change::Hold));
        office.run(SECOND);
        office.dial(giver, "103");
        office.wait("the colleague's phone to ring", SECOND, |office| {
            is(office, 2, State::Ringing) && is(office, giver, State::Ringing)
        });

        office.weather(weather);
        let code = give(&mut office, giver, 0, |it, now| it.join(now, 0, 1));
        is_taken(code, weather);
        let is_good = waits_and_talks(&mut office, left, 2, weather);
        if is_good {
            check_sound(&mut office, left, 2, weather);
            // It rang there once, and went on.
            assert_eq!(office.phone(2).calls.len(), 1);
        }
        close(office);
        is_good
    });
}

/// The colleague is busy, or away from the phone, or the phone is not there. Then the call comes
/// back to the phone that has given it away.
#[test]
fn a_call_that_nobody_takes_comes_back() {
    in_all_weathers(|given| {
        let (weather, seed) = (given.weather, given.seed);
        let (giver, left) = who(seed);
        let mut office = open(Setup {
            change: Box::new(|mut site: Site| {
                site.extensions[2].seconds = 5;
                site
            }),
            ..given
        });
        office.phones[2].habits.takes_calls = match seed % 3 {
            0 => TakesCalls::Never(486),
            1 => TakesCalls::WhenTold,
            _ => TakesCalls::Silent,
        };
        let mut is_good = connect(&mut office, 0, "102", 1);
        if is_good {
            let code = give(&mut office, giver, 0, |it, now| it.transfer(now, 0, "103"));
            is_taken(code, weather);
            let patience = 2 * office.patience() + 20 * SECOND;
            office.wait("the call to come back", patience, |office| {
                let is_back = office.phone(giver).calls.len() == 2;
                is_back && is(office, giver, State::Ringing) || has_ended(office, left)
            });
            is_good = is(&office, giver, State::Ringing);
        }
        if is_good {
            let shown = office.call(giver).unwrap().shown.clone();
            let name = format!("\"Back: Phone {}\"", NUMBERS[left]);
            assert!(shown.starts_with(&name), "{shown}");
            if seed / 3 % 2 == 0 {
                office.answer(giver);
                is_good = hear_each_other(&mut office, left, giver);
                if is_good {
                    check_sound(&mut office, left, giver, weather);
                }
            } else {
                // Nobody is there either, and that is the end of it.
                let patience = office.patience() + 40 * SECOND;
                office.wait("the end of the call", patience, |office| {
                    has_ended(office, left)
                });
                is_good = is(&office, left, State::Ended(End::HungUpThere));
            }
        }
        close(office);
        is_good
    });
}

/// Nobody has this number, or it is one for emergency services: nobody may believe that help is on
/// its way while they are put through.
#[test]
fn what_cannot_be_done_changes_nothing() {
    in_all_weathers(|given| {
        let (weather, seed) = (given.weather, given.seed);
        let (giver, _) = who(seed);
        let number = ["199", "000", "0491570156", "112", "*98"][seed as usize / 2 % 5];
        let mut office = open(given);
        let mut is_good = connect(&mut office, 0, "102", 1);
        if is_good {
            let code = give(&mut office, giver, 0, |it, now| it.transfer(now, 0, number));
            assert!(weather == Weather::Storm || code == Some(403), "{code:?}");
            is_good = both_talk(&office, 0, 1) && code == Some(403);
        }
        if is_good {
            check_sound(&mut office, 0, 1, weather);
        }
        close(office);
        is_good
    });
}

#[test]
fn whoever_is_left_over_leaves_a_message() {
    in_all_weathers(|given| {
        let (weather, seed) = (given.weather, given.seed);
        let (giver, left) = who(seed);
        let mut office = open(Setup {
            change: Box::new(|mut site| {
                takes_messages(&mut site, "103");
                site
            }),
            ..given
        });
        let mut is_good = connect(&mut office, 0, "102", 1);
        if is_good {
            let code = give(&mut office, giver, 0, |it, now| it.transfer(now, 0, "103"));
            is_taken(code, weather);
            is_good = speaks_after_the_tone(&mut office, left);
        }
        if is_good {
            office.hang_up(left);
            let message = has_left_a_message(&mut office, left, weather);
            assert_eq!(message.extension, office.id_of("103"));
            assert_eq!(message.number.as_deref(), Some(NUMBERS[left]));
        }
        close(office);
        is_good
    });
}

/// They have heard that nobody is there, and let the other one speak.
#[test]
fn somebody_joins_a_call_that_has_come_to_the_messages() {
    for seed in 0..12 {
        let (giver, left) = who(seed);
        let mut office = open(Setup {
            seed,
            change: Box::new(|mut site| {
                takes_messages(&mut site, "103");
                site
            }),
            ..Setup::default()
        });
        assert!(connect(&mut office, 0, "102", 1));
        office.dial(giver, "103");
        office.wait("the messages", 10 * SECOND, |office| {
            is(office, giver, State::Talking)
        });
        office.run(SECOND / 5);
        let (call, other) = if seed % 4 < 2 { (0, 1) } else { (1, 0) };
        let how = |it: &mut Phone, now| it.join(now, call, other);
        is_taken(give(&mut office, giver, call, how), Weather::Fine);
        assert!(speaks_after_the_tone(&mut office, left));
        office.hang_up(left);
        let message = has_left_a_message(&mut office, left, Weather::Fine);
        assert_eq!(message.number.as_deref(), Some(NUMBERS[left]));
        is_out(&mut office, giver, Weather::Fine);
        close(office);
    }
}

/// Everybody does something at the same moment: gives a call away, hangs up, answers, or holds it.
/// Nothing is left of any of them, whoever was faster.
#[test]
fn whoever_is_faster_nothing_is_left() {
    in_all_weathers(|given| {
        let seed = given.seed;
        let (giver, left) = who(seed);
        let mut office = talking(given);
        office.offers_may_cross = true;
        office.dial(giver, "103");
        office.wait("the colleague's phone to ring", SECOND, |office| {
            is(office, 2, State::Ringing)
        });
        let wait = |part: u64| Duration::from_millis(seed / part % 4 * 3);
        let steps = [seed % 5, (seed / 5 + 1) % 5, (seed / 25 + 2) % 5, 3, 4];
        let mut has_done = BTreeSet::new();
        for step in steps.into_iter().filter(|step| has_done.insert(*step)) {
            match step {
                0 => office.do_with(giver, |it, now| it.join(now, 0, 1)),
                1 => office.answer(2),
                2 => office.do_with(left, |it, now| it.offer_again(now, 0, Change::Hold)),
                3 => office.do_with(giver, |it, now| it.transfer(now, 1, "104")),
                _ => office.hang_up([left, giver, 2][(seed / 3 % 3) as usize]),
            }
            office.run(wait(step + 1));
        }
        office.run(10 * SECOND);
        close(office);
        true
    });
}
