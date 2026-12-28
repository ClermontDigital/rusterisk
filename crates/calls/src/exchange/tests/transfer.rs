//! Somebody gives a call to somebody else.

use link::Budget;
use types::Clip;

use super::{
    calls_out::open_site,
    emergency::urgent,
    passed_on::{change, person, site_for},
    *,
};

/// The second call of whoever transfers.
const SECOND: LegId = theirs(2);
const RINGS: u64 = limits::COMES_BACK_RINGS.as_secs();
const LONGEST: u64 = limits::LONGEST_CALL.as_secs();
const U1: OfferId = OfferId { by: Side::Us, n: 1 };
const MOBILE: &str = "0491570156";

/// 105 has one phone, as 101 and 102 do.
fn office() -> Site {
    let mut site = site();
    site.extensions.push(extension("105", 1));
    site
}

fn play(leg: LegId, clip: Clip) -> Output {
    let clips = vec![clip];
    let repeat = true;
    Output::Sound(SoundOrder::Play { leg, clips, repeat })
}

fn makes_offer(leg: LegId, id: OfferId, like: LegId) -> Output {
    let like = Some(like);
    Output::Sound(SoundOrder::MakeOffer { leg, id, like })
}

fn takes_answer(leg: LegId) -> Output {
    let (id, sdp) = (U0, sdp("their answer"));
    Output::Sound(SoundOrder::TakeAnswer { leg, id, sdp })
}

fn join(a: LegId, b: LegId) -> Output {
    Output::Sound(SoundOrder::Join { a, b })
}

fn result(leg: LegId, result: Result<(), Cause>) -> Output {
    Output::Signal(SignalOrder::TransferResult { leg, result })
}

fn is_out(leg: LegId) -> [Output; 2] {
    [end(leg, Cause::HungUp), close(leg)]
}

fn is_joined(gone: LegId, stays: LegId) -> Output {
    let (record, into) = (record_of(gone), record_of(stays));
    Output::Journal(Store::Calls, Entry::Joined { record, into })
}

fn list<const N: usize>(parts: [&[Output]; N]) -> Vec<Output> {
    parts.concat()
}

impl Bench {
    fn at_office(site: Site) -> Self {
        let mut bench = Self::new();
        assert_eq!(bench.handle(Input::Site(Arc::new(site))), []);
        if extension_in(&bench, "105") {
            bench.register("105", 1);
        }
        bench
    }

    /// Whoever has this phone calls that number with this leg, and somebody answers there.
    fn talks(&mut self, leg: LegId, from: &str, number: &str) -> LegId {
        let called = self.rings_at(leg, from, number);
        self.answer(called);
        assert_eq!(self.ours(leg, T0).len(), 2);
        assert_eq!(self.signal(SignalEvent::Confirmed { leg }), []);
        called
    }

    /// The same, but nobody has answered yet.
    fn rings_at(&mut self, leg: LegId, from: &str, number: &str) -> LegId {
        self.call_from(leg, Caller::Device(device(from, 1)), number);
        let called = self.newest();
        assert_eq!(self.ours(called, U0).len(), 1);
        self.signal(rings(called));
        called
    }

    /// The last leg that the exchange has made.
    fn newest(&self) -> LegId {
        let legs = self.exchange.legs.keys().copied();
        let ours = legs.filter(|leg| leg.maker == Maker::Exchange);
        ours.max_by_key(|leg| leg.n).unwrap()
    }

    fn transfers(&mut self, leg: LegId, to: &str, joining: Option<LegId>) -> Vec<Output> {
        let to = Dialled::parse(to).unwrap();
        self.signal(SignalEvent::Transfer { leg, to, joining })
    }

    /// Without what the journal hears.
    fn gives(&mut self, leg: LegId, to: &str) -> Vec<Output> {
        let out = self.transfers(leg, to, None);
        assert!(out.contains(&result(leg, Ok(()))), "{out:?}");
        orders(out)
    }

    #[track_caller]
    fn refuses_transfer(&mut self, leg: LegId, to: &str, joining: Option<LegId>, why: Cause) {
        let before: Vec<_> = self.exchange.legs.keys().copied().collect();
        let out = self.transfers(leg, to, joining);
        assert_eq!(out, [result(leg, Err(why))], "{to}");
        assert!(self.exchange.legs.keys().eq(&before));
    }

    /// The phone that rings for whoever waits is called, and rings.
    fn rings_for(&mut self, waits: LegId) -> (LegId, Shown) {
        let new = self.newest();
        let out = self.ours(new, U0);
        let [Output::Signal(SignalOrder::Call { record, shown, .. })] = &out[..] else {
            panic!("{out:?}");
        };
        assert_eq!(
            self.exchange.legs[&new].call,
            self.exchange.legs[&waits].call
        );
        assert_eq!(*record, self.record_at(waits));
        let shown = shown.clone();
        assert_eq!(self.signal(rings(new)), [play(waits, Clip::Ringing)]);
        (new, shown)
    }

    /// Somebody answers, and nobody needs to be told anything.
    fn takes_it(&mut self, waits: LegId, takes: LegId) {
        self.answer(takes);
        let id = OfferId { by: Side::Us, n: 1 };
        let out = self.no_news(takes, id);
        assert_eq!(out[0], join(waits, takes));
        let [_, Output::Sound(SoundOrder::MakeOffer { leg, id, .. })] = &out[..] else {
            panic!("{out:?}");
        };
        assert_eq!(*leg, waits);
        assert_eq!(self.no_news(waits, *id), []);
        assert!(self.is_connected(waits, takes));
    }

    /// The same for somebody outside. Of a line, sound says so in any case.
    fn line_takes_it(&mut self, waits: LegId, line: LegId) {
        assert_eq!(self.answer(line), [takes_answer(line)]);
        let out = self.sound(SoundEvent::Agreed { leg: line, id: U0 });
        let expected = [
            join(waits, line),
            makes_offer(waits, bench_round(waits), line),
            makes_offer(line, bench_round(line), waits),
        ];
        assert_eq!(out, expected);
        self.need_no_offer([waits, line]);
        assert!(self.is_connected(waits, line));
    }

    /// Both can go on as they do, so sound makes none.
    fn need_no_offer(&mut self, legs: [LegId; 2]) {
        for leg in legs {
            assert_eq!(self.no_news(leg, bench_round(leg)), [], "{leg:?}");
        }
    }

    fn record_at(&self, leg: LegId) -> RecordId {
        self.exchange.calls[&self.exchange.legs[&leg].call]
            .record
            .id
    }

    fn is_connected(&self, one: LegId, other: LegId) -> bool {
        let call = &self.exchange.calls[&self.exchange.legs[&one].call];
        let legs: Vec<_> = call.parties().map(|party| party.leg.id).collect();
        call.is_joined() && (legs == [one, other] || legs == [other, one])
    }
}

