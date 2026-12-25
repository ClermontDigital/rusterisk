use std::{fmt::Debug, net::IpAddr};

use proptest::prelude::*;
use types::{
    CallId, Caller, Cause, DatabaseId, DeviceId, Dialled, ExtensionId, ExtensionNumber, FullNumber,
    GivenName, JournalId, KeyHash, MessageId, OfficeId, PhoneModel, RecordId, Repeatable,
    RequestId, TrunkId, TrunkState, UseId, WayIn, Where, limits,
};

use super::*;
use crate::{
    Allow, Broken, Budget, EmergencyState, EngineStatus, Entry, LineStatus, OfficeStatus, PROTOCOL,
    Party, PhoneStatus, Tried, Way, check,
    sample::{SMALL, largest, small},
};

fn frame(json: &[u8]) -> Vec<u8> {
    let length = u32::try_from(json.len()).unwrap();
    [&length.to_be_bytes(), json].concat()
}

fn read<M: Message + Debug>(bytes: &[u8]) -> Result<Option<Result<M, Unreadable>>, FrameError> {
    let mut reader = Reader::new();
    reader.add(bytes);
    reader.next()
}

/// The only message in these bytes.
#[track_caller]
fn read_one<M: Message + Debug>(bytes: &[u8]) -> Result<M, Unreadable> {
    let mut reader = Reader::<M>::new();
    reader.add(bytes);
    let message = reader.next().unwrap().expect("a whole message");
    assert!(reader.next().unwrap().is_none());
    message
}

#[track_caller]
fn reads_back<M: Message + Debug + PartialEq>(message: &M) {
    let bytes = write(message).unwrap();
    assert_eq!(read_one::<M>(&bytes).as_ref(), Ok(message));
}

fn at(second: i64) -> Timestamp {
    Timestamp::from_second(1_798_000_000 + second).unwrap()
}

fn device() -> DeviceId {
    DeviceId::parse("d3f9c2a81b7e4d605").unwrap()
}

fn dialled() -> Dialled {
    Dialled::parse("000").unwrap()
}

fn extension() -> ExtensionId {
    small().extensions[0].id
}

fn record() -> RecordId {
    RecordId::parse("00112233445566778899aabbccddeeff").unwrap()
}

fn message() -> MessageId {
    MessageId::generate(&mut Repeatable::new(8))
}

fn ours() -> FullNumber {
    FullNumber::parse("+61733334444").unwrap()
}

fn orders() -> Vec<Order> {
    vec![
        Order::Hello {
            protocol: PROTOCOL,
            journal: None,
            calls_seen: 0,
            emergency_seen: 0,
            lines_seen: 0,
        },
        Order::Hello {
            protocol: PROTOCOL,
            journal: Some(JournalId::generate(&mut Repeatable::new(1))),
            calls_seen: u64::MAX,
            emergency_seen: 1,
            lines_seen: 2,
        },
        Order::Alive,
        Order::Apply {
            site: Box::new(small()),
            allow: Allow {
                remove_all_phones: true,
                ..Allow::default()
            },
        },
        Order::Status,
        Order::Seen {
            store: Store::Emergency,
            seq: 7,
        },
        Order::Seen {
            store: Store::Lines,
            seq: 8,
        },
        Order::Ticket {
            request: RequestId(2),
            device: device(),
            hash: KeyHash::of("example-ticket"),
        },
        Order::MarkHeard {
            request: RequestId(3),
            extension: extension(),
            message: message(),
        },
        Order::DeleteMessage {
            request: RequestId(4),
            extension: extension(),
            message: message(),
        },
        Order::EraseMessages {
            request: RequestId(5),
            extension: extension(),
        },
    ]
}

