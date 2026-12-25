//! What the journal says about the lines.

use link::Way;

use super::{
    calls_out::open_site,
    emergency::{HELP, urgent},
    lines::main_number,
    outside::{anna, site_to},
    *,
};

const ONE: TrunkId = TrunkId(1);
const TWO: TrunkId = TrunkId(2);
const MOBILE: &str = "+61491570156";
const OURS: &str = "+61733334444";

/// Without its name, which is random.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Began {
    record: RecordId,
    trunk: TrunkId,
    way: Way,
    outside: Option<&'static str>,
    ours: String,
    extension: Option<ExtensionId>,
    emergency: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Ended {
    answered: Option<Timestamp>,
    seconds: u32,
    heard: bool,
    why: Cause,
    code: Option<u16>,
    unlisted: Option<IpAddr>,
}

/// Nobody has answered there.
fn in_vain(why: Cause, code: Option<u16>) -> Ended {
    Ended {
        answered: None,
        seconds: 0,
        heard: false,
        why,
        code,
        unlisted: None,
    }
}

impl Bench {
    /// Each use of a line that has begun, in their order, and how it has ended.
    fn all_uses(&self) -> Vec<(Began, Option<Ended>)> {
        let mut all: Vec<(UseId, Began, Option<Ended>)> = Vec::new();
        for entry in &self.uses {
            match entry.clone() {
                Entry::LineBegan {
                    id,
                    record,
                    trunk,
                    way,
                    outside,
                    ours,
                    extension,
                    emergency,
                } => {
                    assert!(all.iter().all(|(known, ..)| *known != id));
                    let known = [MOBILE, "000"].into_iter();
                    let mut known =
                        known.filter(|it| outside.as_ref().is_some_and(|is| is.as_str() == *it));
                    let began = Began {
                        record,
                        trunk,
                        way,
                        outside: known.next(),
                        ours: ours.as_str().into(),
                        extension,
                        emergency,
                    };
                    all.push((id, began, None));
                }
                Entry::LineEnded {
                    id,
                    extension,
                    answered,
                    seconds,
                    heard,
                    why,
                    code,
                    unlisted,
                } => {
                    let mut uses = all.iter_mut();
                    let (_, began, ended) = uses.find(|(known, ..)| *known == id).unwrap();
                    assert_eq!(began.extension, extension);
                    let end = Ended {
                        answered,
                        seconds,
                        heard,
                        why,
                        code,
                        unlisted,
                    };
                    assert_eq!(ended.replace(end), None);
                }
                _ => panic!("{entry:?}"),
            }
        }
        let all = all.into_iter();
        all.map(|(_, began, ended)| (began, ended)).collect()
    }
}

fn goes_out(trunk: TrunkId) -> Began {
    Began {
        record: record_of(A),
        trunk,
        way: Way::Out,
        outside: Some(MOBILE),
        ours: main_number(trunk.0).as_str().into(),
        extension: Some(id_of("101")),
        emergency: false,
    }
}

#[test]
fn a_call_that_goes_out_uses_one_line_after_the_other() {
    let mut bench = Bench::for_calls_out(open_site(3));
    bench.call(MOBILE);
    assert_eq!(bench.all_uses(), [(goes_out(ONE), None)]);
    bench.is_sent(A);
    bench.refuses_with(503, Refusal::Full);
    let first = (goes_out(ONE), Some(in_vain(Cause::NoTrunk, Some(503))));
    assert_eq!(bench.all_uses(), [first.clone(), (goes_out(TWO), None)]);
    // The end of one comes before the beginning of the next.
    assert!(matches!(bench.uses[1], Entry::LineEnded { .. }));

    // Nothing comes from this one.
    bench.is_sent(A);
    bench.wait(4);
    let second = (goes_out(TWO), Some(in_vain(Cause::NoTrunk, None)));
    bench.is_sent(A);
    bench.signal(rings(D));
    bench.wait(7);
    bench.answer(D);
    bench.ours(A, T0);
    bench.sound(SoundEvent::FirstSound { leg: D });
    bench.wait(100);
    bench.gone(D, Gone::HungUp);
    let third = Ended {
        answered: Some(Timestamp::UNIX_EPOCH),
        seconds: 100,
        heard: true,
        ..in_vain(Cause::HungUp, None)
    };
    let third = (goes_out(TrunkId(3)), Some(third));
    assert_eq!(bench.all_uses(), [first, second, third]);
    assert!(bench.is_empty());
}