fn extension_in(bench: &Bench, number: &str) -> bool {
    let mut extensions = bench.exchange.site.extensions.iter();
    extensions.any(|it| it.number.as_str() == number)
}

/// Whoever is given away waits with music, hears that it rings, and talks to the next one. It does
/// not matter who has called whom.
#[test]
fn a_colleague_gives_a_call_to_another_one() {
    for (gives, waits, by, who) in [(B, A, "102", "101"), (A, B, "101", "102")] {
        let mut bench = Bench::at_office(office());
        bench.talks(A, "101", "102");
        let out = bench.transfers(gives, "105", None);
        let id = id_of("105");
        let ring = Entry::Rings {
            record: record_of(A),
            extensions: vec![id],
        };
        let expected = list([
            &[result(gives, Ok(()))],
            &is_out(gives),
            &[
                play(waits, Clip::Hold),
                Output::Journal(Store::Calls, ring),
                open(C, place("105", 1).address),
                makes_offer(C, U0, waits),
            ],
        ]);
        assert_eq!(out, expected);

        // It shows who waits, and not who has given them away.
        let (new, shown) = bench.rings_for(waits);
        assert_eq!((new, shown.number.as_deref()), (C, Some(who)));
        assert_eq!(shown.name, Some(format!("Phone {who}").into()));

        // They are connected as soon as sound says that it can use the answer.
        let out = bench.answer(C);
        assert_eq!(out, [takes_answer(C), makes_offer(C, U1, waits)]);
        let out = bench.no_news(C, U1);
        assert_eq!(out[0], join(waits, C));
        let [_, Output::Sound(SoundOrder::MakeOffer { leg, id, like })] = &out[..] else {
            panic!("{out:?}");
        };
        assert_eq!((*leg, *like), (waits, Some(C)));
        assert_eq!(bench.no_news(waits, *id), []);
        assert_eq!(bench.answered[&record_of(A)], party("105", 1));
        assert_eq!(bench.transferred, [(record_of(A), party(by, 1))]);

        bench.now += Duration::from_secs(20);
        let out = bench.gone(C, Gone::HungUp);
        assert_eq!(orders(out.clone())[..2], is_out(waits));
        let by = Some(party("105", 1));
        assert_eq!(bench.record(&out), (by, 0, 20, Cause::HungUp));
        assert!(bench.is_empty());
    }
}

/// The new one can use other codecs, and then both phones hear of it as in any other call.
#[test]
fn both_get_an_offer_if_they_need_one() {
    let mut bench = Bench::at_office(office());
    bench.talks(A, "101", "102");
    bench.gives(B, "105");
    bench.rings_for(A);
    bench.answer(C);
    let offer = |leg| {
        Output::Signal(SignalOrder::Offer {
            leg,
            id: bench_round(leg),
            sdp: sdp("ours"),
        })
    };
    let out = bench.ours(C, U1);
    assert_eq!(out, [offer(C), join(A, C), makes_offer(A, U0, C)]);
    assert_eq!(bench.ours(A, U0), [offer(A)]);
    for leg in [A, C] {
        let (id, sdp) = (bench_round(leg), sdp("something else"));
        let out = bench.signal(SignalEvent::Accepted {
            leg,
            id,
            sdp: sdp.clone(),
        });
        let mut expected = vec![Output::Sound(SoundOrder::TakeAnswer { leg, id, sdp })];
        if leg == C {
            // What it has said last can be news for the other one.
            expected.push(makes_offer(A, U1, C));
        }
        assert_eq!(out, expected);
    }
    assert_eq!(bench.no_news(A, U1), []);
    assert!(bench.is_connected(A, C));
}

/// Sound can do nothing with what the new phone has said. Whoever waits does not notice, and the
/// phone rings that has given them away.
#[test]
fn a_phone_that_nobody_can_hear_is_not_connected() {
    let mut bench = Bench::at_office(office());
    bench.talks(A, "101", "102");
    bench.gives(B, "105");
    bench.rings_for(A);
    bench.answer(C);
    let why = Unusable::NoCommonCodec;
    let out = bench.sound(SoundEvent::Unusable {
        leg: C,
        id: U0,
        why,
    });
    let expected = list([
        &[end(C, Cause::NoCodec), close(C)],
        &[open(D, place("102", 1).address), makes_offer(D, U0, A)],
    ]);
    assert_eq!(orders(out), expected);
    // What was made for the first one is for nobody.
    assert_eq!(bench.ours(C, U1), []);
    assert_eq!(bench.no_news(C, U1), []);
}

/// The same with a line. Its answer has to be looked at before anything else is asked about it.
#[test]
fn a_line_that_nobody_can_hear_is_not_connected() {
    let mut bench = Bench::for_calls_out(open_site(1));
    bench.talks(A, "102", "101");
    bench.gives(B, MOBILE);
    bench.is_sent(A);
    let line = bench.line_for(A).unwrap();
    bench.signal(rings(line));
    assert_eq!(bench.answer(line), [takes_answer(line)]);
    let why = Unusable::NoCommonCodec;
    let (leg, id) = (line, U0);
    let out = orders(bench.sound(SoundEvent::Unusable { leg, id, why }));
    assert_eq!(out[..2], [end(line, Cause::NoCodec), close(line)]);
    let back = open(bench.newest(), place("101", 1).address);
    assert_eq!(out[2], back);
}

#[test]
fn a_call_that_nobody_takes_comes_back() {
    let mut site = office();
    // Nobody else rings after them, and they are away for all others.
    change(&mut site, "102").then = Some(person("103"));
    change(&mut site, "102").away = true;
    let mut bench = Bench::at_office(office());
    bench.talks(A, "101", "102");
    assert_eq!(bench.handle(Input::Site(Arc::new(site))), []);
    bench.gives(B, "105");
    bench.rings_for(A);
    assert_eq!(bench.wait(29), []);
    let out = bench.wait(1);
    let ring = Entry::Rings {
        record: record_of(A),
        extensions: vec![id_of("102")],
    };
    let expected = [
        end(C, Cause::NoAnswer),
        close(C),
        Output::Journal(Store::Calls, ring),
        open(D, place("102", 1).address),
        makes_offer(D, U0, A),
    ];
    assert_eq!(out, expected);
    let back = bench.ours(D, U0);
    let [Output::Signal(SignalOrder::Call { shown, .. })] = &back[..] else {
        panic!("{back:?}");
    };
    assert_eq!(shown.number.as_deref(), Some("101"));
    assert_eq!(shown.name.as_deref(), Some("Back: Phone 101"));
    // They hear the tone already.
    assert_eq!(bench.signal(rings(D)), []);
    assert_eq!(bench.wait(RINGS - 1), []);

    // They take it, and give it to somebody else.
    bench.takes_it(A, D);
    assert_eq!(bench.answered[&record_of(A)], party("102", 1));
    let out = bench.gives(D, "103");
    assert_eq!(out[3], play(A, Clip::Hold));
    assert_eq!(bench.exchange.legs.len(), 4);
}