fn entries() -> Vec<Entry> {
    let address = "192.168.1.20".parse().unwrap();
    let id = UseId::generate(&mut Repeatable::new(6));
    let phone = Party::Extension {
        id: extension(),
        number: ExtensionNumber::parse("101").unwrap(),
        device: device(),
    };
    let line = |number| Party::Line {
        trunk: TrunkId(1),
        number,
    };
    let began = |from| Entry::Began {
        record: record(),
        from,
        dialled: Dialled::parse("*99").unwrap(),
    };
    let line_began = |way, outside, extension| Entry::LineBegan {
        id,
        record: record(),
        trunk: TrunkId(1),
        way,
        outside,
        ours: ours(),
        extension,
        emergency: false,
    };
    let emergency = |by, office, tried| Entry::Emergency {
        record: record(),
        address: match by {
            Caller::Stranger(WayIn::Tls(_)) => Where::Front(address),
            _ => Where::Direct(address),
        },
        by,
        dialled: dialled(),
        office,
        tried,
        connected: false,
        more: u32::MAX,
        more_tried: u32::MAX,
        more_connected: u32::MAX,
        waited: u32::MAX,
    };
    let mut entries = vec![
        Entry::Started,
        began(phone.clone()),
        began(line(None)),
        began(line(Dialled::parse("+61733334444"))),
        began(Party::Stranger(WayIn::LocalNetwork)),
        began(Party::Stranger(WayIn::Tls(GivenName::new(device())))),
        Entry::Rings {
            record: record(),
            extensions: vec![extension(); limits::MEMBERS_PER_GROUP],
        },
        Entry::Answered {
            record: record(),
            by: phone.clone(),
            instead_of: None,
        },
        Entry::Answered {
            record: record(),
            by: line(None),
            instead_of: Some(phone),
        },
        Entry::MessageLeft {
            record: record(),
            extension: extension(),
            message: message(),
            seconds: 180,
        },
        Entry::Joined {
            record: record(),
            into: RecordId::generate(&mut Repeatable::new(7)),
        },
        Entry::Ended {
            record: record(),
            rang: 5,
            talked: 60,
            why: Cause::HungUp,
        },
        line_began(Way::Out, Some(dialled()), Some(extension())),
        line_began(Way::In, None, None),
        Entry::LineEnded {
            id,
            extension: Some(extension()),
            answered: Some(at(5)),
            seconds: 60,
            heard: true,
            why: Cause::LimitReached,
            code: None,
            unlisted: None,
        },
        Entry::LineEnded {
            id,
            extension: None,
            answered: None,
            seconds: 0,
            heard: false,
            why: Cause::NoTrunk,
            code: Some(403),
            unlisted: None,
        },
        Entry::LineEnded {
            id,
            extension: None,
            answered: None,
            seconds: 0,
            heard: false,
            why: Cause::MadeRoom,
            code: None,
            unlisted: Some("2001:db8::9".parse().unwrap()),
        },
        emergency(Caller::Stranger(WayIn::LocalNetwork), None, None),
        emergency(
            Caller::Stranger(WayIn::Tls(GivenName::new(device()))),
            Some(OfficeId(1)),
            Some(Tried {
                trunk: TrunkId(1),
                shown: ours(),
            }),
        ),
        Entry::Trunk {
            trunk: TrunkId(1),
            state: TrunkState::NoReply,
        },
        Entry::LimitReached {
            limit: "legs".into(),
            device: None,
        },
        Entry::RanAlone {
            from: at(0),
            to: at(60),
        },
    ];
    let budgets = [
        Budget::Site,
        Budget::Overseas,
        Budget::Line(TrunkId(1)),
        Budget::Extension(extension()),
        Budget::Diversion(ours()),
    ];
    entries.extend(budgets.map(|what| Entry::Spent { what, percent: 80 }));
    entries
}

fn events() -> Vec<Event> {
    let call = CallId::generate(&mut Repeatable::new(1));
    let mut events = vec![
        Event::Hello {
            protocol: PROTOCOL,
            formats: vec![1],
            database: Some(DatabaseId::generate(&mut Repeatable::new(2))),
            revision: 7,
            set_aside: Some(8),
            journal: JournalId::generate(&mut Repeatable::new(3)),
            uses_lines: true,
        },
        Event::Alive,
        Event::Applied {
            revision: 8,
            saved: true,
        },
        Event::Rejected {
            revision: 8,
            why: vec![Broken {
                row: "site".into(),
                rule: "a rule".into(),
            }],
        },
        Event::Status(Box::new(status(3))),
        Event::Done {
            request: RequestId(1),
            failed: Some("the disk is full".into()),
        },
        Event::Ring {
            call,
            extension: extension(),
        },
        Event::RingOver {
            call,
            answered: true,
        },
    ];
    events.extend((1..).zip(entries()).map(|(seq, entry)| Event::Journal {
        store: Store::Calls,
        seq,
        at: at(0),
        entry,
    }));
    events
}

