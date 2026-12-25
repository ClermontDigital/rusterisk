//! Where a desk phone is at home, and what that means for its calls to emergency services.
//! Signalling knows the home, the exchange counts by it, and the engine tells both after a start
//! what there was before.

use std::time::Duration;

use link::{Entry, Store};
use office::{End, Office, PhoneId, Setup, State};
use types::{
    Caller, Where,
    limits::{HOME_MISSING, HOME_STAYS, RECORD_WHOLE_OF_DEVICE},
};

use crate::common::{SECOND, close, has_ended, is};

const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(60 * 60);

/// The phone of 101.
const PHONE: PhoneId = 0;
/// The phone of 102, which calls 101 to see where it rings.
const COLLEAGUE: PhoneId = 1;
/// Another phone, on which somebody has set up what belongs to the one of 101.
const OTHER: PhoneId = 2;

fn open() -> Office {
    let setup = Setup {
        extensions: vec![("101", 1), ("102", 1), ("103", 1)],
        ..Setup::default()
    };
    let mut office = setup.open();
    office.phones[OTHER].user = office.phones[PHONE].user.clone();
    office.phones[OTHER].password = office.phones[PHONE].password.clone();
    office
}

fn signs_in(office: &mut Office, phone: PhoneId) {
    office.phones[phone].registered_until = None;
    office.do_with(phone, |phone, now| phone.register(now));
    office.wait("the phone to sign in", SECOND, |o| {
        o.phones[phone].registered_until.is_some()
    });
}

fn signs_out(office: &mut Office, phone: PhoneId) {
    office.do_with(phone, |phone, now| phone.unregister(now));
    office.wait("the phone to sign out", SECOND, |o| {
        o.phones[phone].registered_until.is_none()
    });
}

/// While it is switched off.
fn moves(office: &mut Office, phone: PhoneId, last: u8) {
    let phone = &mut office.phones[phone];
    phone.address = ([192, 168, 1, last], phone.address.port()).into();
    phone.believes(phone.address);
}

/// Somebody calls 101, and only this phone rings.
#[track_caller]
fn rings(office: &mut Office, phone: PhoneId) {
    office.dial(COLLEAGUE, "101");
    office.wait("a phone to ring", SECOND, |o| {
        is(o, PHONE, State::Ringing) || is(o, OTHER, State::Ringing)
    });
    for it in [PHONE, OTHER] {
        assert_eq!(is(office, it, State::Ringing), it == phone, "phone {it}");
    }
    office.hang_up(COLLEAGUE);
    office.wait("the call to end", SECOND, |o| {
        has_ended(o, phone) && has_ended(o, COLLEAGUE)
    });
}

/// How many calls to 000 of this phone are written down at once, before one has to wait. In each of
/// them somebody hears that there is no line, and hangs up.
#[track_caller]
fn whole(office: &mut Office, phone: PhoneId) -> usize {
    let is_whole = |_: &usize| {
        let before = office.journal.len();
        office.call_for_help(phone, "sip:000@192.168.1.2");
        office.wait("the voice", SECOND, |o| o.heard_recording(phone) > 0);
        assert!(is(office, phone, State::Talking));
        office.hang_up(phone);
        office.run(SECOND / 10);
        assert!(is(office, phone, State::Ended(End::HungUpHere)));
        let phone = office.phone(phone);
        let written = &office.journal[before..];
        assert!(written.len() <= 1, "{written:?}");
        let mut written = written.iter();
        written.any(|(store, entry)| match entry {
            Entry::Emergency {
                by: Caller::Device(device),
                address,
                more: 0,
                waited: 0,
                ..
            } => {
                assert_eq!(*store, Store::Emergency);
                assert_eq!(device.as_str(), phone.user);
                assert_eq!(*address, Where::Direct(phone.address.ip()));
                true
            }
            other => panic!("{other:?}"),
        })
    };
    (0..100).take_while(is_whole).count()
}

/// Somebody else has the password of a phone, signs in elsewhere and dials again and again. The
/// phone at home has all that is there for it, and a new start of the engine changes nothing.
#[test]
fn whoever_signs_in_elsewhere_uses_up_nothing_of_the_phone_at_home() {
    for restarts in [false, true] {
        let mut office = open();
        signs_in(&mut office, COLLEAGUE);
        signs_in(&mut office, PHONE);
        assert!(office.is_at_home(PHONE));
        rings(&mut office, PHONE);

        signs_in(&mut office, OTHER);
        let expected = |office: &mut Office| {
            assert!(office.is_at_home(PHONE) && !office.is_at_home(OTHER));
            rings(office, OTHER);
        };
        expected(&mut office);
        assert_eq!(whole(&mut office, OTHER), RECORD_WHOLE_OF_DEVICE);
        if restarts {
            office.restart();
            expected(&mut office);
        }
        assert_eq!(whole(&mut office, PHONE), RECORD_WHOLE_OF_DEVICE);
        if restarts {
            office.restart();
            expected(&mut office);
        }
        for phone in [PHONE, OTHER] {
            assert_eq!(whole(&mut office, phone), 0, "phone {phone}");
        }
        close(office);
    }
}

/// A phone goes to another place for good. It rings there at once. It is at home there when it was
/// missing at the old place for a month and has stayed for an hour, also if the engine has started
/// again in between.
#[test]
fn a_home_moves_after_a_month_and_an_hour() {
    for (away, is_long) in [(HOME_MISSING - 2 * HOUR, false), (HOME_MISSING, true)] {
        let mut office = open();
        signs_in(&mut office, PHONE);
        signs_out(&mut office, PHONE);
        assert!(office.is_at_home(PHONE));
        office.run(away / 2);
        office.restart();
        assert!(office.is_at_home(PHONE));
        office.run(away / 2);

        moves(&mut office, PHONE, 50);
        signs_in(&mut office, PHONE);
        signs_in(&mut office, COLLEAGUE);
        rings(&mut office, PHONE);
        office.run(HOME_STAYS - MINUTE);
        assert!(!office.is_at_home(PHONE));
        // Meanwhile it signs in again, as phones do every few minutes.
        office.run(6 * MINUTE);
        assert_eq!(office.is_at_home(PHONE), is_long, "{away:?}");
        rings(&mut office, PHONE);

        // Somebody else at the old place is where this phone was at home. The two count apart.
        moves(&mut office, OTHER, 101);
        signs_in(&mut office, OTHER);
        for _ in 0..2 {
            assert_eq!(office.is_at_home(PHONE), is_long);
            assert_eq!(office.is_at_home(OTHER), !is_long);
            office.restart();
        }
        for phone in [PHONE, OTHER] {
            assert_eq!(whole(&mut office, phone), RECORD_WHOLE_OF_DEVICE);
        }
        office.restart();
        for phone in [PHONE, OTHER] {
            assert_eq!(whole(&mut office, phone), 0, "phone {phone}");
        }
        close(office);
    }
}