/// Whoever has transferred a call in an app has often put the phone away by the time that nobody
/// has taken it. The app is woken as for any other call, and rings once it has signed in. To wait
/// for it takes no leg.
#[test]
fn a_call_that_comes_back_wakes_the_app_that_has_transferred_it() {
    let mut site = office();
    let app = &mut change(&mut site, "102").devices[0];
    (app.kind, app.can_wake) = (DeviceKind::App, true);
    let mut bench = Bench::at_office(site);
    // No push can go out yet, so the app rings where it has signed in, like any phone.
    bench.talks(A, "101", "102");
    bench.gives(B, "105");
    bench.rings_for(A);
    bench.handle(Input::ServerHere(true));
    assert_eq!(bench.wait(29), []);
    let out = bench.wait(1);
    let woken = out.iter().filter_map(|output| match output {
        Output::Tell(Event::Ring { call, extension }) => Some((*call, *extension)),
        _ => None,
    });
    let woken: Vec<_> = woken.collect();
    let [(call, whose)] = woken[..] else {
        panic!("{out:?}");
    };
    assert_eq!(whose, id_of("102"));
    let ring = Entry::Rings {
        record: record_of(A),
        extensions: vec![id_of("102")],
    };
    assert!(
        out.contains(&Output::Journal(Store::Calls, ring)),
        "{out:?}"
    );
    let is_opened = |output: &Output| matches!(output, Output::Sound(SoundOrder::Open { .. }));
    assert!(!out.iter().any(is_opened), "{out:?}");
    assert_eq!(bench.exchange.legs.len(), 1);

    // It signs in, and rings under the name that the push has told it.
    let place = place("102", 1);
    let out = bench.signal(SignalEvent::Registered {
        device: device("102", 1),
        contact: place.contact,
        address: place.address,
    });
    let back = bench.newest();
    assert!(out.contains(&makes_offer(back, U0, A)), "{out:?}");
    let out = bench.ours(back, U0);
    let [
        Output::Signal(SignalOrder::Call {
            shown, call: name, ..
        }),
    ] = &out[..]
    else {
        panic!("{out:?}");
    };
    assert_eq!(shown.name.as_deref(), Some("Back: Phone 101"));
    assert_eq!(*name, Some(call));
    bench.signal(rings(back));
    assert_eq!(bench.wait(RINGS - 1), []);

    // It comes back once. If nobody takes it there, the server hears that as well.
    let out = bench.wait(1);
    let over = Output::Tell(Event::RingOver {
        call,
        answered: false,
    });
    assert!(out.contains(&over), "{out:?}");
    assert!(out.contains(&end(A, Cause::NoAnswer)), "{out:?}");
    assert!(bench.is_empty() && bench.exchange.waking.is_empty());
}

/// Second by second, so that nothing that is due in between is passed over.
fn waits(bench: &mut Bench, seconds: u64) -> Vec<Output> {
    (0..seconds).flat_map(|_| bench.wait(1)).collect()
}

/// The push goes to every app of that person, so whichever of them wakes can take the call. The
/// one that has transferred it need not be there any more.
#[test]
fn a_call_that_comes_back_rings_whichever_app_wakes() {
    let mut site = office();
    let devices = &mut change(&mut site, "102").devices;
    (devices[0].kind, devices[0].can_wake) = (DeviceKind::App, true);
    let mut tablet = devices[0].clone();
    tablet.id = device("102", 2);
    devices.push(tablet);
    let mut bench = Bench::at_office(site);
    bench.talks(A, "101", "102");
    bench.gives(B, "105");
    bench.rings_for(A);
    bench.handle(Input::ServerHere(true));
    let phone = device("102", 1);
    bench.signal(SignalEvent::Unregistered { device: phone });
    let out = waits(&mut bench, 30);
    let woken = out.iter().find_map(|output| match output {
        Output::Tell(Event::Ring { call, .. }) => Some(*call),
        _ => None,
    });
    let call = woken.unwrap_or_else(|| panic!("{out:?}"));
    assert_eq!(bench.exchange.legs.len(), 1);

    let place = place("102", 2);
    let out = bench.signal(SignalEvent::Registered {
        device: device("102", 2),
        contact: place.contact,
        address: place.address,
    });
    let back = bench.newest();
    assert!(out.contains(&makes_offer(back, U0, A)), "{out:?}");
    let out = bench.ours(back, U0);
    let [Output::Signal(SignalOrder::Call { shown, .. })] = &out[..] else {
        panic!("{out:?}");
    };
    assert_eq!(shown.name.as_deref(), Some("Back: Phone 101"));
    bench.signal(rings(back));
    let out = waits(&mut bench, RINGS);
    let over = Output::Tell(Event::RingOver {
        call,
        answered: false,
    });
    assert!(out.contains(&over), "{out:?}");
    assert!(out.contains(&end(A, Cause::NoAnswer)), "{out:?}");
    assert!(bench.is_empty() && bench.exchange.waking.is_empty());
}

/// To wait for an app takes no leg, but it has an end.
#[test]
fn a_call_that_comes_back_ends_if_no_app_wakes() {
    let mut site = office();
    let app = &mut change(&mut site, "102").devices[0];
    (app.kind, app.can_wake) = (DeviceKind::App, true);
    let mut bench = Bench::at_office(site);
    bench.talks(A, "101", "102");
    bench.gives(B, "105");
    bench.rings_for(A);
    bench.handle(Input::ServerHere(true));
    let phone = device("102", 1);
    bench.signal(SignalEvent::Unregistered { device: phone });
    let out = waits(&mut bench, 30);
    let woken = out.iter().find_map(|output| match output {
        Output::Tell(Event::Ring { call, .. }) => Some(*call),
        _ => None,
    });
    let call = woken.unwrap_or_else(|| panic!("{out:?}"));
    let is_over = |out: &[Output]| out.contains(&end(A, Cause::NoAnswer));
    let within = limits::RINGS_WITHIN.as_secs();
    assert!(!is_over(&waits(&mut bench, within - 1)));
    let out = bench.wait(1);
    let over = Output::Tell(Event::RingOver {
        call,
        answered: false,
    });
    assert!(out.contains(&over) && is_over(&out), "{out:?}");
    assert!(bench.is_empty() && bench.exchange.waking.is_empty());
}

