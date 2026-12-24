//! What a release must not know. The tests inside the crate always have the numbers that break
//! something, so this looks from outside.

#![cfg(not(feature = "faults"))]
#![allow(clippy::unwrap_used)]

use std::{sync::Arc, time::Duration};

use calls::{Exchange, Input, Output, Settings};
use link::{Device, Extension, FORMAT, Site};
use types::{
    Caller, Cause, DatabaseId, DeviceId, DeviceKind, Dialled, DisplayName, ExtensionNumber, Lane,
    LegId, Maker, Now, RecordId, Repeatable, Sdp, Secret, SignalEvent, SignalOrder, SipDigest,
    Timestamp,
};

#[test]
fn numbers_that_break_something_do_not_exist() {
    let id = DeviceId::parse("d0000000000000101").unwrap();
    let phone = Device {
        id: id.clone(),
        kind: DeviceKind::Desk,
        digest: SipDigest::new(&id, &Secret::parse("example").unwrap()),
        connection_key: None,
        can_wake: false,
        may_listen: true,
    };
    let site = Site {
        format: FORMAT,
        database: DatabaseId::generate(&mut Repeatable::new(1)),
        revision: 1,
        zone: "Australia/Brisbane".into(),
        extensions: vec![Extension {
            number: ExtensionNumber::parse("101").unwrap(),
            name: DisplayName::parse("Phone 101").unwrap(),
            devices: vec![phone],
            mailbox: None,
        }],
        trunks: Vec::new(),
        emergency: Vec::new(),
    };
    let random = Box::new(Repeatable::new(1));
    let mut exchange = Exchange::new(Settings::default(), Arc::new(site), random);
    let now = Now {
        since_start: Duration::from_secs(1),
        wall: Timestamp::UNIX_EPOCH,
    };
    for (n, number) in (1..).zip(["*990", "*991", "*992", "*993"]) {
        let leg = LegId {
            maker: Maker::Signalling,
            lane: Lane::Ordinary,
            n,
        };
        let called = SignalEvent::Called {
            leg,
            record: RecordId::generate(&mut Repeatable::new(n)),
            from: Caller::Device(id.clone()),
            address: [192, 168, 1, 1].into(),
            dialled: Dialled::parse(number).unwrap(),
            unknown: None,
            shown: None,
            sdp: Sdp::new("an offer"),
        };
        let mut out = Vec::new();
        exchange.handle(now, Input::Signal(called), &mut out);
        let why = Cause::NotFound;
        let end = Output::Signal(SignalOrder::End { leg, why });
        assert!(out.contains(&end), "{number}: {out:?}");
    }
}