/// It costs nothing, so these are nobody's minutes. We have answered it once the caller hears so.
#[test]
fn a_call_that_comes_in() {
    for (number, answers) in [(Some(MOBILE), true), (None, true), (None, false)] {
        let mut bench = Bench::outside(site_to(anna()));
        bench.comes_in(A, ONE, number);
        let began = Began {
            record: record_of(A),
            trunk: ONE,
            way: Way::In,
            outside: number,
            ours: OURS.into(),
            extension: None,
            emergency: false,
        };
        assert_eq!(bench.all_uses(), [(began.clone(), None)]);
        bench.ours(B, U0);
        bench.wait(5);
        let mut ended = in_vain(Cause::HungUp, None);
        if answers {
            bench.answer(B);
            bench.ours(A, T0);
            bench.signal(SignalEvent::Confirmed { leg: A });
            bench.wait(60);
            ended.answered = Some(Timestamp::UNIX_EPOCH);
            ended.seconds = 60;
        }
        // The one of the phone says nothing about the line.
        bench.sound(SoundEvent::FirstSound { leg: B });
        bench.gone(A, Gone::HungUp);
        assert_eq!(bench.all_uses(), [(began, Some(ended))], "{number:?}");
        assert!(bench.is_empty());
    }
    // One that gets no place uses none.
    let mut bench = Bench::outside(site_to(anna()));
    bench.comes_in(A, TWO, None);
    assert_eq!(bench.all_uses(), []);
}

#[test]
fn a_call_for_help() {
    let mut bench = Bench::for_calls_out(open_site(1));
    bench.call_from(HELP, Caller::Device(device("101", 1)), "000");
    let line = bench.line_of(HELP);
    bench.ours(line, U0);
    let address = IpAddr::from([198, 51, 100, 7]);
    bench.takes(line);
    let leg = line;
    bench.sound(SoundEvent::Unlisted { leg, address });
    bench.wait(30);
    bench.gone(HELP, Gone::HungUp);
    let began = Began {
        record: record_of(HELP),
        trunk: ONE,
        way: Way::Out,
        outside: Some("000"),
        ours: main_number(1).as_str().into(),
        extension: None,
        emergency: true,
    };
    let [(it, Some(ended))] = &bench.all_uses()[..] else {
        panic!("{:?}", bench.uses);
    };
    assert_eq!(*it, began);
    assert!(ended.answered.is_some());
    assert_eq!((ended.seconds, ended.why), (30, Cause::HungUp));
    assert_eq!(ended.unlisted, Some(address));

    // Whoever makes room for it has used the line until then.
    let mut site = open_site(1);
    site.trunks[0].calls = 1;
    let mut bench = Bench::for_calls_out(site);
    bench.call(MOBILE);
    bench.is_sent(A);
    bench.call_from(urgent(2), Caller::Device(device("102", 1)), "000");
    let all = bench.all_uses();
    assert_eq!(all.len(), 2);
    let made_room = (goes_out(ONE), Some(in_vain(Cause::MadeRoom, None)));
    assert!(all.contains(&made_room), "{all:?}");
}

/// An ordinary call ends if the line wants its sound where nobody may send any.
#[test]
fn an_address_that_is_not_in_the_list_is_written_down() {
    let mut bench = Bench::for_calls_out(open_site(1));
    bench.call(MOBILE);
    bench.is_sent(A);
    bench.answer(B);
    let address = IpAddr::from([198, 51, 100, 7]);
    bench.sound(SoundEvent::Unusable {
        leg: B,
        id: U0,
        why: Unusable::Unlisted(address),
    });
    let ended = Ended {
        answered: Some(Timestamp::UNIX_EPOCH),
        unlisted: Some(address),
        ..in_vain(Cause::NoCodec, None)
    };
    assert_eq!(bench.all_uses(), [(goes_out(ONE), Some(ended))]);
}

/// However it ends, and also if something breaks, each use has an end.
#[test]
fn no_use_goes_on_after_its_call() {
    for fuse in 0.. {
        let mut bench = Bench::for_calls_out(open_site(2));
        bench.call(MOBILE);
        bench.is_sent(A);
        bench.exchange.fuse = Some(fuse);
        bench.refuses_with(503, Refusal::Full);
        let is_left = bench.exchange.fuse.take().is_some();
        if !is_left {
            let broken = in_vain(Cause::Broken, Some(503));
            assert_eq!(bench.all_uses(), [(goes_out(ONE), Some(broken))], "{fuse}");
            assert!(bench.is_empty(), "{fuse}");
            continue;
        }
        bench.handle(Input::Stop);
        let stopped = in_vain(Cause::HungUp, None);
        assert_eq!(bench.all_uses()[1], (goes_out(TWO), Some(stopped)));
        assert!(bench.is_empty());
        break;
    }
}