/// It does not come back for the second time.
#[test]
fn a_call_that_nobody_wants_has_an_end() {
    let mut bench = Bench::at_office(office());
    bench.talks(A, "101", "102");
    bench.now += Duration::from_secs(60);
    bench.gives(B, "105");
    bench.rings_for(A);
    bench.wait(30);
    bench.ours(D, U0);
    bench.signal(rings(D));
    let out = bench.wait(RINGS);
    let ends = [end(D, Cause::NoAnswer), end(A, Cause::NoAnswer)];
    assert!(ends.iter().all(|end| out.contains(end)), "{out:?}");
    let talked = 60 + 30 + u32::try_from(RINGS).unwrap();
    let who = Some(party("102", 1));
    assert_eq!(bench.record(&out), (who, 0, talked, Cause::NoAnswer));
    assert!(bench.is_empty());

    // Their phone is busy, or nobody can reach it any more.
    for is_there in [true, false] {
        let mut bench = Bench::at_office(office());
        bench.talks(A, "101", "102");
        bench.gives(B, "105");
        if !is_there {
            let device = device("102", 1);
            assert_eq!(bench.signal(SignalEvent::Unregistered { device }), []);
        }
        let mut out = bench.refuse(C, Refusal::Declined);
        if is_there {
            bench.ours(D, U0);
            out = bench.refuse(D, Refusal::Busy);
        }
        assert!(out.contains(&end(A, Cause::Busy)), "{out:?}");
        assert!(bench.is_empty());
    }

    // Whoever keeps the messages does not reply, and by then the house is full. So no phone can
    // ring for it.
    let mut bench = with_messages();
    bench.talks(A, "101", "102");
    bench.gives(B, "105");
    let out = bench.refuse(C, Refusal::Busy);
    let begins = |it: &Output| matches!(it, Output::Message(MessageOrder::Begin { leg: A, .. }));
    assert!(out.iter().any(begins), "{out:?}");
    bench.exchange.most_legs = bench.exchange.legs.len();
    let out = bench.wait(60);
    assert!(out.contains(&end(A, Cause::Busy)), "{out:?}");
    assert!(bench.is_empty());
}

/// Whoever was dialled has somebody who takes their calls, and that counts here as well.
#[test]
fn it_goes_wherever_the_number_leads() {
    let mut site = office();
    change(&mut site, "105").then = Some(person("103"));
    site.groups = vec![group("600", &["102", "105"], None)];
    let mut bench = Bench::at_office(site.clone());
    bench.talks(A, "101", "102");
    bench.gives(B, "105");
    bench.rings_for(A);
    bench.wait(30);
    assert_eq!(bench.exchange.legs.len(), 4, "103 rings");

    // Whoever gives a call to a group does not want it back.
    let mut bench = Bench::at_office(site.clone());
    bench.talks(A, "101", "102");
    bench.gives(B, "600");
    assert_eq!(
        bench.exchange.legs.keys().copied().collect::<Vec<_>>(),
        [A, C]
    );
    let (new, _) = bench.rings_for(A);
    bench.takes_it(A, new);
    assert_eq!(bench.answered[&record_of(A)], party("105", 1));

    // A number of ours leads to a phone in the office, and does not go outside.
    let mut site = site_for(person("105"), 1);
    site.extensions.push(extension("105", 1));
    let mut bench = Bench::for_calls_out(site);
    bench.register("105", 1);
    bench.talks(A, "101", "102");
    bench.gives(B, lines::main_number(1).as_str());
    let (new, _) = bench.rings_for(A);
    assert!(bench.exchange.legs[&new].line.is_none());
}

/// They have no other phone, so it comes back at once.
#[test]
fn somebody_gives_a_call_to_nobody() {
    for number in ["104", "102"] {
        let mut bench = Bench::at_office(office());
        bench.talks(A, "101", "102");
        let out = bench.gives(B, number);
        assert_eq!(out[4], open(C, place("102", 1).address), "{number}");
        let out = bench.ours(C, U0);
        let [Output::Signal(SignalOrder::Call { shown, .. })] = &out[..] else {
            panic!("{out:?}");
        };
        assert_eq!(shown.name.as_deref(), Some("Back: Phone 101"));
    }
}

/// Nothing happens to a call that somebody wants to give to somebody whom they cannot have.
#[test]
fn what_is_refused_leaves_the_call_as_it_is() {
    let mut bench = Bench::at_office(office());
    bench.talks(A, "101", "102");
    for (number, why) in [
        ("555", Cause::NotFound),
        ("+102", Cause::NotFound),
        (MOBILE, Cause::NotFound),
        ("000", Cause::NotAllowed),
        ("112", Cause::NotAllowed),
        ("911", Cause::NotAllowed),
        // Whoever was given to the sound check would hear a tone and then nothing.
        (crate::plan::SOUND_CHECK, Cause::NotAllowed),
    ] {
        for leg in [A, B] {
            bench.refuses_transfer(leg, number, None, why);
        }
    }
    assert!(bench.is_connected(A, B));
    assert_eq!(bench.wait(60), []);
    // Nobody knows this one.
    assert_eq!(bench.transfers(theirs(7), "105", None), []);

    // Nobody has answered yet.
    let mut bench = Bench::at_office(office());
    bench.rings_at(A, "101", "102");
    bench.refuses_transfer(A, "105", None, Cause::NotAllowed);
    bench.refuses_transfer(B, "105", None, Cause::NotAllowed);
    bench.answer(B);
    bench.refuses_transfer(A, "105", None, Cause::NotAllowed);

    // Whoever waits has nobody whom they could give away.
    let mut bench = Bench::at_office(office());
    bench.talks(A, "101", "102");
    bench.gives(B, "105");
    bench.refuses_transfer(A, "103", None, Cause::NotAllowed);

    // Somebody outside cannot do that, and nobody can in a call for help.
    let mut bench = Bench::for_calls_out(open_site(1));
    bench.talks_outside(A, MOBILE);
    let line = bench.line_for(A).unwrap();
    bench.refuses_transfer(line, "102", None, Cause::NotAllowed);
    let mut bench = Bench::with_lines(1);
    bench.help_from(1, Caller::Device(device("101", 1)));
    bench.refuses_transfer(urgent(1), "102", None, Cause::NotAllowed);

    // Nothing in the lane for help is handed over, whatever was dialled there, and nothing is
    // joined with it.
    let mut bench = Bench::at_office(office());
    let called = bench.talks(urgent(1), "101", "102");
    for leg in [urgent(1), called] {
        bench.refuses_transfer(leg, "105", None, Cause::NotAllowed);
    }
    bench.talks(SECOND, "102", "105");
    bench.refuses_transfer(SECOND, "105", Some(called), Cause::NotAllowed);
    bench.refuses_transfer(called, "105", Some(SECOND), Cause::NotAllowed);
}