fn status(phones: usize) -> EngineStatus {
    let mut random = Repeatable::new(4);
    // As long as each part can be.
    let address: IpAddr = "2001:db8:ffff:ffff:ffff:ffff:ffff:ffff".parse().unwrap();
    let phone = |n| PhoneStatus {
        device: DeviceId::generate(&mut random),
        // In JSON, no is longer than yes.
        address: Where::Direct(address),
        also_at: (n < limits::SECOND_PLACES_TOLD).then_some(address),
        since: at(0) + jiff::SignedDuration::from_nanos(123_456_789),
        model: PhoneModel::of(&"m".repeat(limits::MODEL_CHARACTERS)),
        replies: [Some(false), None, Some(true)][n % 3],
    };
    EngineStatus {
        version: "0.1.0".into(),
        revision: 7,
        saved: true,
        takes_apps: true,
        takes_messages: true,
        legs: 2,
        emergency_legs: 0,
        memory_kb: 40_000,
        processor_ms: u64::MAX,
        phones: (0..phones).map(phone).collect(),
        lines: (0..limits::TRUNKS).map(line).collect(),
        offices: [
            EmergencyState::LineAnswers,
            EmergencyState::OtherOffice,
            EmergencyState::NoTrunkAnswers,
            EmergencyState::NoRoute,
        ]
        .map(|emergency| OfficeStatus {
            office: OfficeId(1),
            emergency,
        })
        .to_vec(),
        minutes: 1000,
        overseas_minutes: 2,
        dropped: vec![("2001:db8::1".parse().unwrap(), 9)],
        // As many characters as the contract allows.
        warnings: vec!["w".repeat(200).into(); limits::WARNINGS_TOLD],
    }
}

fn line(n: usize) -> LineStatus {
    let address: IpAddr = "2001:db8:ffff:ffff:ffff:ffff:ffff:ffff".parse().unwrap();
    let longest = Dialled::parse(&"7".repeat(limits::DIALLED_CHARACTERS)).unwrap();
    LineStatus {
        trunk: TrunkId(u32::MAX - u32::try_from(n).unwrap()),
        state: TrunkState::NoReply,
        since: at(0),
        calls: 3,
        minutes: 100,
        seen_at: Some(address),
        seen_port: Some(u16::MAX),
        unlisted: vec![address; limits::STRANGE_THINGS_TOLD],
        unknown: vec![longest; limits::STRANGE_THINGS_TOLD],
        // In JSON, no is longer than yes.
        lacks_password: false,
        signed_in_elsewhere: false,
        held_back: false,
        why_failed: Some("w".repeat(limits::WHY_FAILED_CHARACTERS).into()),
    }
}

#[test]
fn every_message_reads_back() {
    orders().iter().for_each(reads_back);
    events().iter().for_each(reads_back);
}

