//! What both files of tests need.

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    time::Duration,
};

use office::{Office, PhoneId, Setup, State, Weather};

pub const SECOND: Duration = Duration::from_secs(1);

/// Runs a test in fine weather, then with every third packet lost, and then in storms.
///
/// With every third packet lost, everything has to work, because a message arrives at the fourth
/// attempt at the latest. A storm can lose every copy of a message. Then a call may fail, but nothing
/// may be left of it, and it may not happen often.
pub fn in_all_weathers(test: impl Fn(Setup) -> bool) {
    // A long run finds what is rare, see .github/workflows/storms.yml.
    let number = |name, usual| std::env::var(name).map_or(usual, |n| n.parse::<u64>().unwrap());
    let (times, luck) = (number("OFFICE_TIMES", 1), number("OFFICE_LUCK", 0));
    for (weather, seeds, percent) in [
        (Weather::Fine, 5 * times, 100),
        (Weather::EveryThird, 40 * times, 100),
        (Weather::Storm, 100 * times, 90),
    ] {
        let (mut good, mut broken) = (0, Vec::new());
        for seed in 0..seeds {
            // A few are enough to see what they have in common.
            if broken.len() == 5 {
                break;
            }
            let setup = Setup {
                weather,
                seed,
                luck,
                ..Setup::default()
            };
            match catch_unwind(AssertUnwindSafe(|| test(setup))) {
                Ok(true) => good += 1,
                Ok(false) => {}
                Err(_) => broken.push(seed),
            }
        }
        assert!(
            broken.is_empty(),
            "{weather:?}: seeds {broken:?} of {seeds}"
        );
        assert!(
            is_enough(good, seeds, percent, luck),
            "{weather:?}: only {good} of {seeds} went well"
        );
    }
}

/// With other storms each time, the share is never quite the same. So with any luck there may be
/// fewer, by four standard deviations. Without luck the storms are always the same ones.
fn is_enough(good: u64, seeds: u64, percent: u64, luck: u64) -> bool {
    let hundredths = match luck {
        0 => 0,
        _ => 4 * (seeds * percent * (100 - percent)).isqrt(),
    };
    good * 100 + hundredths >= seeds * percent
}

#[test]
fn chance_explains_a_few_failures_and_not_many() {
    assert!(is_enough(90, 100, 90, 0));
    assert!(!is_enough(89, 100, 90, 0));
    assert!(is_enough(1747, 2000, 90, 1));
    assert!(!is_enough(1746, 2000, 90, 1));
    // What must always go well has no share that could vary.
    assert!(!is_enough(1999, 2000, 100, 1));
}

pub fn is(office: &Office, phone: PhoneId, state: State) -> bool {
    office.state(phone) == Some(state)
}

pub fn has_ended(office: &Office, phone: PhoneId) -> bool {
    matches!(office.state(phone), None | Some(State::Ended(_)))
}

pub fn both_talk(office: &Office, a: PhoneId, b: PhoneId) -> bool {
    is(office, a, State::Talking) && is(office, b, State::Talking)
}

/// Signs in while the weather is fine, because that is not what the test is about.
pub fn open_with(setup: Setup, change: impl FnOnce(&mut Office)) -> Office {
    let weather = setup.weather;
    let fine = Setup {
        weather: Weather::Fine,
        ..setup
    };
    let mut office = fine.open();
    change(&mut office);
    office.sign_in();
    office.weather(weather);
    office
}

pub fn open(setup: Setup) -> Office {
    open_with(setup, |_| {})
}

/// One phone calls the other, and both talk. `false` if a storm was in the way.
pub fn connect(office: &mut Office, caller: PhoneId, number: &str, callee: PhoneId) -> bool {
    let patience = office.patience();
    office.dial(caller, number);
    office.wait("the phone to ring, or the call to fail", patience, |o| {
        is(o, callee, State::Ringing) || has_ended(o, caller)
    });
    if !is(office, callee, State::Ringing) {
        return false;
    }
    office.answer(callee);
    office.wait("both to talk, or the call to fail", patience, |o| {
        both_talk(o, caller, callee) || has_ended(o, caller) || has_ended(o, callee)
    });
    both_talk(office, caller, callee)
}

/// Everyone who is still in a call hangs up, and nothing may be left.
pub fn close(mut office: Office) {
    for phone in 0..office.phones.len() {
        office.hang_up(phone);
    }
    office.close();
}

/// Both hear each other, without gaps apart from those that the network makes.
pub fn check_sound(office: &mut Office, a: PhoneId, b: PhoneId, weather: Weather) {
    let before = [office.heard(a, b), office.heard(b, a)];
    office.run(10 * SECOND);
    let after = [office.heard(a, b), office.heard(b, a)];
    // 500 packets went each way, and each passes the network twice.
    let enough = match weather {
        Weather::Fine => 498..=502,
        Weather::EveryThird => 210..=235,
        Weather::Storm => 60..=480,
    };
    for (before, after) in before.into_iter().zip(after) {
        let heard = after - before;
        assert!(
            enough.contains(&heard),
            "{heard} of 500 packets came, not {enough:?}"
        );
    }
}