/// Everything is as before: they hang up, or are removed, and whoever waits is not lost.
#[test]
fn whoever_waits_can_give_up() {
    let mut bench = Bench::at_office(office());
    bench.talks(A, "101", "102");
    bench.gives(B, "105");
    bench.rings_for(A);
    let out = bench.gone(A, Gone::HungUp);
    assert_eq!(orders(out)[..], list([&[close(A)], &is_out(C)]));
    assert!(bench.is_empty());

    let mut bench = Bench::at_office(office());
    bench.talks(A, "101", "102");
    bench.gives(B, "105");
    let mut without = office();
    without.extensions.retain(|it| it.number.as_str() != "102");
    // The phone that it would come back to is gone.
    assert_eq!(bench.handle(Input::Site(Arc::new(without))), []);
    bench.rings_for(A);
    let out = bench.wait(30);
    assert!(out.contains(&end(A, Cause::NoAnswer)), "{out:?}");
    assert!(bench.is_empty());
}

/// Whoever waits can hold the call themselves, or want another codec.
#[test]
fn whoever_waits_can_agree_again() {
    let mut bench = Bench::at_office(office());
    bench.talks(A, "101", "102");
    bench.gives(B, "105");
    let (leg, id) = (
        A,
        OfferId {
            by: Side::Them,
            n: 1,
        },
    );
    let new = sdp("something new");
    let out = bench.signal(SignalEvent::Offered {
        leg,
        id,
        sdp: Some(new.clone()),
    });
    let like = None;
    let expected = [
        Output::Sound(SoundOrder::TakeOffer { leg, id, sdp: new }),
        Output::Sound(SoundOrder::MakeAnswer { leg, id, like }),
    ];
    assert_eq!(out, expected);
    let sdp = sdp("ours");
    let accepts = Output::Signal(SignalOrder::Accept { leg, id, sdp });
    assert_eq!(bench.ours(A, id), [accepts]);
    bench.rings_for(A);
    bench.takes_it(A, C);
}

/// It has asked the new one before it gives the call to them. Then the two that it talks to go on
/// in the call in which it has said so.
#[test]
fn two_calls_become_one() {
    for (asks, other, one, takes) in [
        (B, SECOND, (A, "101"), (C, "105")),
        (SECOND, B, (C, "105"), (A, "101")),
    ] {
        let mut bench = Bench::at_office(office());
        bench.talks(A, "101", "102");
        bench.talks(SECOND, "102", "105");
        let out = bench.transfers(asks, "105", Some(other));
        let (stays, gone) = match asks {
            B => (A, SECOND),
            _ => (SECOND, A),
        };
        let ((waits, _), (new, by)) = (one, takes);
        let expected = list([
            &[result(asks, Ok(()))],
            &is_out(asks),
            &is_out(other),
            &[is_joined(gone, stays), join(waits, new)],
            &[makes_offer(waits, bench_round(waits), new)],
            &[makes_offer(new, bench_round(new), waits)],
        ]);
        assert_eq!(out, expected);
        assert!(bench.is_connected(waits, new));
        let record = record_of(stays);
        assert_eq!(bench.answered[&record], party(by, 1));
        assert_eq!(bench.transferred, [(record, party("102", 1))]);
        assert_eq!(bench.exchange.calls.len(), 1);
        bench.need_no_offer([waits, new]);
        assert_eq!(bench.wait(LONGEST - 1), []);
        assert!(bench.wait(1).contains(&end(A, Cause::TooLong)));
        assert!(bench.is_empty());
    }
}

/// The number of our first round after the call has begun: a caller has had none of ours before.
fn bench_round(leg: LegId) -> OfferId {
    match leg.maker {
        Maker::Signalling => U0,
        Maker::Exchange => U1,
    }
}

/// They hang up while it rings at the new one, and whoever is given away takes their place.
#[test]
fn a_call_that_only_rings_goes_on_for_somebody_else() {
    for (asks, other) in [(B, SECOND), (SECOND, B)] {
        let mut bench = Bench::at_office(office());
        bench.talks(A, "101", "102");
        bench.rings_at(SECOND, "102", "105");
        let out = bench.transfers(asks, "105", Some(other));
        let first = match asks {
            B => list([
                &[result(B, Ok(()))],
                &is_out(B),
                &[is_joined(SECOND, A)],
                &is_out(SECOND),
            ]),
            _ => list([
                &is_out(B),
                &[result(SECOND, Ok(())), is_joined(SECOND, A)],
                &is_out(SECOND),
            ]),
        };
        assert_eq!(out, list([&first, &[play(A, Clip::Ringing)]]));
        assert_eq!(bench.exchange.calls.len(), 1);
        bench.takes_it(A, C);
        assert_eq!(bench.answered[&record_of(A)], party("105", 1));

        // It rings for as long as it would have.
        let mut bench = Bench::at_office(office());
        bench.talks(A, "101", "102");
        bench.rings_at(SECOND, "102", "105");
        bench.wait(20);
        bench.transfers(asks, "105", Some(other));
        assert_eq!(bench.wait(9), []);
        let out = bench.wait(1);
        assert_eq!(out[..2], [end(C, Cause::NoAnswer), close(C)]);
        assert!(out.contains(&open(D, place("102", 1).address)), "{out:?}");
    }
}

/// The same where the new one has an app that a push wakes. The server has heard of that ringing
/// already, so it hears of it once, and of its end.
#[test]
fn the_server_hears_once_of_a_ringing_that_goes_on_for_somebody_else() {
    let told_of = |out: &[Output]| {
        let rings = out.iter().filter_map(|output| match output {
            Output::Tell(Event::Ring { call, .. }) => Some(*call),
            _ => None,
        });
        rings.collect::<Vec<CallId>>()
    };
    let mut site = office();
    let app = &mut change(&mut site, "105").devices[0];
    (app.kind, app.can_wake) = (DeviceKind::App, true);
    let mut bench = Bench::at_office(site);
    bench.talks(A, "101", "102");
    bench.handle(Input::ServerHere(true));
    let out = bench.call_from(SECOND, Caller::Device(device("102", 1)), "105");
    let [call] = told_of(&out)[..] else {
        panic!("{out:?}");
    };

    let out = bench.transfers(B, "105", Some(SECOND));
    assert!(out.contains(&result(B, Ok(()))), "{out:?}");
    assert!(told_of(&out).is_empty(), "{out:?}");
    assert_eq!(bench.exchange.calls.len(), 1);
    assert_eq!(bench.exchange.waking.len(), 1);

    // Whoever waits gives up, and that is the end of it for the server as well.
    let out = bench.gone(A, Gone::HungUp);
    let over = Output::Tell(Event::RingOver {
        call,
        answered: false,
    });
    assert!(out.contains(&over), "{out:?}");
    assert!(bench.is_empty() && bench.exchange.waking.is_empty());
}

