//! What a release must not know. The tests inside the crate always have the numbers that break
//! something, so this looks from outside.

#![cfg(not(feature = "faults"))]
#![allow(clippy::unwrap_used)]

use std::{sync::Arc, time::Duration};

use calls::{Exchange, Input, Output, Settings};
use link::{Device, Entry, Extension, Office, Site, Store};
use types::{
    Caller, Cause, DatabaseId, DeviceId, DeviceKind, Dialled, DisplayName, ExtensionId,
    ExtensionNumber, Lane, LegId, Maker, Now, OfficeId, RecordId, Repeatable, Sdp, Secret,
    SignalEvent, SignalOrder, SipDigest, Timestamp, Where,
};

#[test]
fn numbers_that_break_something_do_not_exist() {
    let id = DeviceId::parse("d0000000000000101").unwrap();
    let phone = Device {
        id: id.clone(),
        kind: DeviceKind::Desk,
        digest: Some(SipDigest::new(&id, &Secret::parse("example").unwrap())),
        connection_key: None,
        can_wake: false,
        office: None,
    };
    let office = Office {
        id: OfficeId(1),
        name: DisplayName::parse("Office").unwrap(),
        networks: vec!["192.168.0.0/16".parse().unwrap()],
        area_code: "07".into(),
    };
    let site = Site {
        revision: 1,
        offices: vec![office],
        extensions: vec![Extension {
            id: ExtensionId::generate(&mut Repeatable::new(2)),
            number: ExtensionNumber::parse("101").unwrap(),
            name: DisplayName::parse("Phone 101").unwrap(),
            devices: vec![phone],
            takes_messages: false,
            shows: None,
            minutes_a_day: None,
            seconds: 30,
            then: None,
            away: false,
        }],
        ..Site::empty(DatabaseId::generate(&mut Repeatable::new(1)))
    };
    let random = Box::new(Repeatable::new(1));
    let mut exchange = Exchange::new(Settings::default(), Arc::new(site), random);
    let now = Now {
        since_start: Duration::from_secs(1),
        wall: Timestamp::UNIX_EPOCH,
    };
    let mut dial = |n, lane, number| {
        let maker = Maker::Signalling;
        let leg = LegId { maker, lane, n };
        let called = SignalEvent::Called {
            leg,
            record: RecordId::generate(&mut Repeatable::new(n)),
            from: Caller::Device(id.clone()),
            address: Where::Direct([192, 168, 1, 1].into()),
            is_at_home: true,
            dialled: Dialled::parse(number).unwrap(),
            unknown: None,
            shown: None,
            sdp: Sdp::new("an offer"),
        };
        let mut out = Vec::new();
        exchange.handle(now, Input::Signal(called), &mut out);
        (leg, out)
    };
    for (n, number) in (1..).zip(["*990", "*991", "*992", "*993", "*994", "*995"]) {
        let (leg, out) = dial(n, Lane::Ordinary, number);
        let why = Cause::NotFound;
        let end = Output::Signal(SignalOrder::End { leg, why });
        assert!(out.contains(&end), "{number}: {out:?}");
    }
    // Where *995 exists, it is refused as well, and breaks the search for the office of whoever
    // calls for help next.
    let (_, out) = dial(0, Lane::Emergency, "000");
    let Some(Output::Journal(Store::Emergency, entry)) = out.last() else {
        panic!("{out:?}");
    };
    let Entry::Emergency { office, .. } = entry else {
        panic!("{entry:?}");
    };
    assert_eq!(*office, Some(OfficeId(1)));
}
