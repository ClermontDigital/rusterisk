use std::{collections::BTreeSet, net::IpAddr};

use proptest::prelude::*;
use types::{DeviceId, GivenName};

use super::*;

const SECOND: Duration = Duration::from_secs(1);
const MINUTE: Duration = Duration::from_secs(60);
const AT_ONCE: Duration = Duration::ZERO;
const TWO_SECONDS: Duration = Duration::from_secs(2);

fn device(n: usize) -> DeviceId {
    DeviceId::parse(&format!("d{n:016}")).unwrap()
}

fn here(n: usize) -> Whose {
    Whose::Here(device(n))
}

fn elsewhere(n: usize) -> Whose {
    Whose::Elsewhere(device(n))
}

/// Each of them has an address of its own.
fn local(n: usize) -> Whose {
    let [_, a, b, c] = u32::try_from(n).unwrap().to_be_bytes();
    Whose::Local(Some(IpAddr::from([10, a, b, c])))
}

fn over_tls(n: usize) -> Whose {
    Whose::OverTls(Some(GivenName::new(device(n))))
}

fn everybody() -> [Whose; 7] {
    [
        here(1),
        here(2),
        elsewhere(1),
        local(1),
        local(2),
        over_tls(1),
        over_tls(2),
    ]
}

/// Phones in fake time.
struct Phones {
    redials: Redials,
    now: Duration,
}

impl Phones {
    fn new() -> Self {
        Self {
            redials: Redials::default(),
            now: Duration::from_secs(1000),
        }
    }

    fn wait(&mut self, time: Duration) {
        self.now += time;
    }

    /// How long a call that comes now has to wait.
    fn dial(&mut self, whose: &Whose) -> Duration {
        let until = self.redials.goes_out(self.now, whose);
        until.checked_sub(self.now).expect("a time that is over")
    }

    fn hang_up(&mut self, whose: &Whose) {
        self.redials.hung_up(self.now, whose);
    }

    /// So many calls, one in a second, that go out at once and are hung up.
    #[track_caller]
    fn give_up(&mut self, whose: &Whose, count: usize) {
        for n in 0..count {
            assert_eq!(self.dial(whose), AT_ONCE, "{whose:?} {n}");
            self.hang_up(whose);
            self.wait(SECOND);
        }
    }
}

#[test]
fn the_seventh_call_waits_for_two_seconds_and_nobody_else_does() {
    for one in &everybody() {
        let mut phones = Phones::new();
        phones.give_up(one, 6);
        for other in everybody().iter().filter(|other| *other != one) {
            assert_eq!(phones.dial(other), AT_ONCE, "{one:?} {other:?}");
        }
        assert_eq!(phones.dial(one), TWO_SECONDS, "{one:?}");
    }
}

#[test]
fn the_wait_never_grows() {
    for one in &everybody() {
        let mut phones = Phones::new();
        phones.give_up(one, 6);
        for _ in 0..100 {
            assert_eq!(phones.dial(one), TWO_SECONDS);
            phones.wait(TWO_SECONDS);
            phones.hang_up(one);
            phones.wait(SECOND / 2);
        }
    }
}

#[test]
fn whoever_dials_again_waits_for_what_is_left() {
    for one in &everybody() {
        let mut phones = Phones::new();
        phones.give_up(one, 6);
        for left in [2000, 1500, 100, 1] {
            let left = Duration::from_millis(left);
            phones.now = Duration::from_secs(1008) - left;
            assert_eq!(phones.dial(one), left, "{one:?}");
            assert_eq!(phones.dial(one), left, "{one:?} at the same time");
        }
        // They have waited for all of those, also if the last call never went out.
        for _ in 0..5 {
            phones.wait(SECOND);
            assert_eq!(phones.dial(one), AT_ONCE, "{one:?}");
        }
        // And so for each that comes after.
        phones.hang_up(one);
        assert_eq!(phones.dial(one), TWO_SECONDS, "{one:?}");
    }
}

#[test]
fn an_answer_sets_it_back_to_nothing() {
    for one in &everybody() {
        let mut phones = Phones::new();
        for _ in 0..2 {
            phones.give_up(one, 6);
            assert_eq!(phones.dial(one), TWO_SECONDS, "{one:?}");
            phones.redials.answered(one);
        }
        // Somebody else's changes nothing.
        phones.wait(MINUTE);
        phones.give_up(one, 6);
        for other in everybody().iter().filter(|other| *other != one) {
            phones.redials.answered(other);
        }
        assert_eq!(phones.dial(one), TWO_SECONDS, "{one:?}");
    }
}

