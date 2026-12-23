use std::net::IpAddr;

use link::{Device, Extension, FORMAT};
use types::{
    Caller, ContactId, DatabaseId, Destination, DeviceKind, Dialled, DisplayName, ExtensionNumber,
    Gone, Lane, Maker, OfferId, Repeatable, Sdp, Secret, Shown, Side, SipDigest, SoundKind,
};

use super::*;

const T0: OfferId = OfferId {
    by: Side::Them,
    n: 0,
};
const U0: OfferId = OfferId { by: Side::Us, n: 0 };
/// The leg of the first caller.
const A: LegId = theirs(1);
/// The first leg that the exchange makes.
const B: LegId = ours(1);

const fn theirs(n: u64) -> LegId {
    LegId {
        maker: Maker::Signalling,
        lane: Lane::Ordinary,
        n,
    }
}

const fn ours(n: u64) -> LegId {
    LegId {
        maker: Maker::Exchange,
        lane: Lane::Ordinary,
        n,
    }
}

/// 101 and 102 have one phone each, 103 has three and 104 has none. 911 has one, as an extension
/// that was made before emergency numbers were refused.
fn site() -> Site {
    let phones = [("101", 1), ("102", 1), ("103", 3), ("104", 0), ("911", 1)];
    let extension = |(number, count): (&str, u8)| Extension {
        number: ExtensionNumber::parse(number).unwrap(),
        name: DisplayName::parse(&format!("Phone {number}")).unwrap(),
        devices: (1..=count).map(|n| desk(&device(number, n))).collect(),
        mailbox: None,
    };
    Site {
        format: FORMAT,
        database: DatabaseId::generate(&mut Repeatable::new(1)),
        revision: 1,
        zone: "Australia/Brisbane".into(),
        extensions: phones.map(extension).into(),
        trunks: Vec::new(),
        emergency: Vec::new(),
    }
}

fn desk(id: &DeviceId) -> Device {
    Device {
        id: id.clone(),
        kind: DeviceKind::Desk,
        digest: SipDigest::new(id, &Secret::parse("example").unwrap()),
        connection_key: None,
        can_wake: false,
        may_listen: true,
    }
}

/// The phone `n` of an extension, counted from 1.
fn device(extension: &str, n: u8) -> DeviceId {
    DeviceId::parse(&format!("d{extension:0>14}{n:02}")).unwrap()
}

/// Different for each phone, so that a test notices when two are mixed up.
fn place(extension: &str, n: u8) -> Place {
    let number: u64 = extension.parse().unwrap();
    let last = u8::try_from(number % 100).unwrap();
    Place {
        contact: ContactId(number * 10 + u64::from(n)),
        address: IpAddr::from([192, 168, n, last]),
    }
}

fn sdp(text: &str) -> Sdp {
    Sdp::new(text).unwrap()
}

struct Bench {
    exchange: Exchange,
    now: Duration,
}

impl Bench {
    /// Every phone has signed in.
    fn new() -> Self {
        let mut bench = Self::empty();
        for (extension, count) in [("101", 1), ("102", 1), ("103", 3), ("911", 1)] {
            for n in 1..=count {
                bench.register(extension, n);
            }
        }
        bench
    }

    fn empty() -> Self {
        let random = Box::new(Repeatable::new(1));
        Self {
            exchange: Exchange::new(Settings::default(), Arc::new(site()), random),
            now: Duration::from_secs(1000),
        }
    }

    fn register(&mut self, extension: &str, n: u8) {
        let Place { contact, address } = place(extension, n);
        let event = SignalEvent::Registered {
            device: device(extension, n),
            contact,
            address,
        };
        assert_eq!(self.signal(event), []);
    }

    fn handle(&mut self, input: Input) -> Vec<Output> {
        let now = Now {
            since_start: self.now,
            wall: Timestamp::UNIX_EPOCH,
        };
        let mut out = Vec::new();
        self.exchange.handle(now, input, &mut out);
        out
    }

    fn signal(&mut self, event: SignalEvent) -> Vec<Output> {
        self.handle(Input::Signal(event))
    }