/// `tests/` writes these by hand, so they must not change by accident.
#[test]
fn how_messages_look() {
    let json = |message: &Order| serde_json::to_string(message).unwrap();
    assert_eq!(json(&Order::Alive), r#""Alive""#);
    let seen = Order::Seen {
        store: Store::Calls,
        seq: 7,
    };
    assert_eq!(json(&seen), r#"{"Seen":{"store":"Calls","seq":7}}"#);
    let journal = Event::Journal {
        store: Store::Emergency,
        seq: 3,
        at: at(0),
        entry: Entry::Emergency {
            record: record(),
            by: Caller::Device(device()),
            address: Where::Direct("192.168.1.20".parse().unwrap()),
            dialled: dialled(),
            office: Some(OfficeId(1)),
            tried: Some(Tried {
                trunk: TrunkId(1),
                shown: ours(),
            }),
            connected: true,
            more: 7,
            more_tried: 2,
            more_connected: 1,
            waited: 20,
        },
    };
    assert_eq!(
        serde_json::to_string(&journal).unwrap(),
        concat!(
            r#"{"Journal":{"store":"Emergency","seq":3,"at":"2026-12-23T04:26:40Z","entry":"#,
            r#"{"Emergency":{"record":"00112233445566778899aabbccddeeff","#,
            r#""by":{"Device":"d3f9c2a81b7e4d605"},"address":"192.168.1.20","#,
            r#""encrypted":false,"dialled":"000","office":1,"#,
            r#""tried":{"trunk":1,"shown":"+61733334444"},"connected":true,"#,
            r#""more":7,"more_tried":2,"more_connected":1,"waited":20}}}}"#
        )
    );
    let ticket = Order::Ticket {
        request: RequestId(2),
        device: device(),
        hash: KeyHash::parse(&"0f".repeat(32)).unwrap(),
    };
    let expected = format!(
        r#"{{"Ticket":{{"request":2,"device":"d3f9c2a81b7e4d605","hash":"{}"}}}}"#,
        "0f".repeat(32)
    );
    assert_eq!(json(&ticket), expected);
    let mut phone = PhoneStatus {
        device: device(),
        address: Where::Direct("192.168.1.20".parse().unwrap()),
        also_at: None,
        since: at(0),
        model: PhoneModel::of("Example T1 2.0"),
        replies: Some(true),
    };
    assert_eq!(
        serde_json::to_string(&phone).unwrap(),
        concat!(
            r#"{"device":"d3f9c2a81b7e4d605","address":"192.168.1.20","encrypted":false,"#,
            r#""since":"2026-12-23T04:26:40Z","model":"Example T1 2.0","replies":true}"#
        )
    );
    phone.address = Where::Front(phone.address.ip());
    phone.also_at = Some("203.0.113.9".parse().unwrap());
    let said = r#""address":"192.168.1.20","encrypted":true,"also_at":"203.0.113.9","since":"#;
    let phone = serde_json::to_string(&phone).unwrap();
    assert!(phone.contains(said), "{phone}");
    // The file says exactly what a site looks like.
    let site: serde_json::Value = serde_json::from_str(SMALL).unwrap();
    assert_eq!(serde_json::to_value(small()).unwrap(), site);
}

#[test]
fn the_largest_site_fits() {
    let site = largest();
    assert_eq!(check(&site), Ok(()));
    let order = Order::Apply {
        site: Box::new(site),
        allow: Allow::default(),
    };
    let bytes = write(&order).unwrap();
    // With some room for what a later version adds.
    let most = limits::APPLY_BYTES * 9 / 10;
    assert!(bytes.len() < most, "{} bytes", bytes.len());
    reads_back(&order);
}

#[test]
fn the_largest_status_and_refusal_fit() {
    reads_back(&Event::Status(Box::new(status(limits::DEVICES))));
    // Everything is wrong with this one.
    let mut site = largest();
    for extension in &mut site.extensions {
        extension.seconds = 0;
        for device in &mut extension.devices {
            device.connection_key = None;
        }
    }
    let why = check(&site).unwrap_err();
    assert!(why.len() > 1_000);
    let event = Event::rejected(site.revision, why);
    reads_back(&event);
    let Event::Rejected { why, .. } = event else {
        panic!("{event:?}");
    };
    assert_eq!(why.len(), limits::BROKEN_ROWS_TOLD);
}

/// The engine counts its memory with this.
#[test]
fn the_largest_entry_of_the_journal_has_a_limit() {
    let rings = Entry::Rings {
        record: record(),
        extensions: vec![extension(); limits::PHONES_PER_CALL],
    };
    for entry in entries().into_iter().chain([rings]) {
        let event = Event::Journal {
            // The one with the longest name.
            store: Store::Emergency,
            seq: u64::MAX,
            at: Timestamp::MAX,
            entry,
        };
        let bytes = write(&event).unwrap().len() - LENGTH;
        let most = limits::JOURNAL_ENTRY_BYTES;
        assert!(bytes <= most, "{bytes} bytes: {event:?}");
    }
}

#[test]
fn bytes_can_come_in_any_pieces() {
    let expected = orders();
    let bytes: Vec<u8> = expected.iter().flat_map(|o| write(o).unwrap()).collect();
    for size in [1, 2, 3, 4, 5, 7, 100, bytes.len()] {
        let mut reader = Reader::<Order>::new();
        let mut found = Vec::new();
        for piece in bytes.chunks(size) {
            reader.add(piece);
            while let Some(message) = reader.next().unwrap() {
                found.push(message.unwrap());
            }
        }
        assert_eq!(found, expected, "in pieces of {size}");
        assert!(reader.next().unwrap().is_none());
    }
}

#[test]
fn hostile_lengths() {
    let is_refused = |bytes: &[u8]| matches!(read::<Order>(bytes), Err(FrameError::Length(_)));
    assert!(is_refused(&[0, 0, 0, 0]));
    assert!(is_refused(&[0xff; 4]));
    assert!(is_refused(&[0x7f, 0xff, 0xff, 0xff]));
    assert!(is_refused(b"GET / HTTP/1.1\r\n\r\n"));
    let longest = |length: usize| u32::try_from(length).unwrap().to_be_bytes();
    assert!(is_refused(&longest(limits::APPLY_BYTES + 1)));
    // As long as allowed, and none of it is here yet.
    assert!(matches!(
        read::<Order>(&longest(limits::APPLY_BYTES)),
        Ok(None)
    ));
    // The engine sends nothing as long as a site.
    assert!(matches!(
        read::<Event>(&longest(limits::MESSAGE_BYTES + 1)),
        Err(FrameError::Length(_))
    ));
    // Less than a length, and nothing at all.
    assert!(matches!(read::<Order>(&[0, 0, 1]), Ok(None)));
    assert!(matches!(read::<Order>(&[]), Ok(None)));
}

#[test]
fn a_length_is_not_believed_before_the_bytes_are_here() {
    let mut reader = Reader::<Order>::new();
    let length = u32::try_from(limits::APPLY_BYTES).unwrap();
    reader.add(&length.to_be_bytes());
    assert!(reader.next().unwrap().is_none());
    assert!(reader.bytes.capacity() < 100);
}

#[test]
fn only_a_site_can_be_as_long_as_one() {
    let mut json = br#"{"Seen":{"store":"Calls","seq":7}}"#.to_vec();
    json.resize(limits::MESSAGE_BYTES, b' ');
    assert!(read_one::<Order>(&frame(&json)).is_ok());
    json.push(b' ');
    let found = read::<Order>(&frame(&json));
    assert!(matches!(found, Err(FrameError::Length(_))), "{found:?}");
}

/// Exactly as long as allowed, and then one byte more.
#[test]
fn what_is_too_long_is_not_sent() {
    fn has_a_border<M: Message>(longest: usize, message: impl Fn(String) -> M) {
        let rest = write(&message(String::new())).unwrap().len() - LENGTH;
        let fits = "x".repeat(longest - rest);
        let sent = write(&message(fits.clone())).unwrap();
        assert_eq!(sent.len(), LENGTH + longest);
        let refused = write(&message(fits + "x"));
        let Err(FrameError::Length(length)) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(length, longest + 1);
    }
    has_a_border(limits::MESSAGE_BYTES, |text| Event::Done {
        request: RequestId(1),
        failed: Some(text.into()),
    });
    has_a_border(limits::APPLY_BYTES, |text| {
        let mut site = Box::new(small());
        site.zone = text.into();
        let allow = Allow::default();
        Order::Apply { site, allow }
    });
}

#[test]
fn a_message_that_cannot_be_read_does_not_hide_the_next() {
    for bad in [
        "{}",
        "[]",
        "null",
        "{",
        "\"alive\"",
        "\"Alive\" \"Alive\"",
        "{\"Seen\":{\"store\":\"Calls\"}}",
        "{\"Seen\":{\"store\":\"Calls\",\"seq\":-1}}",
        "{\"Dial\":{\"number\":\"000\"}}",
        "\0",
        &"[".repeat(100_000),
    ] {
        let mut reader = Reader::<Order>::new();
        reader.add(&frame(bad.as_bytes()));
        reader.add(&write(&Order::Alive).unwrap());
        let first = reader.next().unwrap().unwrap();
        assert!(matches!(first, Err(Unreadable::Other { .. })), "{first:?}");
        assert_eq!(reader.next().unwrap(), Some(Ok(Order::Alive)));
    }
    let not_text = read_one::<Order>(&frame(&[0xff; 9]));
    assert!(matches!(not_text, Err(Unreadable::Other { .. })));
}

#[test]
fn an_entry_of_a_newer_engine_is_kept() {
    let json = r#"{"Journal":{"store":"Calls","seq":12,"at":"2026-12-24T01:00:00Z",
        "entry":{"QueueLeft":{"after":30}}}}"#;
    let expected = Unreadable::Entry {
        store: Store::Calls,
        seq: 12,
        at: "2026-12-24T01:00:00Z".parse().unwrap(),
        json: r#"{"QueueLeft":{"after":30}}"#.into(),
    };
    assert_eq!(read_one::<Event>(&frame(json.as_bytes())), Err(expected));
}

