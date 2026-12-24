//! What phones want during a call: to hold it, to go on, another place or another codec for their
//! sound. The office answers for itself, because all sound goes through it. So a phone that holds
//! the call says so to the office only, and the other phone hears nothing of it. That one is asked
//! only if a codec that it may send is to go.

use std::time::Duration;

use link::Entry;
use office::{
    Office, PhoneId, Setup, Weather,
    phone::{Change, Direction, TakesChanges},
    talk::{ALAW, ULAW},
};
use types::Cause;

use crate::common::{SECOND, both_talk, close, connect, has_ended, in_all_weathers, open_with};

const BOTH: Direction = Direction::BOTH;
const SENDS: Direction = Direction::SENDS;
const NEITHER: Direction = Direction::NEITHER;

/// Who wants what, what the two phones do after that, and who hears the other one.
type Step = (PhoneId, Change, [Direction; 2], [bool; 2]);

/// 101 talks with 102. `None` if a storm was in the way.
fn talking(setup: Setup, change: impl FnOnce(&mut Office)) -> Option<Office> {
    let mut office = open_with(setup, change);
    if connect(&mut office, 0, "102", 1) {
        return Some(office);
    }
    close(office);
    None
}

/// Then the two agree on both codecs when the call begins, and each phone can give up one later.
fn answers_all(office: &mut Office) {
    office.phones[1].habits.answers_all = true;
}

fn wants(office: &mut Office, who: PhoneId, change: Change) {
    office.do_with(who, |phone, now| phone.offer_again(now, 0, change));
}

/// What this phone has got for what it wanted. After a 491 it tries again by itself.
fn replies(office: &Office, who: PhoneId) -> Vec<u16> {
    let mut codes = office.call(who).unwrap().later_offers.clone();
    codes.retain(|code| *code != 491);
    codes
}

/// Waits until this phone has a reply, and until what was on its way has arrived.
fn settle(office: &mut Office, who: PhoneId, count: usize, weather: Weather) {
    let patience = office.patience() + 10 * SECOND;
    office.wait("a reply, or the end of the call", patience, |o| {
        replies(o, who).len() >= count || has_ended(o, who)
    });
    // In a storm, the last message can get lost again and again.
    office.run(match weather {
        Weather::Fine => 2 * SECOND,
        Weather::EveryThird => 3 * SECOND,
        Weather::Storm => 8 * SECOND,
    });
}

fn ways(office: &Office) -> [Direction; 2] {
    [0, 1].map(|phone| office.call(phone).unwrap().terms.way)
}

fn codecs(office: &Office) -> [u8; 2] {
    [0, 1].map(|phone| office.call(phone).unwrap().voice.as_ref().unwrap().codec)
}

/// Checks which of the two hears the other one: everything that the network has not lost, or
/// nothing. `false` if a storm has ended the call meanwhile.
fn hears(office: &mut Office, weather: Weather, expected: [bool; 2]) -> bool {
    let heard = |office: &Office| [office.heard(0, 1), office.heard(1, 0)];
    let before = heard(office);
    office.run(2 * SECOND);
    let after = heard(office);
    if !both_talk(office, 0, 1) {
        // A phone that gets no ACK for its 200 hangs up after 32 seconds. In a storm, all of them
        // can get lost. But it also happens when some arrive: Signalling keeps the ACK of the last
        // round only, and says nothing more to a 200 of the round before (RFC 3261, 13.2.2.4
        // wants an ACK for each). When that is repaired, fewer calls may end here.
        assert_eq!(weather, Weather::Storm, "the call has ended");
        return false;
    }
    // A storm lets about 51 of 100 packets through, and fewer than 12 once in 10^13 times.
    let least = if weather == Weather::Storm { 12 } else { 25 };
    let hears = [0, 1].map(|phone| match after[phone] - before[phone] {
        0 => false,
        count if count >= least => true,
        few => panic!("phone {phone} has heard {few} packets"),
    });
    assert_eq!(hears, expected);
    true
}