/// Also if none of these was hung up. An answer in between does not change that.
#[test]
fn whoever_dials_more_often_than_twenty_times_in_a_minute_waits_each_time() {
    for one in &everybody() {
        let mut phones = Phones::new();
        let begin = phones.now;
        for _ in 0..20 {
            assert_eq!(phones.dial(one), AT_ONCE, "{one:?}");
            phones.wait(SECOND);
        }
        for _ in 0..10 {
            assert_eq!(phones.dial(one), TWO_SECONDS, "{one:?}");
            phones.wait(SECOND / 2);
            assert_eq!(phones.dial(one), TWO_SECONDS - SECOND / 2, "{one:?}");
            phones.wait(TWO_SECONDS - SECOND / 2);
            phones.redials.answered(one);
        }
        for other in everybody().iter().filter(|other| *other != one) {
            assert_eq!(phones.dial(other), AT_ONCE, "{one:?} {other:?}");
        }
        assert_eq!(phones.redials.0[one].came.len(), 20);
        phones.now = begin + 100 * SECOND;
        assert_eq!(phones.dial(one), AT_ONCE, "{one:?}");
    }
}

/// Twenty times a second for a minute.
#[test]
fn a_phone_that_dials_all_the_time_gets_out_every_two_seconds() {
    let mut phones = Phones::new();
    let mut out = BTreeSet::new();
    for n in 0..1200 {
        let until = phones.now + phones.dial(&here(1));
        out.insert((until, if until == phones.now { n } else { 0 }));
        phones.wait(SECOND / 20);
    }
    assert!((45..=50).contains(&out.len()), "{}", out.len());
}

#[test]
fn only_the_last_minute_counts() {
    let one = &here(1);
    for (time, expected) in [
        (MINUTE - Duration::from_millis(1), TWO_SECONDS),
        (MINUTE, AT_ONCE),
    ] {
        let mut phones = Phones::new();
        let end = phones.now + time;
        phones.give_up(one, 1);
        phones.wait(50 * SECOND);
        phones.give_up(one, 5);
        phones.now = end;
        assert_eq!(phones.dial(one), expected, "{time:?}");
        // A minute can begin with any of them.
        phones.wait(2 * SECOND);
        phones.hang_up(one);
        assert_eq!(phones.dial(one), TWO_SECONDS, "{time:?}");
    }
}

/// So a phone that sends from many addresses, or under many names, waits as well.
#[test]
fn strangers_of_one_way_wait_from_the_21st_call() {
    type Stranger = fn(usize) -> Whose;
    let ways: [[Stranger; 2]; 2] = [[local, over_tls], [over_tls, local]];
    for [way, other_way] in ways {
        let mut phones = Phones::new();
        for n in 0..20 {
            phones.give_up(&way(n), 1);
        }
        for n in 20..30 {
            assert_eq!(phones.dial(&way(n)), TWO_SECONDS, "each for itself");
            phones.wait(SECOND / 10);
        }
        assert_eq!(phones.dial(&way(20)), SECOND, "what is left");
        for other in [here(1), elsewhere(1), other_way(1)] {
            assert_eq!(phones.dial(&other), AT_ONCE, "{other:?}");
        }
        phones.redials.answered(&way(25));
        assert_eq!(phones.dial(&way(30)), AT_ONCE);
    }
}

#[test]
fn whoever_has_no_place_of_their_own_counts_with_all_others() {
    for (nobody, one) in [
        (Whose::Local(None), local(1)),
        (Whose::OverTls(None), over_tls(1)),
    ] {
        let mut phones = Phones::new();
        // Each of them once, and not twice.
        phones.give_up(&nobody, 20);
        assert_eq!(phones.dial(&nobody), TWO_SECONDS);
        assert_eq!(phones.dial(&one), TWO_SECONDS);
    }
}

#[test]
fn it_keeps_only_what_can_still_count() {
    let mut phones = Phones::new();
    for _ in 0..8 {
        for n in 0..100 {
            for one in [here(n), elsewhere(n), local(n), over_tls(n)] {
                phones.hang_up(&one);
                phones.dial(&one);
            }
        }
        phones.wait(SECOND);
    }
    let kept = |phones: &Phones| {
        let dials = phones.redials.0.values();
        let times = dials.map(|dials| dials.hung_up.len()).sum::<usize>();
        (phones.redials.0.len(), times)
    };
    assert_eq!(kept(&phones), (402, 400 * 6 + 2 * 20));
    phones.wait(MINUTE);
    phones.dial(&here(1));
    assert_eq!(kept(&phones), (1, 0));
    assert_eq!(phones.redials.0[&here(1)].came.len(), 1);
}