/// Such as a caller who came in by a way that this server does not know yet, or a new reason why a
/// call ended. What comes after that entry is read as always.
#[test]
fn a_word_that_only_a_newer_engine_knows_holds_up_nothing() {
    let caller = concat!(
        r#"{"Emergency":{"address":"203.0.113.9","by":{"StrangerByMast":"d3f9c2a81b7e4d605"},"#,
        r#""connected":false,"dialled":"000","office":null,"#,
        r#""record":"00112233445566778899aabbccddeeff","tried":null}}"#,
    );
    let reason = concat!(
        r#"{"Ended":{"rang":0,"record":"00112233445566778899aabbccddeeff","#,
        r#""talked":0,"why":"LineFull"}}"#,
    );
    let read = |store: Store, entry: &str| {
        let journal =
            format!(r#"{{"Journal":{{"store":"{store:?}","seq":1,"at":"2026-12-24T01:00:00Z","#);
        let json = format!(r#"{journal}"entry":{entry}}}}}"#);
        let mut reader = Reader::<Event>::new();
        reader.add(&frame(json.as_bytes()));
        reader.add(&write(&Event::Alive).unwrap());
        let first = reader.next().unwrap().unwrap();
        assert_eq!(reader.next().unwrap(), Some(Ok(Event::Alive)));
        first
    };
    for (store, entry, unknown, known) in [
        (
            Store::Emergency,
            caller,
            "StrangerByMast",
            "StrangerOverTls",
        ),
        (Store::Calls, reason, "LineFull", "DeviceFull"),
    ] {
        let expected = Unreadable::Entry {
            store,
            seq: 1,
            at: "2026-12-24T01:00:00Z".parse().unwrap(),
            json: entry.into(),
        };
        assert_eq!(read(store, entry), Err(expected));
        // Nothing else in it was wrong.
        assert!(read(store, &entry.replace(unknown, known)).is_ok());
    }
}

#[test]
fn a_site_that_cannot_be_read_says_which_one_it_was() {
    let order = |change: fn(&mut serde_json::Value)| {
        let mut site = serde_json::from_str(SMALL).unwrap();
        change(&mut site);
        let allow = Allow::default();
        let order = serde_json::json!({ "Apply": { "site": site, "allow": allow } });
        read_one::<Order>(&frame(order.to_string().as_bytes()))
    };
    assert!(order(|_| ()).is_ok());
    for change in [
        (|site| site["queues"] = true.into()) as fn(&mut serde_json::Value),
        |site| site["extensions"][0]["number"] = "0101".into(),
        |site| site["extensions"][0]["devices"][0]["id"] = "anna".into(),
        |site| site["extensions"][0]["devices"][0]["digest"] = "".into(),
        |site| site["extensions"][0]["colour"] = "red".into(),
        |site| site["extensions"][0]["mailbox"] = 1.into(),
        |site| site["trunks"][0]["networks"][0] = "203.0.113.0/33".into(),
        |site| site["trunks"][0]["sign_in"]["realm"] = "x".into(),
        |site| site["emergency"][0]["number"] = "000".into(),
        |site| site["trunks"] = serde_json::Value::Null,
    ] {
        let found = order(change);
        assert!(
            matches!(found, Err(Unreadable::Site { revision: 7, .. })),
            "{found:?}"
        );
    }
}

/// From a server that is older than this engine.
#[test]
fn a_site_of_an_earlier_version_is_refused_with_the_reason() {
    let json = r#"{"Apply":{"site":{"format":1,"database":"5f0c6d1e2b3a49788796a5b4c3d2e1f0",
        "revision":9,"zone":"UTC","extensions":[],"trunks":[],"emergency":[]},
        "allow":{"remove_all_phones":false,"other_database":false,"remove_emergency":false}}}"#;
    let Err(Unreadable::Site { revision, why }) = read_one::<Order>(&frame(json.as_bytes())) else {
        panic!("it was read");
    };
    assert_eq!(revision, 9);
    assert!(why.starts_with("missing field `offices`"), "{why}");
}

