//! What both files of tests need.

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    time::Duration,
};

use office::{Office, PhoneId, Setup, State, Weather, Who};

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
    // With each test at least 93 of 100 storms go well. Any change of the engine can draw others,
    // and then fewer than 90 may do so by chance. From 1,000 on that practically never happens.
    let enough = if times < 10 { 85 } else { 90 };
    for (weather, seeds, percent) in [
        (Weather::Fine, 5 * times, 100),
        (Weather::EveryThird, 40 * times, 100),
        (Weather::Storm, 100 * times, enough),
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
            good * 100 >= seeds * percent,
            "{weather:?}: only {good} of {seeds} went well"
        );
    }
}

pub fn is(office: &Office, phone: impl Into<Who>, state: State) -> bool {
    office.state(phone) == Some(state)
}

pub fn has_ended(office: &Office, phone: impl Into<Who>) -> bool {
    matches!(office.state(phone), None | Some(State::Ended(_)))
}

pub fn both_talk(office: &Office, a: impl Into<Who>, b: impl Into<Who>) -> bool {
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
pub fn connect(office: &mut Office, caller: PhoneId, number: &str, callee: impl Into<Who>) -> bool {
    office.dial(caller, number);
    pick_up(office, caller, callee)
}

/// The same once somebody has dialled.
pub fn pick_up(office: &mut Office, caller: impl Into<Who>, callee: impl Into<Who>) -> bool {
    let (caller, callee) = (caller.into(), callee.into());
    let patience = office.patience();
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

/// This phone calls for help with this SIP address, and a voice says that no line can take the call.
/// `false` if a storm was in the way.
pub fn hears_that_there_is_no_line(
    office: &mut Office,
    phone: PhoneId,
    uri: &str,
    weather: Weather,
) -> bool {
    let patience = office.patience();
    office.call_for_help(phone, uri);
    office.wait("the voice, or the end of the call", patience, |o| {
        o.heard_recording(phone) > 0 || has_ended(o, phone)
    });
    is(office, phone, State::Talking) && hears_the_engine(office, phone, weather)
}

/// A phone hears what the engine plays, without gaps apart from those that the network makes.
/// `false` if a storm has ended the call meanwhile.
pub fn hears_the_engine(office: &mut Office, phone: PhoneId, weather: Weather) -> bool {
    let before = office.heard_recording(phone);
    office.run(5 * SECOND);
    let heard = office.heard_recording(phone) - before;
    if !is(office, phone, State::Talking) {
        assert_eq!(weather, Weather::Storm, "the call has ended");
        return false;
    }
    // Each of the 250 packets passes the network once.
    let enough = match weather {
        Weather::Fine => 248..=252,
        Weather::EveryThird => 160..=175,
        Weather::Storm => 120..=250,
    };
    assert!(
        enough.contains(&heard),
        "{heard} of 250 packets came, not {enough:?}"
    );
    true
}

/// Everyone who is still in a call hangs up, and nothing may be left.
pub fn close(mut office: Office) {
    for phone in 0..office.phones.len() {
        office.hang_up(phone);
    }
    for line in 0..office.lines.len() {
        office.hang_up(Who::Outside(line));
    }
    office.close();
}

/// Both hear each other, without gaps apart from those that the network makes.
pub fn check_sound(office: &mut Office, a: impl Into<Who>, b: impl Into<Who>, weather: Weather) {
    let (a, b) = (a.into(), b.into());
    // Whoever calls in on a line hears nothing before its `ACK` is here, and that can get lost.
    if [a, b].iter().any(|who| matches!(who, Who::Outside(_))) {
        let hear_each_other = office.wait("both to hear each other", 5 * SECOND, |office| {
            office.heard(a, b) > 0 && office.heard(b, a) > 0
        });
        // That happens only in a storm.
        if !hear_each_other {
            return;
        }
    }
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