/// What happened, as somebody would note it on paper.
struct Note {
    at: Duration,
    whose: Whose,
    what: What,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum What {
    Comes,
    WaitsUntil(Duration),
    HangsUp,
    IsAnswered,
}

/// How long a call of `whose` has to wait, by the words of the rule and all that was noted.
fn expected(notes: &[Note], now: Duration, whose: &Whose) -> Duration {
    let is_recent = |at: Duration| now < at + MINUTE;
    let since_answer = |who: &Whose| {
        let is_one = |other: &Whose| match who {
            Whose::Local(None) => matches!(other, Whose::Local(_)),
            Whose::OverTls(None) => matches!(other, Whose::OverTls(_)),
            _ => other == who,
        };
        let notes = notes.iter().filter(|note| is_one(&note.whose));
        let mut notes: Vec<_> = notes.collect();
        let answer = notes.iter().rposition(|it| it.what == What::IsAnswered);
        notes.drain(..answer.map_or(0, |n| n + 1));
        notes
    };
    let hung_up = |who: &Whose| {
        let notes = since_answer(who).into_iter();
        let notes = notes.filter(|note| note.what == What::HangsUp && is_recent(note.at));
        notes.map(|note| note.at).collect::<Vec<_>>()
    };
    let own = hung_up(whose);
    let came = notes.iter().filter(|note| {
        let is_new = now.as_secs() < note.at.as_secs() + 60;
        note.whose == *whose && note.what == What::Comes && is_new
    });
    let is_often = came.count() >= 20;
    let is_full = match whose {
        Whose::Here(_) | Whose::Elsewhere(_) => own.len() >= 6,
        Whose::Local(None) | Whose::OverTls(None) => own.len() >= 20,
        Whose::Local(_) => own.len() >= 6 || hung_up(&Whose::Local(None)).len() >= 20,
        Whose::OverTls(_) => own.len() >= 6 || hung_up(&Whose::OverTls(None)).len() >= 20,
    };
    if !is_full && !is_often {
        return AT_ONCE;
    }
    let notes = since_answer(whose);
    let mut waits = notes.iter().rev().filter(|note| note.whose == *whose);
    let until = waits.find_map(|note| match note.what {
        What::WaitsUntil(until) => Some(until),
        What::Comes | What::HangsUp | What::IsAnswered => None,
    });
    let Some(until) = until else {
        return TWO_SECONDS;
    };
    let began = until - TWO_SECONDS;
    if until > now {
        until - now
    } else if !is_often && is_recent(began) && own.iter().all(|at| *at <= began) {
        AT_ONCE
    } else {
        TWO_SECONDS
    }
}

#[derive(Debug, Clone, Copy)]
enum Action {
    Dial,
    HangUp,
    Answer,
}

fn action() -> impl Strategy<Value = Action> {
    prop_oneof![
        20 => Just(Action::Dial),
        20 => Just(Action::HangUp),
        1 => Just(Action::Answer),
    ]
}

/// Milliseconds.
fn pause() -> impl Strategy<Value = u64> {
    prop_oneof![
        10 => 0..500_u64,
        3 => 0..5_000_u64,
        1 => 0..70_000_u64,
    ]
}

proptest! {
    /// Whatever happens in whatever order, a call waits when the rule says so, and for as long.
    #[test]
    fn it_goes_by_the_rule(
        actions in prop::collection::vec((0..7_usize, action(), pause()), 1..400),
        hurry in prop::sample::select(vec![1, 20]),
    ) {
        let people = [
            here(1),
            elsewhere(1),
            local(1),
            local(2),
            Whose::Local(None),
            over_tls(1),
            Whose::OverTls(None),
        ];
        let mut phones = Phones::new();
        let mut notes = Vec::new();
        for (who, action, pause) in actions {
            phones.wait(Duration::from_millis(pause / hurry));
            let (at, whose) = (phones.now, people[who].clone());
            let what = match action {
                Action::Dial => {
                    let time = phones.dial(&whose);
                    prop_assert_eq!(time, expected(&notes, at, &whose), "{:?}", whose);
                    let (whose, what) = (whose.clone(), What::Comes);
                    notes.push(Note { at, whose, what });
                    if time == AT_ONCE {
                        continue;
                    }
                    What::WaitsUntil(at + time)
                }
                Action::HangUp => {
                    phones.hang_up(&whose);
                    What::HangsUp
                }
                Action::Answer => {
                    phones.redials.answered(&whose);
                    What::IsAnswered
                }
            };
            notes.push(Note { at, whose, what });
        }
    }
}