/// The reason goes into logs and back over the connection.
#[test]
fn no_reason_quotes_a_value() {
    const SECRET: &str = "hunter2hunter2hunter2hunter2hunt";
    let reason = |json: String| match read_one::<Order>(&frame(json.as_bytes())) {
        Err(Unreadable::Site { why, .. } | Unreadable::Other { why }) => why,
        other => panic!("{other:?}"),
    };
    let apply = |from: &str, to: &str| {
        assert!(SMALL.contains(from), "{from}");
        let site = SMALL.replacen(from, to, 1);
        let allow = serde_json::to_string(&Allow::default()).unwrap();
        reason(format!(r#"{{"Apply":{{"site":{site},"allow":{allow}}}}}"#))
    };
    let secret = format!("\"{SECRET}\"");
    // Wrong in itself, and in a place where something else belongs.
    for from in [
        "\"4448482b460c0d39e4aeb9cf9c69898a\"",
        "\"c018c41c1afaf2c0b66c64f97d0ee135657b699ad260f299234cd40a5d625e0e\"",
        "\"d3f9c2a81b7e4d605\"",
        "\"4f1d7c0a92be4e35a8d6b3097c21e5f8\"",
        "\"Desk\"",
        "\"National\"",
        "\"203.0.113.0/24\"",
        "\"+61733334444\"",
        "\"08:30\"",
        "\"2026-12-25\"",
        "\"NZ\"",
        "\"https://office.example.com\"",
        "{ \"This\": \"example\" }",
        "\"This\"",
        "null",
        "true",
    ] {
        let why = apply(from, &secret);
        assert!(!why.contains("hunter2"), "{why}");
        assert!(why.starts_with("a value is not what"), "{why}");
    }
    let revision = apply("\"revision\": 7", &format!("\"revision\": {secret}"));
    for why in [revision, reason(format!(r#"{{"Hello":{secret}}}"#))] {
        assert!(!why.contains("hunter2"), "{why}");
    }
    let why = apply("\"example\"", "2222222");
    assert!(!why.contains("2222222"), "{why}");
    // What helps to find the mistake is still there.
    let why = apply("\"zone\"", "\"colour\"");
    assert!(why.starts_with("unknown field `colour`"), "{why}");
}

/// A newer side may say more, and must still be understood well enough to say that it is newer.
#[test]
fn a_newer_hello_is_understood() {
    let json = r#"{"Hello":{"protocol":2,"journal":null,"calls_seen":0,"emergency_seen":0,
        "messages_seen":5}}"#;
    let hello = read_one::<Order>(&frame(json.as_bytes())).unwrap();
    assert!(matches!(hello, Order::Hello { protocol: 2, .. }));
}

/// From sides that are older than this one.
#[test]
fn an_older_hello_is_understood() {
    let json = r#"{"Hello":{"protocol":1,"journal":null,"calls_seen":4,"emergency_seen":3}}"#;
    let expected = Order::Hello {
        protocol: 1,
        journal: None,
        calls_seen: 4,
        emergency_seen: 3,
        lines_seen: 0,
    };
    assert_eq!(read_one::<Order>(&frame(json.as_bytes())), Ok(expected));

    let journal = JournalId::generate(&mut Repeatable::new(3));
    let json = format!(
        r#"{{"Hello":{{"protocol":1,"formats":[1],"database":null,"revision":0,"journal":"{journal}"}}}}"#
    );
    let expected = Event::Hello {
        protocol: 1,
        formats: vec![1],
        database: None,
        revision: 0,
        set_aside: None,
        journal,
        uses_lines: false,
    };
    assert_eq!(read_one::<Event>(&frame(json.as_bytes())), Ok(expected));
}

#[test]
fn an_older_and_a_newer_status_are_understood() {
    let json = serde_json::to_string(&status(0)).unwrap();
    let older = json.replace(r#","takes_apps":true,"takes_messages":true"#, "");
    assert_ne!(older, json);
    let expected = EngineStatus {
        takes_apps: false,
        takes_messages: false,
        ..status(0)
    };
    let read = |json: &str| serde_json::from_str::<EngineStatus>(json).unwrap();
    assert_eq!(read(&older), expected);
    let newer = json.replacen('{', r#"{"later":[1],"#, 1);
    assert_eq!(read(&newer), status(0));

    // The same for each phone.
    let json = serde_json::to_string(&status(1)).unwrap();
    let also_at = r#""also_at":"2001:db8:ffff:ffff:ffff:ffff:ffff:ffff","#;
    let older = json.replace(also_at, "");
    assert_ne!(older, json);
    let mut expected = status(1);
    expected.phones[0].also_at = None;
    assert_eq!(read(&older), expected);
    let newer = json.replace(also_at, &format!(r#"{also_at}"later":[1],"#));
    assert_ne!(newer, json);
    assert_eq!(read(&newer), status(1));
}

/// Engines before this one wrote each attempt at once, and said nothing of others or of waiting.
#[test]
fn an_older_and_a_newer_attempt_are_understood() {
    let entry = |connected| Entry::Emergency {
        record: record(),
        by: Caller::Stranger(WayIn::LocalNetwork),
        address: Where::Direct("192.168.1.20".parse().unwrap()),
        dialled: dialled(),
        office: None,
        tried: None,
        connected,
        more: 0,
        more_tried: 0,
        more_connected: 0,
        waited: 0,
    };
    let json = serde_json::to_string(&entry(false)).unwrap();
    // Nor did they know of another way in than a local network.
    assert!(json.contains(r#""by":"Stranger","#), "{json}");
    let with = |old: &str, new: &str| {
        let other = json.replacen(old, new, 1);
        assert_ne!(other, json);
        serde_json::from_str::<Entry>(&other).unwrap()
    };
    let older = [
        r#","more":0,"more_tried":0,"more_connected":0,"waited":0"#,
        r#","more_connected":0,"waited":0"#,
        r#","more_connected":0"#,
    ];
    for fields in older {
        assert_eq!(with(fields, ""), entry(false));
    }
    // They did not say by which way an address is, because it always was the same one.
    assert_eq!(with(r#","encrypted":false"#, ""), entry(false));
    let newer = r#""later":[1],"record""#;
    assert_eq!(with(r#""record""#, newer), entry(false));
}

/// Entries with these words are on the disks of engines and in the databases of servers. Before
/// there was TLS, a stranger was always one on a local network.
#[test]
fn a_stranger_in_a_call_is_written_as_in_a_call_to_000() {
    let began = |from| Entry::Began {
        record: record(),
        from,
        dialled: dialled(),
    };
    for (way, by) in [
        (WayIn::LocalNetwork, r#""Stranger""#),
        (
            WayIn::Tls(GivenName::new(device())),
            r#"{"StrangerOverTls":"d3f9c2a81b7e4d605"}"#,
        ),
    ] {
        assert_eq!(
            serde_json::to_string(&Caller::Stranger(way.clone())).unwrap(),
            by
        );
        let json = format!(
            r#"{{"Began":{{"record":"{}","from":{by},"dialled":"{}"}}}}"#,
            record(),
            dialled().as_str()
        );
        let entry = began(Party::Stranger(way));
        assert_eq!(serde_json::to_string(&entry).unwrap(), json);
        assert_eq!(serde_json::from_str::<Entry>(&json).unwrap(), entry);
    }
    // A name that nobody has proved is no phone, and a phone is no such name.
    for other in [
        r#""StrangerOverTls""#,
        r#"{"StrangerOverTls":"101"}"#,
        r#"{"Stranger":"d3f9c2a81b7e4d605"}"#,
    ] {
        assert!(serde_json::from_str::<Party>(other).is_err(), "{other}");
    }
}

/// An entry with a name of today and other fields is no entry of today.
#[test]
fn an_entry_of_an_older_engine_is_kept_as_it_is() {
    for entry in [
        r#"{"Began":{"dialled":"102","from":{"Device":"d3f9c2a81b7e4d605"},"n":1}}"#,
        r#"{"Call":{"n":1}}"#,
        r#"{"Emergency":{"address":"192.168.1.20","by":"Stranger","connected":false,"dialled":"000","trunk":null}}"#,
    ] {
        let json = format!(
            r#"{{"Journal":{{"store":"Calls","seq":1,"at":"2026-12-24T01:00:00Z","entry":{entry}}}}}"#
        );
        let expected = Unreadable::Entry {
            store: Store::Calls,
            seq: 1,
            at: "2026-12-24T01:00:00Z".parse().unwrap(),
            json: entry.into(),
        };
        assert_eq!(read_one::<Event>(&frame(json.as_bytes())), Err(expected));
    }
}

proptest! {
    #[test]
    fn any_bytes_are_survived(bytes in proptest::collection::vec(any::<u8>(), 0..200)) {
        let mut reader = Reader::<Order>::new();
        reader.add(&bytes);
        while let Ok(Some(_)) = reader.next() {}
        let _ = read::<Event>(&frame(&bytes));
    }

    #[test]
    fn a_message_with_one_wrong_byte_is_survived(
        which in any::<prop::sample::Index>(),
        place in any::<prop::sample::Index>(),
        value in any::<u8>(),
    ) {
        let mut bytes = write(which.get(&events())).unwrap();
        let place = place.index(bytes.len());
        bytes[place] = value;
        let mut reader = Reader::<Event>::new();
        reader.add(&bytes);
        while let Ok(Some(_)) = reader.next() {}
    }
}