/// `false` if a storm was in the way. In any other weather the phones get what they want. None of
/// this is an INVITE for the other phone.
fn go_well(office: &mut Office, weather: Weather, steps: &[Step]) -> bool {
    for (who, change, to_do, to_hear) in steps {
        let count = replies(office, *who).len() + 1;
        wants(office, *who, *change);
        settle(office, *who, count, weather);
        let codes = replies(office, *who);
        if !both_talk(office, 0, 1) || codes.last() != Some(&200) {
            let what = format!("{change:?} of phone {who} got {codes:?}");
            assert_eq!(weather, Weather::Storm, "{what}");
            return false;
        }
        assert_eq!(ways(office), *to_do, "{change:?} of phone {who}");
        if !hears(office, weather, *to_hear) {
            return false;
        }
        let asked = [0, 1].map(|phone| office.call(phone).unwrap().changes);
        assert_eq!(asked, [0, 0], "{change:?} of phone {who}");
    }
    true
}

fn check(steps: &[Step]) {
    in_all_weathers(|setup| {
        let weather = setup.weather;
        let Some(mut office) = talking(setup, |_| {}) else {
            return false;
        };
        let is_good = go_well(&mut office, weather, steps);
        close(office);
        is_good
    });
}

#[test]
fn hold_and_resume() {
    check(&[
        (0, Change::Hold, [SENDS, BOTH], [false, true]),
        (0, Change::GoOn, [BOTH, BOTH], [true, true]),
        (1, Change::Hold, [BOTH, SENDS], [true, false]),
        (0, Change::Hold, [SENDS, SENDS], [false, false]),
        (1, Change::GoOn, [SENDS, BOTH], [false, true]),
        (1, Change::Pause, [SENDS, NEITHER], [false, false]),
        (0, Change::GoOn, [BOTH, NEITHER], [false, false]),
        (1, Change::GoOn, [BOTH, BOTH], [true, true]),
    ]);
}

/// RFC 3264, 8.3.1.
#[test]
fn the_sound_of_a_phone_moves() {
    check(&[
        (0, Change::Move, [BOTH, BOTH], [true, true]),
        (1, Change::Move, [BOTH, BOTH], [true, true]),
        (1, Change::Hold, [BOTH, SENDS], [true, false]),
        (1, Change::Move, [BOTH, SENDS], [true, false]),
        (1, Change::GoOn, [BOTH, BOTH], [true, true]),
    ]);
}

/// RFC 3261, 14.1: an INVITE without an offer gets one, and the ACK has the answer.
#[test]
fn a_late_offer_during_a_call() {
    check(&[
        (0, Change::Ask, [BOTH, BOTH], [true, true]),
        (1, Change::Ask, [BOTH, BOTH], [true, true]),
        (0, Change::Hold, [SENDS, BOTH], [false, true]),
        (0, Change::Ask, [SENDS, BOTH], [false, true]),
        (0, Change::GoOn, [BOTH, BOTH], [true, true]),
    ]);
}

/// The same when a call begins (RFC 3261, 13.2.1).
#[test]
fn a_late_offer_in_the_first_invite() {
    in_all_weathers(|setup| {
        let weather = setup.weather;
        let is_late = |office: &mut Office| office.phones[0].habits.offers_late = true;
        let Some(mut office) = talking(setup, is_late) else {
            return false;
        };
        // Its answer is in the ACK. Before that has arrived, nobody knows where its sound goes.
        let patience = office.patience();
        let mut is_good = office.wait("sound for both", patience, |o| {
            o.heard(0, 1) > 0 && o.heard(1, 0) > 0
        });
        is_good = is_good && hears(&mut office, weather, [true, true]);
        if is_good {
            let steps = [
                (0, Change::Hold, [SENDS, BOTH], [false, true]),
                (1, Change::Ask, [SENDS, BOTH], [false, true]),
                (0, Change::GoOn, [BOTH, BOTH], [true, true]),
            ];
            is_good = go_well(&mut office, weather, &steps);
        }
        close(office);
        is_good
    });
}

#[test]
fn both_want_something_at_once() {
    in_all_weathers(|setup| {
        let weather = setup.weather;
        let seed = setup.seed as usize;
        // They meet in another place each time.
        let delay = Duration::from_millis([0, 1, 2, 4, 7][seed % 5]);
        let holds = seed % 2;
        // Who can do less than before. Then the other one gets an offer of ours as well.
        let fewer = [Some(0), Some(1), None][seed % 3];
        let Some(mut office) = talking(setup, answers_all) else {
            return false;
        };
        office.offers_may_cross = true;
        if let Some(phone) = fewer {
            office.phones[phone].habits.codecs = vec![ULAW];
        }
        let mut changes = [Change::Move; 2];
        changes[holds] = Change::Hold;
        wants(&mut office, 0, changes[0]);
        office.run(delay);
        wants(&mut office, 1, changes[1]);
        for who in [0, 1] {
            settle(&mut office, who, 1, weather);
        }
        let codes = [0, 1].map(|who| replies(&office, who));
        let mut is_good = both_talk(&office, 0, 1) && codes == [[200], [200]];
        assert!(is_good || weather == Weather::Storm, "{codes:?}");
        if is_good {
            let mut expected = [BOTH; 2];
            expected[holds] = SENDS;
            assert_eq!(ways(&office), expected);
            is_good = hears(&mut office, weather, [holds != 0, holds != 1]);
            assert!(!is_good || fewer.is_none() || codecs(&office) == [ULAW, ULAW]);
        }
        close(office);
        is_good
    });
}