    fn sound(&mut self, event: SoundEvent) -> Vec<Output> {
        self.handle(Input::Sound(event))
    }

    /// 101 dials.
    fn call(&mut self, number: &str) -> Vec<Output> {
        self.call_from(A, Caller::Device(device("101", 1)), number)
    }

    fn call_from(&mut self, leg: LegId, from: Caller, number: &str) -> Vec<Output> {
        self.signal(SignalEvent::Called {
            leg,
            from,
            address: place("101", 1).address,
            dialled: Dialled::parse(number).unwrap(),
            sdp: Some(sdp("offer of the caller")),
        })
    }

    fn is_empty(&self) -> bool {
        let Exchange {
            calls,
            legs,
            timers,
            ..
        } = &self.exchange;
        calls.is_empty() && legs.is_empty() && timers.is_empty()
    }
}

fn open(leg: LegId, address: IpAddr) -> Output {
    Output::Sound(SoundOrder::Open {
        leg,
        kind: SoundKind::Desk {
            signed_in_from: address,
        },
        wait: false,
    })
}

fn end(leg: LegId, why: Cause) -> Output {
    Output::Signal(SignalOrder::End { leg, why })
}

fn close(leg: LegId) -> Output {
    Output::Sound(SoundOrder::Close { leg })
}

/// What is not for the journal.
fn orders(out: Vec<Output>) -> Vec<Output> {
    let is_order = |output: &Output| !matches!(output, Output::Journal(..));
    out.into_iter().filter(is_order).collect()
}

/// The sequence of a call as the plan of the engine has it.
#[test]
fn one_call() {
    let mut bench = Bench::new();

    let out = orders(bench.call("102"));
    let expected = [
        open(A, place("101", 1).address),
        Output::Sound(SoundOrder::TakeOffer {
            leg: A,
            id: T0,
            sdp: sdp("offer of the caller"),
        }),
        open(B, place("102", 1).address),
        Output::Sound(SoundOrder::MakeOffer {
            leg: B,
            id: U0,
            like: Some(A),
        }),
    ];
    assert_eq!(out, expected);

    let out = bench.sound(SoundEvent::Ours {
        leg: B,
        id: U0,
        sdp: sdp("our offer"),
    });
    let [
        Output::Signal(SignalOrder::Call {
            leg: B,
            to,
            shown,
            call: Some(_),
            sdp: offer,
        }),
    ] = &out[..]
    else {
        panic!("{out:?}");
    };
    assert_eq!(*to, Destination::Contact(place("102", 1).contact));
    let caller = Shown {
        number: Some("101".into()),
        name: Some("Phone 101".into()),
    };
    assert_eq!(*shown, caller);
    assert_eq!(*offer, sdp("our offer"));

    let rings = SignalEvent::Rings {
        leg: B,
        early: None,
    };
    let progress = Output::Signal(SignalOrder::Progress {
        leg: A,
        early: None,
    });
    assert_eq!(bench.signal(rings), [progress]);

    let out = bench.signal(SignalEvent::Answered {
        leg: B,
        sdp: Some(sdp("their answer")),
    });
    let expected = [
        Output::Sound(SoundOrder::TakeAnswer {
            leg: B,
            id: U0,
            sdp: sdp("their answer"),
        }),
        Output::Sound(SoundOrder::MakeAnswer {
            leg: A,
            id: T0,
            like: Some(B),
        }),
    ];
    assert_eq!(out, expected);

    let out = bench.sound(SoundEvent::Ours {
        leg: A,
        id: T0,
        sdp: sdp("our answer"),
    });
    let expected = [
        Output::Signal(SignalOrder::Answer {
            leg: A,
            sdp: sdp("our answer"),
        }),
        Output::Sound(SoundOrder::Join { a: A, b: B }),
    ];
    assert_eq!(out, expected);
    assert_eq!(bench.signal(SignalEvent::Confirmed { leg: A }), []);

    let gone = SignalEvent::Gone {
        leg: A,
        why: Gone::HungUp,
    };
    let out = orders(bench.signal(gone));
    assert_eq!(out, [close(A), end(B, Cause::HungUp), close(B)]);
    assert!(bench.is_empty());
}