/// The other call has to be theirs, and somebody has to be there in one of them.
#[test]
fn which_two_calls_can_become_one() {
    let mut bench = Bench::at_office(office());
    bench.talks(A, "101", "102");
    let no = Cause::NotAllowed;
    // It is the same call, there is no such call, or it is that of somebody else.
    bench.refuses_transfer(B, "105", Some(B), no);
    bench.refuses_transfer(B, "105", Some(A), no);
    bench.refuses_transfer(B, "105", Some(theirs(7)), no);
    bench.talks(SECOND, "103", "105");
    bench.refuses_transfer(B, "105", Some(SECOND), no);
    bench.refuses_transfer(B, "105", Some(C), no);

    // Neither of the two has answered.
    let mut bench = Bench::at_office(office());
    bench.rings_at(A, "102", "101");
    bench.rings_at(SECOND, "102", "105");
    bench.refuses_transfer(A, "105", Some(SECOND), no);

    // They have just answered. In a moment, it is possible.
    let mut bench = Bench::at_office(office());
    bench.talks(A, "101", "102");
    bench.rings_at(SECOND, "102", "105");
    bench.answer(C);
    bench.refuses_transfer(B, "105", Some(SECOND), no);
    bench.ours(SECOND, T0);
    let out = bench.transfers(B, "105", Some(SECOND));
    assert_eq!(out[0], result(B, Ok(())));

    // Somebody outside has our answer and has not said so yet. Until then nobody knows that they
    // are where they say.
    let mut bench = Bench::for_calls_out(site_for(person("101"), 1));
    bench.talks(SECOND, "101", "102");
    bench.comes(A);
    let phone = bench.newest();
    bench.ours(phone, U0);
    bench.answer(phone);
    bench.ours(A, T0);
    assert!(bench.is_connected(A, phone));
    bench.refuses_transfer(phone, "102", Some(SECOND), no);
    bench.refuses_transfer(SECOND, "102", Some(phone), no);
    bench.signal(SignalEvent::Confirmed { leg: A });
    let out = bench.transfers(phone, "102", Some(SECOND));
    assert_eq!(out[0], result(phone, Ok(())));

    // One that was given away and comes back is no call that they have made.
    let mut bench = Bench::at_office(office());
    bench.talks(A, "101", "102");
    bench.rings_at(SECOND, "103", "102");
    let ringing = bench.newest();
    bench.refuses_transfer(B, "102", Some(ringing), no);
}

/// The time of all that somebody was given to counts together.
#[test]
fn a_call_has_an_end_however_often_it_is_given_to_others() {
    let mut bench = Bench::at_office(office());
    let mut has = bench.talks(A, "101", "102");
    let mut rest = LONGEST;
    for number in ["105", "102", "105"] {
        bench.wait(3600);
        rest -= 3600;
        bench.gives(has, number);
        (has, _) = bench.rings_for(A);
        bench.takes_it(A, has);
    }
    assert_eq!(bench.wait(rest - 1), []);
    let out = bench.wait(1);
    assert!(out.contains(&end(A, Cause::TooLong)), "{out:?}");
    assert!(bench.is_empty());

    // Of two calls, the end of the older one counts.
    let mut bench = Bench::at_office(office());
    bench.talks(A, "101", "102");
    bench.wait(600);
    bench.talks(SECOND, "102", "105");
    bench.transfers(SECOND, "101", Some(B));
    bench.need_no_offer([A, C]);
    assert_eq!(bench.wait(LONGEST - 601), []);
    assert!(bench.wait(1).contains(&end(A, Cause::TooLong)));
}

/// Whoever has given it away pays for the call to the outside, and the line shows their number.
#[test]
fn a_call_is_given_to_somebody_outside() {
    let mut bench = Bench::for_calls_out(open_site(1));
    bench.talks(A, "102", "101");
    bench.gives(B, MOBILE);
    let (trunk, shown) = bench.is_sent(A).unwrap();
    assert_eq!((trunk, shown.as_str()), (1, lines::main_number(1).as_str()));
    let line = bench.line_for(A).unwrap();
    // What the line plays is not heard. That would need a new agreement with whoever waits.
    let early = Some(sdp("music"));
    let out = bench.signal(SignalEvent::Rings { leg: line, early });
    assert_eq!(out, [play(A, Clip::Ringing)]);
    bench.line_takes_it(A, line);
    let uses = [&Budget::Site, &Budget::Extension(id_of("101"))];
    assert_eq!(uses.map(|budget| bench.used(budget)), [2, 2]);
    assert_eq!(bench.used(&Budget::Extension(id_of("102"))), 0);

    // It takes no line that they may not have.
    let mut site = open_site(1);
    change(&mut site, "101").minutes_a_day = Some(0);
    let mut bench = Bench::for_calls_out(site);
    bench.talks(A, "102", "101");
    bench.refuses_transfer(B, MOBILE, None, Cause::NotAllowed);
}

/// A phone in the wrong hands cannot open as many calls to the outside as it likes, by giving away
/// one after the other.
#[test]
fn a_phone_leaves_few_calls_that_somebody_pays_for() {
    let mut bench = Bench::for_calls_out(open_site(4));
    let most = u64::try_from(limits::OUTSIDE_TRANSFERS_PER_DEVICE).unwrap();
    for n in 1..=most {
        let leg = theirs(n);
        bench.talks_outside(leg, MOBILE);
        let line = bench.line_for(leg).unwrap();
        bench.gives(leg, "102");
        let (phone, shown) = bench.rings_for(line);
        assert_eq!((shown.number.as_deref(), shown.name), (Some(MOBILE), None));
        bench.takes_it(line, phone);
    }
    let next = theirs(most + 1);
    bench.talks_outside(next, MOBILE);
    bench.refuses_transfer(next, "102", None, Cause::DeviceFull);
    // Inside, that is no question.
    let inside = theirs(most + 2);
    bench.talks(inside, "101", "102");
    bench.refuses_transfer(inside, MOBILE, None, Cause::DeviceFull);
    bench.gives(inside, "103");
    // One of them ends, and there can be another one.
    let line = bench.exchange.legs.iter().find(|(_, it)| it.line.is_some());
    let line = *line.unwrap().0;
    bench.gone(line, Gone::HungUp);
    bench.gives(next, "102");
}