/// In the moment in which one phone holds the call, the other one gives up the codec of its music.
/// Nobody converts sound, so the music has to go on in the other codec. If the two offers meet on
/// the way, the first phone hears of that only after the next try, two seconds later at the latest.
/// Until then the other one hears nothing, which is better than something that it cannot read.
#[test]
fn one_holds_and_the_other_gives_up_a_codec() {
    let mut crossed = 0;
    for who in [0, 1] {
        // The first phone is up to 4 ms ahead, or up to 12 behind. Our offer to it leaves in that
        // time.
        for step in 0..=64_u64 {
            let setup = Setup {
                seed: step,
                ..Setup::default()
            };
            let mut office = talking(setup, answers_all).unwrap();
            office.run(SECOND);
            office.offers_may_cross = true;
            let other = 1 - who;
            let sent = codecs(&office)[who];
            let left = if sent == ALAW { ULAW } else { ALAW };
            office.phones[other].habits.codecs = vec![left];
            let mut both = [(who, Change::Hold), (other, Change::GoOn)];
            if step > 16 {
                both.reverse();
            }
            wants(&mut office, both[0].0, both[0].1);
            office.run(Duration::from_micros(250 * step.abs_diff(16)));
            wants(&mut office, both[1].0, both[1].1);

            let (mut heard, mut last) = (office.heard(other, who), office.now());
            let mut pause = Duration::ZERO;
            for _ in 0..800 {
                office.run(Duration::from_millis(10));
                if office.heard(other, who) > heard {
                    pause = pause.max(office.now() - last);
                    (heard, last) = (office.heard(other, who), office.now());
                }
            }
            let what = format!("phone {who} holds, step {step}");
            assert!(pause < Duration::from_millis(2200), "{pause:?}, {what}");
            assert!(office.now() - last < SECOND, "nothing any more, {what}");
            let codes = &office.call(who).unwrap().later_offers;
            crossed += u32::from(codes.contains(&491));
            assert_eq!([0, 1].map(|phone| replies(&office, phone)), [[200], [200]]);
            assert_eq!(codecs(&office), [left, left], "{what}");
            assert!(hears(&mut office, Weather::Fine, [who != 0, who != 1]));
            close(office);
        }
    }
    assert!(crossed > 0, "the two offers have never met");
}

/// Whoever presses hold waits for it. Every third packet is lost while the two offers meet, and then
/// none any more. So an INVITE arrives after 1.5 seconds at the latest, and a phone that has met an
/// offer of ours waits up to 4 before it tries again.
#[test]
fn both_have_their_answers_soon() {
    const DELAYS: [u64; 8] = [0, 1, 2, 4, 7, 20, 100, 300];
    const LOST_FOR: [u64; 4] = [50, 300, 700, 1200];
    for seed in 0..192 {
        let n = seed as usize;
        let delay = Duration::from_millis(DELAYS[n % 8]);
        let first = n / 8 % 2;
        let lost_for = Duration::from_millis(LOST_FOR[n / 16 % 4]);
        // Who can do less than before, so that the other one gets an offer of ours as well.
        let fewer = [Some(first), Some(1 - first), None][n / 64];
        let setup = Setup {
            weather: Weather::EveryThird,
            seed,
            ..Setup::default()
        };
        let mut office = talking(setup, answers_all).unwrap();
        office.offers_may_cross = true;
        if let Some(phone) = fewer {
            office.phones[phone].habits.codecs = vec![ULAW];
        }
        for (count, change) in (1..).zip([Change::Hold, Change::GoOn]) {
            office.weather(Weather::EveryThird);
            wants(&mut office, first, change);
            office.run(delay);
            wants(&mut office, 1 - first, Change::Move);
            office.run(lost_for);
            office.weather(Weather::Fine);
            let what = format!("answer {count} for both, seed {seed}");
            office.wait(what, 8 * SECOND, |o| {
                [0, 1].iter().all(|who| replies(o, *who).len() >= count)
            });
            for who in [0, 1] {
                assert_eq!(replies(&office, who), vec![200; count], "seed {seed}");
            }
        }
        close(office);
    }
}