/// A call that has come back to them and that they have taken is theirs again, and none that they
/// have left.
#[test]
fn a_call_that_they_have_again_is_not_left() {
    let mut bench = Bench::for_calls_out(open_site(4));
    let most = u64::try_from(limits::OUTSIDE_TRANSFERS_PER_DEVICE).unwrap();
    // 104 has no phone, so it comes back at once.
    bench.talks_outside(A, MOBILE);
    let line = bench.line_for(A).unwrap();
    bench.gives(A, "104");
    let back = bench.newest();
    assert_eq!(bench.ours(back, U0).len(), 1);
    bench.signal(rings(back));
    bench.takes_it(line, back);
    for n in 2..=most + 1 {
        let leg = theirs(n);
        bench.talks_outside(leg, MOBILE);
        let line = bench.line_for(leg).unwrap();
        bench.gives(leg, "102");
        let (phone, _) = bench.rings_for(line);
        bench.takes_it(line, phone);
    }
    let next = theirs(most + 2);
    bench.talks_outside(next, MOBILE);
    bench.refuses_transfer(next, "102", None, Cause::DeviceFull);
}

/// Why nobody took it before somebody answered says nothing about where it goes now.
#[test]
fn what_was_before_the_answer_is_forgotten() {
    let mut site = office();
    change(&mut site, "102").then = Some(person("105"));
    let mut bench = Bench::at_office(site);
    let busy = bench.rings_at(A, "101", "102");
    bench.refuse(busy, Refusal::Busy);
    let phone = bench.newest();
    assert_ne!(phone, busy);
    assert_eq!(bench.ours(phone, U0).len(), 1);
    bench.signal(rings(phone));
    bench.answer(phone);
    assert_eq!(bench.ours(A, T0).len(), 2);
    assert_eq!(bench.answered[&record_of(A)], party("105", 1));

    // Nobody is there, it comes back, and their phone does not even say that it rings.
    bench.gives(phone, "104");
    let back = bench.newest();
    assert_eq!(bench.ours(back, U0).len(), 1);
    let out = bench.wait(limits::RINGS_WITHIN.as_secs());
    assert!(out.contains(&end(A, Cause::NoAnswer)), "{out:?}");
    assert!(bench.is_empty());
}

/// Emergency services may be calling back, and whoever takes that joins it with another call of
/// theirs. What is left is a call like any other, with an end that counts from then on: the end of
/// the other one says nothing about a call that had none.
#[test]
fn a_call_back_that_is_joined_has_an_end_of_its_own() {
    let mut bench = Bench::for_calls_out(site_for(person("101"), 1));
    let colleague = bench.talks(SECOND, "102", "101");
    bench.wait(600);
    bench.has_dialled(Caller::Device(device("102", 1)));
    bench.comes(A);
    assert_eq!(bench.goes_to(), ["102", "101"]);
    let legs = bench.exchange.legs.keys().copied();
    let new = legs.filter(|leg| leg.maker == Maker::Exchange && leg.n > colleague.n);
    let phone = new.min_by_key(|leg| leg.n).unwrap();
    bench.answer(phone);
    bench.ours(A, T0);
    bench.signal(SignalEvent::Confirmed { leg: A });
    assert!(bench.is_connected(A, phone));

    bench.expects_help = false;
    let out = bench.transfers(phone, "101", Some(SECOND));
    assert_eq!(out[0], result(phone, Ok(())));
    assert!(bench.is_connected(A, colleague));
    bench.need_no_offer([A, colleague]);
    let is_end = |output: &Output| matches!(output, Output::Signal(SignalOrder::End { .. }));
    let out = bench.wait(LONGEST - 1);
    assert!(!out.iter().any(is_end), "{out:?}");
    assert!(bench.wait(1).contains(&end(A, Cause::TooLong)));
}

/// Nobody in the office is in it any more. It goes on until the phone is removed that has left it.
#[test]
fn two_outside_talk_to_each_other() {
    let mut bench = Bench::for_calls_out(open_site(2));
    for leg in [A, SECOND] {
        bench.talks_outside(leg, MOBILE);
    }
    let [one, other] = [A, SECOND].map(|leg| bench.line_for(leg).unwrap());
    bench.transfers(A, MOBILE, Some(SECOND));
    assert!(bench.is_connected(one, other));
    bench.need_no_offer([one, other]);
    assert_eq!(bench.uses.len(), 2, "both lines go on");
    assert_eq!(bench.wait(120), []);
    let used = bench.used(&Budget::Extension(id_of("101")));
    assert_eq!(used, 6, "both still cost something");

    let mut site = open_site(2);
    site.extensions.retain(|it| it.number.as_str() != "101");
    let out = bench.handle(Input::Site(Arc::new(site)));
    for leg in [one, other] {
        assert!(out.contains(&end(leg, Cause::DeviceRemoved)), "{out:?}");
    }
    assert!(bench.is_empty());
}

/// 105 takes messages, and so does everybody who keeps them.
fn with_messages() -> Bench {
    let mut site = office();
    let extension = change(&mut site, "105");
    let messages = Target::Messages(extension.id);
    (extension.takes_messages, extension.then) = (true, Some(messages));
    let mut bench = Bench::at_office(site);
    bench.exchange.takes_messages = true;
    bench
}

fn begins(leg: LegId, number: &str) -> Output {
    Output::Message(MessageOrder::Begin {
        leg,
        record: record_of(leg),
        extension: id_of("105"),
        number: Some(number.into()),
        device: Some(device(number, 1)),
    })
}

fn records(leg: LegId) -> Output {
    Output::Sound(SoundOrder::TakeMessage { leg })
}

/// Whoever waits hears the greeting without a new answer, because they have one.
#[test]
fn whoever_is_given_away_leaves_a_message() {
    let mut bench = with_messages();
    bench.talks(A, "101", "102");
    bench.gives(B, "105");
    bench.rings_for(A);
    let out = bench.refuse(C, Refusal::Busy);
    assert_eq!(out, [close(C), begins(A, "101")]);
    assert_eq!(
        bench.handle(Input::Message(MessageEvent::Go { leg: A })),
        [records(A)]
    );
    assert_eq!(bench.sound(SoundEvent::Played { leg: A }), []);
    // They have no number to give it to.
    bench.refuses_transfer(A, "103", None, Cause::NotAllowed);
    let out = bench.sound(SoundEvent::Digit {
        leg: A,
        digit: b'#',
    });
    let over = Output::Message(MessageOrder::End { leg: A });
    assert_eq!(orders(out), [end(A, Cause::Busy), close(A), over]);
    assert!(bench.is_empty());

    // There is no room for a message.
    let mut bench = with_messages();
    bench.talks(A, "101", "102");
    bench.gives(B, "105");
    bench.refuse(C, Refusal::Busy);
    let out = bench.handle(Input::Message(MessageEvent::No { leg: A }));
    let comes_back = [open(D, place("102", 1).address), makes_offer(D, U0, A)];
    assert_eq!(orders(out), comes_back);
}

/// They have asked for somebody and hear the greeting. So they give the call to these messages.
#[test]
fn a_call_is_given_to_the_messages_of_somebody() {
    for (asks, other) in [(B, SECOND), (SECOND, B)] {
        let mut bench = with_messages();
        bench.talks(A, "101", "102");
        bench.greets_second();
        let out = orders(bench.transfers(asks, "105", Some(other)));
        let over = Output::Message(MessageOrder::End { leg: SECOND });
        let waits = [play(A, Clip::Hold), begins(A, "101")];
        let second = list([&is_out(SECOND), &[over]]);
        let expected = match asks {
            B => list([&[result(B, Ok(()))], &is_out(B), &waits, &second]),
            _ => list([&is_out(B), &waits, &[result(SECOND, Ok(()))], &second]),
        };
        assert_eq!(out, expected);
        assert_eq!(bench.exchange.calls.len(), 1);
        assert_eq!(
            bench.handle(Input::Message(MessageEvent::Go { leg: A })),
            [records(A)]
        );
    }
}

impl Bench {
    /// 102 has called 105, who has refused, and hears the greeting.
    fn greets_second(&mut self) {
        let phone = self.rings_at(SECOND, "102", "105");
        let out = self.refuse(phone, Refusal::Busy);
        assert!(out.contains(&begins(SECOND, "102")), "{out:?}");
        self.handle(Input::Message(MessageEvent::Go { leg: SECOND }));
        assert_eq!(self.ours(SECOND, T0).len(), 1);
        let confirmed = SignalEvent::Confirmed { leg: SECOND };
        assert_eq!(self.signal(confirmed), [records(SECOND)]);
    }
}

/// A phone has asked for our offer and does not answer it, and in the moment in which that is over,
/// whoever keeps the messages has not replied either.
#[test]
fn what_ends_in_the_same_moment_ends_in_one_step() {
    let mut bench = with_messages();
    bench.talks(A, "101", "102");
    let (leg, by, sdp) = (B, Side::Them, None);
    let id = OfferId { by, n: 1 };
    bench.signal(SignalEvent::Offered { leg, id, sdp });
    assert_eq!(bench.ours(B, id).len(), 1);
    bench.wait(98);
    bench.gives(A, "105");
    let out = bench.refuse(C, Refusal::Busy);
    let begins = |it: &Output| matches!(it, Output::Message(MessageOrder::Begin { leg: B, .. }));
    assert!(out.iter().any(begins), "{out:?}");
    let out = bench.wait(2);
    let back = open(D, place("101", 1).address);
    assert!(out.contains(&back), "{out:?}");
    let next = bench.exchange.next_due();
    assert!(next.is_some_and(|next| next > bench.now), "{next:?}");
}

/// Wherever it breaks, no other call ends, and nobody waits for ever for a word about it.
#[test]
fn if_a_transfer_breaks_everybody_hears_of_it() {
    type Does = fn(&mut Bench) -> Vec<Output>;
    let nothing: Does = |_| Vec::new();
    let both_talk: Does = |bench| {
        bench.talks(SECOND, "102", "105");
        Vec::new()
    };
    let one_rings: Does = |bench| {
        bench.rings_at(SECOND, "102", "105");
        Vec::new()
    };
    let one_greets: Does = |bench| {
        bench.greets_second();
        Vec::new()
    };
    let is_given: Does = |bench| bench.gives(B, "105");
    let gives: Does = |bench| bench.transfers(B, "105", None);
    let joins: Does = |bench| bench.transfers(B, "105", Some(SECOND));
    let joins_the_first: Does = |bench| bench.transfers(SECOND, "101", Some(B));
    let comes_back: Does = |bench| bench.refuse(bench.newest(), Refusal::Busy);
    let answers: Does = |bench| bench.answer(bench.newest());
    let takes: Does = |bench| {
        let mut out = bench.answer(bench.newest());
        out.extend(bench.no_news(bench.newest(), U1));
        out
    };
    for (n, (before, act, asks)) in [
        (nothing, gives, Some(B)),
        (both_talk, joins, Some(B)),
        (both_talk, joins_the_first, Some(SECOND)),
        (one_rings, joins, Some(B)),
        (one_rings, joins_the_first, Some(SECOND)),
        (one_greets, joins, Some(B)),
        (one_greets, joins_the_first, Some(SECOND)),
        (is_given, comes_back, None),
        (is_given, answers, None),
        (is_given, takes, None),
    ]
    .into_iter()
    .enumerate()
    {
        for fuse in 0.. {
            let mut bench = with_messages();
            let other = theirs(9);
            bench.talks(A, "101", "102");
            bench.call_from(other, Caller::Device(device("103", 1)), "103");
            before(&mut bench);
            let had_second = bench.exchange.legs.contains_key(&SECOND);
            let caught = bench.exchange.caught();
            bench.exchange.fuse = Some(fuse);
            let out = act(&mut bench);
            let has_broken = bench.exchange.fuse.take().is_none();
            let caught = bench.exchange.caught() - caught;
            assert_eq!(caught, u64::from(has_broken), "{n} {fuse}");
            assert!(bench.exchange.legs.contains_key(&other), "{n} {fuse}");
            if let Some(asks) = asks {
                let hears = out.iter().any(|output| match output {
                    Output::Signal(
                        SignalOrder::TransferResult { leg, .. } | SignalOrder::End { leg, .. },
                    ) => *leg == asks,
                    _ => false,
                });
                assert!(hears, "{n} {fuse}: {out:?}");
            }
            for known in bench.exchange.legs.values() {
                assert!(bench.exchange.calls.contains_key(&known.call), "{n} {fuse}");
            }
            let mut written = out;
            for leg in [A, B, SECOND] {
                written.extend(bench.gone(leg, Gone::HungUp));
            }
            assert_eq!(bench.exchange.calls.len(), 1, "{n} {fuse}");
            // Each of their calls is over once in the journal, as itself or as a part of the other.
            let over = |leg: LegId| {
                let call = record_of(leg);
                let is_over = |output: &&Output| match output {
                    Output::Journal(
                        Store::Calls,
                        Entry::Ended { record, .. } | Entry::Joined { record, .. },
                    ) => *record == call,
                    _ => false,
                };
                written.iter().filter(is_over).count()
            };
            assert_eq!(over(A), 1, "{n} {fuse}");
            assert_eq!(over(SECOND), usize::from(had_second), "{n} {fuse}");
            if !has_broken {
                break;
            }
        }
    }
}