/// RFC 3264, 8 wants the number of a description to go up by one. We make an offer for a phone that
/// has just made one itself, and count it although it never leaves. No phone is known that minds.
#[test]
fn an_offer_that_never_left_counts_as_well() {
    let mut office = talking(Setup::default(), answers_all).unwrap();
    office.phones[1].habits.codecs = vec![ULAW];
    wants(&mut office, 1, Change::GoOn);
    wants(&mut office, 0, Change::Hold);
    office.run(5 * SECOND);
    assert_eq!([0, 1].map(|who| replies(&office, who)), [[200], [200]]);
    let jumps = office.phones[0].jumps.clone();
    let is_one = jumps.len() == 1 && jumps[0].contains("a new description");
    assert!(is_one, "{jumps:?}");
    assert_eq!(office.wrong(), jumps);
    // Nothing else is wrong.
    office.offers_may_cross = true;
    assert!(office.wrong().is_empty());
    close(office);
}

/// What the phone that asked wants is between it and the office. So it gets that, also if the other
/// phone would refuse everything.
#[test]
fn the_other_phone_refuses_and_the_change_is_made_all_the_same() {
    let changes = |who: PhoneId| {
        let ways = |way| if who == 0 { [way, BOTH] } else { [BOTH, way] };
        let hears = [who != 0, who != 1];
        [
            (who, Change::Move, [BOTH, BOTH], [true, true]),
            (who, Change::Hold, ways(SENDS), hears),
            (who, Change::GoOn, [BOTH, BOTH], [true, true]),
            (who, Change::Pause, ways(NEITHER), [false, false]),
            (who, Change::GoOn, [BOTH, BOTH], [true, true]),
        ]
    };
    in_all_weathers(|setup| {
        let (weather, who) = (setup.weather, setup.seed as usize % 2);
        let never = TakesChanges::Never(488);
        let refuses = |office: &mut Office| office.phones[1 - who].habits.takes_changes = never;
        let Some(mut office) = talking(setup, refuses) else {
            return false;
        };
        let is_good = go_well(&mut office, weather, &changes(who));
        assert_eq!(codecs(&office), [ALAW, ALAW]);
        close(office);
        is_good
    });
}

/// The phone hears that it cannot have that, and both go on as before.
#[test]
fn a_change_that_does_not_fit_is_refused() {
    in_all_weathers(|setup| {
        let (weather, who) = (setup.weather, setup.seed as usize % 2);
        let Some(mut office) = talking(setup, |_| {}) else {
            return false;
        };
        // Nobody here has this one.
        office.phones[who].habits.codecs = vec![18];
        wants(&mut office, who, Change::GoOn);
        settle(&mut office, who, 1, weather);
        let codes = replies(&office, who);
        let mut is_good = both_talk(&office, 0, 1) && codes == [488];
        assert!(is_good || weather == Weather::Storm, "{codes:?}");
        if is_good {
            assert_eq!(codecs(&office), [ALAW, ALAW]);
            is_good = hears(&mut office, weather, [true, true]);
        }
        close(office);
        is_good
    });
}

/// Nobody changes the codec on the way, so both phones have to agree to a new one. If the other one
/// does not, both go on with the old one, and the phone that asked is told no or the old codec.
#[test]
fn another_codec_needs_both_phones() {
    for (codecs_now, takes_changes, code, codec) in [
        (&[ULAW][..], TakesChanges::Always, 200, ULAW),
        (&[ULAW], TakesChanges::Never(488), 488, ALAW),
        (&[ULAW, ALAW], TakesChanges::Never(488), 200, ALAW),
    ] {
        in_all_weathers(|setup| {
            let (weather, who) = (setup.weather, setup.seed as usize % 2);
            let Some(mut office) = talking(setup, |_| {}) else {
                return false;
            };
            assert_eq!(codecs(&office), [ALAW, ALAW]);
            office.phones[who].habits.codecs = codecs_now.to_vec();
            office.phones[1 - who].habits.takes_changes = takes_changes;
            wants(&mut office, who, Change::GoOn);
            settle(&mut office, who, 1, weather);
            let codes = replies(&office, who);
            let mut is_good = both_talk(&office, 0, 1) && codes == [code];
            assert!(is_good || weather == Weather::Storm, "{codes:?}");
            if is_good {
                assert_eq!(codecs(&office), [codec, codec]);
                is_good = hears(&mut office, weather, [true, true]);
            }
            close(office);
            is_good
        });
    }
}

/// RFC 3261, 14.1: a phone that says nothing any more, or that it does not know the call, has lost
/// it. That is not the same as a no.
#[test]
fn a_phone_that_has_lost_the_call_ends_it() {
    in_all_weathers(|setup| {
        let (weather, seed) = (setup.weather, setup.seed as usize);
        let who = seed % 2;
        let lost = [
            TakesChanges::Silent,
            TakesChanges::Never(481),
            TakesChanges::Never(408),
        ];
        let has_lost_it = |office: &mut Office| {
            office.phones[1 - who].habits.takes_changes = lost[seed % 3];
        };
        let Some(mut office) = talking(setup, has_lost_it) else {
            return false;
        };
        // The other one has to agree to this.
        office.phones[who].habits.codecs = vec![ULAW];
        wants(&mut office, who, Change::GoOn);
        // The office sends its INVITE for 32 seconds.
        let patience = office.patience() + 33 * SECOND;
        let is_good = office.wait("the end of the call", patience, |o| {
            has_ended(o, 0) && has_ended(o, 1)
        });
        if weather != Weather::Storm {
            office.run(5 * SECOND);
            // Its INVITE has a reply all the same.
            let codes = replies(&office, who);
            assert!(codes.len() == 1 && codes[0] >= 400, "{codes:?}");
            let ends = office.journal.iter().filter_map(|(_, entry)| match entry {
                Entry::Call { why, .. } => Some(*why),
                _ => None,
            });
            assert_eq!(ends.collect::<Vec<_>>(), [Cause::Broken]);
        }
        close(office);
        is_good
    });
}

#[test]
fn someone_hangs_up_during_a_change() {
    in_all_weathers(|setup| {
        let seed = setup.seed as usize;
        let change = [Change::Hold, Change::Move, Change::Ask][seed % 3];
        // Then the other one gets an INVITE too.
        let is_for_both = change == Change::Hold;
        let (who, ends) = (seed % 2, seed / 2 % 2);
        let delay = Duration::from_millis([0, 2, 5, 30, 700][seed / 4 % 5]);
        let Some(mut office) = talking(setup, |_| {}) else {
            return false;
        };
        office.any_loss_can_be_the_last = true;
        if is_for_both {
            office.phones[who].habits.codecs = vec![ULAW];
        }
        wants(&mut office, who, change);
        office.run(delay);
        office.hang_up(ends);
        let patience = office.patience();
        let is_good = office.wait("both to be free", patience, |o| {
            has_ended(o, 0) && has_ended(o, 1)
        });
        close(office);
        is_good
    });
}

/// 15.1.2: also an INVITE that is still open when the call ends gets its reply.
#[test]
fn a_change_gets_a_reply_when_someone_hangs_up() {
    let delays = (0..12).map(|n| (TakesChanges::Always, Duration::from_millis(n)));
    let delays = delays.chain([(TakesChanges::Silent, 3 * SECOND)]);
    for (n, (takes_changes, delay)) in delays.enumerate() {
        for change in [Change::Hold, Change::Ask] {
            for (who, ends) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                let setup = Setup {
                    seed: n as u64,
                    ..Setup::default()
                };
                let takes = |office: &mut Office| {
                    office.phones[1 - who].habits.takes_changes = takes_changes;
                };
                let mut office = talking(setup, takes).unwrap();
                // Then the other one has to be asked before there is a reply.
                if change == Change::Hold {
                    office.phones[who].habits.codecs = vec![ULAW];
                }
                wants(&mut office, who, change);
                office.run(delay);
                office.hang_up(ends);
                office.run(SECOND);
                assert!(has_ended(&office, 0) && has_ended(&office, 1));
                let codes = replies(&office, who);
                let has_reply = codes.len() == 1 && codes[0] >= 200;
                assert!(has_reply, "{change:?} got {codes:?}");
                close(office);
            }
        }
    }
}
