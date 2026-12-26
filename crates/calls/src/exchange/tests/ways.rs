//! Where a call goes that nobody has taken, and how long it rings on the way.

use super::*;

const NEXT: [LegId; 3] = [C, D, ours(4)];

type Change = fn(&mut Site);

/// The site after a change, which may break its rules. Every phone has signed in.
fn with(change: impl FnOnce(&mut Site)) -> Bench {
    let mut bench = Bench::new();
    let out = change_site(&mut bench, change);
    assert_eq!(out, []);
    bench
}

fn change_site(bench: &mut Bench, change: impl FnOnce(&mut Site)) -> Vec<Output> {
    let mut site = Site::clone(&bench.exchange.site);
    change(&mut site);
    bench.handle(Input::Site(Arc::new(site)))
}

fn find<'a>(site: &'a mut Site, number: &str) -> &'a mut Extension {
    let mut extensions = site.extensions.iter_mut();
    extensions.find(|it| it.number.as_str() == number).unwrap()
}

fn to_extension(number: &str) -> Target {
    Target::Extension(id_of(number))
}

fn outside(then: Option<Target>) -> Target {
    Target::Outside {
        number: FullNumber::parse("+61491570156").unwrap(),
        seconds: 20,
        then: then.map(Box::new),
    }
}

/// Sound is ready for all phones that are called now, and they ring. Says which ones, and as which
/// call.
fn ring(bench: &mut Bench) -> Vec<(DeviceId, types::CallId)> {
    let known = bench.exchange.legs.values().map(|known| &known.leg);
    let legs: Vec<_> = known
        .filter(|leg| !leg.in_signalling)
        .map(|leg| leg.id)
        .collect();
    let mut phones = Vec::new();
    for leg in legs {
        let out = bench.ours(leg, U0);
        let [
            Output::Signal(SignalOrder::Call {
                to: Destination::Contact { device, .. },
                call,
                ..
            }),
        ] = &out[..]
        else {
            panic!("{out:?}");
        };
        phones.push((device.clone(), call.unwrap()));
        bench.signal(rings(leg));
    }
    phones
}

fn who_rings(bench: &mut Bench) -> Vec<DeviceId> {
    ring(bench).into_iter().map(|(device, _)| device).collect()
}

fn all_of_103() -> [DeviceId; 3] {
    [1, 2, 3].map(|n| device("103", n))
}

/// Why the first call is over.
fn end_of(bench: &Bench, out: &[Output]) -> Cause {
    assert!(bench.is_empty());
    bench.record(out).3
}

#[test]
fn how_long_phones_ring() {
    let begin = || with(|site| find(site, "102").seconds = 20);
    // From the moment when the first one rings.
    let mut bench = begin();
    bench.call("102");
    assert_eq!(bench.wait(8), []);
    ring(&mut bench);
    assert_eq!(bench.wait(19), []);
    let out = bench.wait(1);
    assert_eq!(bench.record(&out), (None, 28, 0, Cause::NoAnswer));

    // Also when it takes nearly as long as it may.
    let within = limits::RINGS_WITHIN.as_secs();
    let mut bench = begin();
    bench.call("102");
    assert_eq!(bench.wait(within - 1), []);
    ring(&mut bench);
    assert_eq!(bench.wait(19), []);
    let out = bench.wait(1);
    let rang = u32::try_from(within + 19).unwrap();
    assert_eq!(bench.record(&out), (None, rang, 0, Cause::NoAnswer));

    // One that rings later than the others does not make it longer.
    let mut bench = with(|site| find(site, "103").seconds = 20);
    bench.call("103");
    bench.signal(rings(B));
    assert_eq!(bench.wait(15), []);
    bench.signal(rings(C));
    bench.signal(rings(B));
    assert_eq!(bench.wait(4), []);
    assert_eq!(end_of_wait(&mut bench, 1), Cause::NoAnswer);

    // Some send sound of their own with that word.
    let mut bench = begin();
    bench.call("102");
    bench.ours(B, U0);
    let early = Some(sdp("their music"));
    let out = bench.signal(SignalEvent::Rings { leg: B, early });
    assert_eq!(out.len(), 1);
    assert_eq!(bench.wait(19), []);
    assert_eq!(end_of_wait(&mut bench, 1), Cause::NoAnswer);

    // Tests can make it shorter than any site can.
    let mut bench = begin();
    bench.exchange.settings.ring = Some(Duration::from_secs(3));
    bench.call("102");
    ring(&mut bench);
    assert_eq!(bench.wait(2), []);
    assert_eq!(end_of_wait(&mut bench, 1), Cause::NoAnswer);
}

/// Until a phone says that it rings, the caller may hear nothing. So nobody waits for the time that
/// the site gives a phone which rings.
#[test]
fn a_call_goes_on_from_phones_that_do_not_say_that_they_ring() {
    let begin = |then| {
        with(|site| {
            let silent = find(site, "102");
            (silent.seconds, silent.then) = (120, then);
        })
    };
    let within = limits::RINGS_WITHIN.as_secs();
    let mut bench = begin(Some(to_extension("103")));
    bench.call("102");
    // One has got the call and only does not say anything.
    bench.ours(B, U0);
    assert_eq!(bench.wait(within - 1), []);
    let out = bench.wait(1);
    assert_eq!(out[..2], [end(B, Cause::NoAnswer), close(B)]);
    assert_eq!(who_rings(&mut bench), all_of_103());
    // What it says now comes too late.
    assert_eq!(bench.signal(rings(B)), []);
    assert_eq!(bench.wait(29), []);
    assert_eq!(end_of_wait(&mut bench, 1), Cause::NoAnswer);

    // The same for all phones of a group.
    let mut bench = with_group(Some(to_extension("103")));
    change_site(&mut bench, |site| site.groups[0].seconds = 120);
    bench.call("600");
    assert_eq!(bench.wait(within - 1), []);
    bench.wait(1);
    assert_eq!(who_rings(&mut bench), all_of_103());

    // Without anybody else, the call is over.
    let mut bench = begin(None);
    bench.call("102");
    assert_eq!(bench.wait(within - 1), []);
    let out = bench.wait(1);
    let rang = u32::try_from(within).unwrap();
    assert_eq!(bench.record(&out), (None, rang, 0, Cause::NoAnswer));
}

/// A phone can answer without a word before that. If its sound is of no use, the others have the
/// time that is left, and no more.
#[test]
fn an_answer_of_no_use_makes_nobody_wait_longer() {
    let mut bench = Bench::new();
    bench.call("103");
    for leg in [B, C, D] {
        bench.ours(leg, U0);
    }
    let within = limits::RINGS_WITHIN.as_secs();
    assert_eq!(bench.wait(within - 1), []);
    bench.answer(C);
    let (leg, id, why) = (C, U0, Unusable::NoCommonCodec);
    bench.sound(SoundEvent::Unusable { leg, id, why });
    assert_eq!(bench.wait(0), []);
    assert_eq!(end_of_wait(&mut bench, 1), Cause::NoCodec);
}

fn end_of_wait(bench: &mut Bench, seconds: u64) -> Cause {
    let out = bench.wait(seconds);
    end_of(bench, &out)
}

/// 101 has called 102, which did not work out for whatever reason, and that leads to 103.
#[test]
fn a_call_that_nobody_takes_goes_on() {
    type Act = fn(&mut Bench) -> Vec<Output>;
    let reasons: [Act; 6] = [
        |bench| bench.wait(30),
        |bench| bench.refuse(B, Refusal::Busy),
        |bench| bench.refuse(B, Refusal::Declined),
        |bench| bench.refuse(B, Refusal::NoReply),
        |bench| bench.gone(B, Gone::Broken),
        |bench| {
            bench.answer(B);
            let (leg, id, why) = (B, U0, Unusable::NoCommonCodec);
            let out = bench.sound(SoundEvent::Unusable { leg, id, why });
            // Sound has made this for the phone that has gone.
            assert_eq!(bench.ours(A, T0), []);
            out
        },
    ];
    for (n, does) in reasons.into_iter().enumerate() {
        let mut bench = with(|site| find(site, "102").then = Some(to_extension("103")));
        bench.call("102");
        assert_eq!(who_rings(&mut bench), [device("102", 1)]);
        let out = does(&mut bench);
        for (leg, n) in NEXT.into_iter().zip(1..) {
            assert!(out.contains(&open(leg, place("103", n).address)), "{out:?}");
        }
        assert!(out.contains(&close(B)), "{n}: {out:?}");
        let left: Vec<_> = bench.exchange.legs.keys().copied().collect();
        assert_eq!(left, [A, C, D, ours(4)], "{n}");

        // They have all the time that they have for any other call.
        bench.ours(C, U0);
        // The caller hears already that it rings.
        assert_eq!(bench.signal(rings(C)), []);
        assert_eq!(bench.wait(29), []);
        assert_eq!(bench.answer(C).len(), 2);
        assert_eq!(bench.ours(A, T0)[..1], [join(A, C)]);
        bench.now += Duration::from_secs(5);
        let out = bench.gone(A, Gone::HungUp);
        let (by, _, talked, why) = bench.record(&out);
        assert_eq!(
            (by, talked, why),
            (Some(party("103", 1)), 5, Cause::HungUp),
            "{n}"
        );
        assert!(bench.is_empty());
    }
}

fn join(a: LegId, b: LegId) -> Output {
    Output::Sound(SoundOrder::Join { a, b })
}

/// Nobody waits for a phone that is not there or does not want to ring.
#[test]
fn whoever_is_away_or_has_no_phone_is_left_out_at_once() {
    for away in [true, false] {
        let mut bench = with(|site| {
            let extension = find(site, "102");
            extension.then = Some(outside(Some(to_extension("103"))));
            extension.away = away;
            if !away {
                extension.devices.clear();
            }
        });
        let out = bench.call("102");
        assert!(!out.contains(&open(B, place("102", 1).address)));
        assert_eq!(who_rings(&mut bench), all_of_103());
    }

    // And without anybody else, the call is over.
    let mut bench = with(|site| find(site, "103").away = true);
    let out = bench.call("103");
    assert_eq!(end_of(&bench, &out), Cause::NoAnswer);

    // It counts from the next step on.
    let mut bench = with(|site| find(site, "102").then = Some(to_extension("103")));
    bench.call("102");
    ring(&mut bench);
    assert_eq!(
        change_site(&mut bench, |site| {
            find(site, "102").away = true;
            find(site, "103").away = true;
        }),
        []
    );
    assert_eq!(end_of_wait(&mut bench, 30), Cause::NoAnswer);
}

/// What the caller is told is what says most of all that has happened.
#[test]
fn why_nobody_on_the_whole_way_has_answered() {
    let begin = || {
        let mut bench = with(|site| find(site, "102").then = Some(to_extension("911")));
        bench.call("102");
        ring(&mut bench);
        bench
    };
    for (first, second, why) in [
        (Refusal::Busy, Refusal::NoReply, Cause::Busy),
        (Refusal::NoReply, Refusal::Busy, Cause::Busy),
        (Refusal::NoReply, Refusal::NoReply, Cause::Offline),
        (Refusal::NoCodec, Refusal::Unavailable, Cause::NoCodec),
    ] {
        let mut bench = begin();
        bench.refuse(B, first);
        assert_eq!(who_rings(&mut bench), [device("911", 1)]);
        let out = bench.refuse(C, second);
        assert_eq!(end_of(&bench, &out), why, "{first:?} {second:?}");
    }
    // Once someone could have answered for the whole time, the others say less than that.
    let mut bench = begin();
    bench.wait(30);
    ring(&mut bench);
    let out = bench.refuse(C, Refusal::NoReply);
    assert_eq!(end_of(&bench, &out), Cause::NoAnswer);
    let mut bench = begin();
    bench.refuse(B, Refusal::Busy);
    ring(&mut bench);
    assert_eq!(end_of_wait(&mut bench, 30), Cause::NoAnswer);
    // Nobody could answer a phone that has never said that it rings.
    let mut bench = begin();
    bench.refuse(B, Refusal::Busy);
    let within = limits::RINGS_WITHIN.as_secs();
    assert_eq!(end_of_wait(&mut bench, within), Cause::Busy);
}

fn by_hours(schedule: u32, open: Target, closed: Target) -> Target {
    Target::ByHours {
        schedule: ScheduleId(schedule),
        open: Box::new(open),
        closed: Box::new(closed),
    }
}

/// Which schedules are closed is said from outside, because there is no clock of the world here.
#[test]
fn a_call_goes_by_the_hours_when_it_gets_there() {
    let mut bench = with(|site| {
        let hours = by_hours(1, to_extension("102"), to_extension("911"));
        find(site, "104").then = Some(hours);
    });
    let is_closed = |bench: &mut Bench, closed: &[u32]| {
        let closed = closed.iter().map(|id| ScheduleId(*id)).collect();
        assert_eq!(bench.handle(Input::Closed(closed)), []);
    };
    // Each list takes the place of the one before it. What is not in it is open, also what nobody
    // has said anything about yet.
    for (closed, there) in [
        (None, "102"),
        (Some(&[1, 2][..]), "911"),
        (Some(&[2]), "102"),
        (Some(&[1]), "911"),
        (Some(&[]), "102"),
    ] {
        if let Some(closed) = closed {
            is_closed(&mut bench, closed);
        }
        bench.call("104");
        assert_eq!(ring(&mut bench)[0].0, device(there, 1), "{closed:?}");
        // The hour strikes, and whoever rings goes on.
        is_closed(&mut bench, &[1]);
        assert_eq!(bench.wait(29), []);
        is_closed(&mut bench, &[]);
        assert_eq!(end_of_wait(&mut bench, 1), Cause::NoAnswer);
        assert!(bench.is_empty());
    }
}

/// It counts as one of the steps that a call can take, as it does in `link::check`.
#[test]
fn the_hours_are_a_step_on_the_way() {
    let way = |hours: usize| {
        let mut target = to_extension("102");
        for n in 0..hours {
            let id = n.try_into().unwrap();
            target = by_hours(id, target, Target::Say(Prompt::Closed));
        }
        target
    };
    // The extension that is dialled is a step as well, and so is the one at the end.
    let most = limits::TARGET_STEPS - 2;
    for (hours, rings) in [(most, true), (most + 1, false)] {
        let mut bench = with(|site| find(site, "104").then = Some(way(hours)));
        let out = bench.call("104");
        match rings {
            true => assert_eq!(who_rings(&mut bench), [device("102", 1)]),
            false => assert_eq!(end_of(&bench, &out), Cause::Offline),
        }
    }
}

/// Nothing can speak or take a message yet. Until then the caller neither waits without an end nor
/// in silence.
#[test]
fn what_cannot_be_done_yet_ends_the_call() {
    let nobody = Cause::Offline;
    for (target, why) in [
        (Target::Say(Prompt::Closed), nobody),
        (Target::Messages(id_of("102")), nobody),
        (
            by_hours(1, Target::Say(Prompt::Closed), to_extension("103")),
            nobody,
        ),
        (outside(None), nobody),
        // Nobody was rung, so that is all there is to say.
        (
            outside(Some(Target::Say(Prompt::NotInUse))),
            Cause::NotFound,
        ),
    ] {
        let mut bench = with(|site| {
            find(site, "102").then = Some(target.clone());
        });
        bench.call("102");
        ring(&mut bench);
        assert_eq!(end_of_wait(&mut bench, 30), Cause::NoAnswer, "{target:?}");
        let mut bench = with(|site| find(site, "104").then = Some(target));
        let out = bench.call("104");
        assert_eq!(end_of(&bench, &out), why);
    }
}

/// 911 is away, and 104 has no phone.
fn with_group(then: Option<Target>) -> Bench {
    with(|site| {
        find(site, "911").away = true;
        // That of a member does not count while the group rings.
        find(site, "102").then = Some(Target::Say(Prompt::Closed));
        let members = ["102", "911", "104", "103", "101"];
        site.groups = vec![group("600", &members, then)];
    })
}

#[test]
fn a_group_rings_all_members_who_are_here() {
    let mut bench = with_group(Some(to_extension("104")));
    bench.call("600");
    let phones = ring(&mut bench);
    let (devices, calls): (Vec<_>, Vec<_>) = phones.into_iter().unzip();
    // Not the phone that calls.
    let [first, second, third] = all_of_103();
    assert_eq!(devices, [device("102", 1), first, second, third]);
    // The phones of one person are told that it is the same call, and others are not.
    assert_eq!(calls[1..], [calls[1]; 3]);
    assert_ne!(calls[0], calls[1]);

    // Two of them have no time. The others go on until the time of the group is over.
    assert_eq!(bench.refuse(B, Refusal::Declined), [close(B)]);
    assert_eq!(bench.refuse(D, Refusal::Declined), [close(D)]);
    assert_eq!(bench.wait(9), []);
    assert_eq!(end_of_wait(&mut bench, 1), Cause::NoAnswer);

    let mut bench = with_group(None);
    bench.call("600");
    ring(&mut bench);
    bench.answer(D);
    let out = bench.ours(A, T0);
    assert_eq!(out[0], join(A, D));
    assert_eq!(bench.answered[&record_of(A)], party("103", 2));
    assert_eq!(bench.exchange.legs.len(), 2);
}

/// `check` refuses such a site, but the engine uses an older one of its own all the same.
#[test]
fn an_extension_comes_before_a_group_with_its_number() {
    let mut bench = with(|site| site.groups = vec![group("102", &["103"], None)]);
    bench.call("102");
    assert_eq!(who_rings(&mut bench), [device("102", 1)]);
}

/// The same for a member that a group has twice.
#[test]
fn each_member_of_a_group_rings_once() {
    let members = ["102", "103", "102"];
    let mut bench = with(|site| site.groups = vec![group("600", &members, None)]);
    let out = bench.call("600");
    let who = ["102", "103"].map(id_of).to_vec();
    assert_eq!(written(&out), [(record_of(A), who)]);
    let [first, second, third] = all_of_103();
    let phones = [device("102", 1), first, second, third];
    assert_eq!(who_rings(&mut bench), phones);
}

#[test]
fn where_a_group_leads_to() {
    for (does, why) in [(0, Cause::NoAnswer), (1, Cause::Busy)] {
        let mut bench = with_group(Some(to_extension("911")));
        bench.call("600");
        ring(&mut bench);
        let out = match does {
            0 => bench.wait(10),
            _ => {
                let legs = [B, C, D, ours(4)];
                let out = legs.map(|leg| bench.refuse(leg, Refusal::Busy));
                out.concat()
            }
        };
        // 911 is away.
        assert_eq!(end_of(&bench, &out), why);
    }

    // Everybody is away, so nobody waits.
    let mut bench = with_group(Some(to_extension("103")));
    change_site(&mut bench, |site| {
        site.groups[0].members = vec![id_of("911"), id_of("102")];
        find(site, "102").away = true;
    });
    bench.call("600");
    assert_eq!(who_rings(&mut bench), all_of_103());

    let mut bench = with_group(None);
    change_site(&mut bench, |site| {
        site.groups[0].members = vec![id_of("911")];
    });
    let out = bench.call("600");
    assert_eq!(end_of(&bench, &out), Cause::NoAnswer);

    // A group in the way of somebody.
    let mut bench = with_group(None);
    change_site(&mut bench, |site| {
        find(site, "104").then = Some(Target::Group(GroupId(1)));
    });
    bench.call("104");
    assert_eq!(ring(&mut bench).len(), 4);
    assert_eq!(end_of_wait(&mut bench, 10), Cause::NoAnswer);
}

/// The members of the group 600 are a crowd.
fn with_a_large_group() -> Bench {
    let mut bench = Bench::in_a_large_office();
    let out = change_site(&mut bench, |site| {
        site.groups = vec![group("600", &CROWD, None)];
    });
    assert_eq!(out, []);
    bench
}

/// So many legs are free for phones, apart from the one of the next caller.
fn leave(bench: &mut Bench, free: usize) {
    bench.exchange.most_legs = bench.exchange.legs.len() + 1 + free;
}

/// Where the phones are that begin to ring, in this order.
fn called(out: &[Output]) -> Vec<IpAddr> {
    let phones = out.iter().filter_map(|output| match output {
        Output::Sound(SoundOrder::Open {
            leg,
            kind: SoundKind::Desk { signed_in_from },
            ..
        }) if leg.maker == Maker::Exchange => Some(*signed_in_from),
        _ => None,
    });
    phones.collect()
}

/// The phones of the crowd: the first one of each, then the second ones, and so on.
fn one_after_the_other() -> Vec<IpAddr> {
    let phones = (1..=PHONES_OF_EACH).flat_map(|n| CROWD.map(|it| place(it, n).address));
    phones.collect()
}

/// What the journal says about who rings, in this order.
fn written(out: &[Output]) -> Vec<(RecordId, Vec<ExtensionId>)> {
    let entries = out.iter().filter_map(|output| match output {
        Output::Journal(Store::Calls, Entry::Rings { record, extensions }) => {
            Some((*record, extensions.clone()))
        }
        _ => None,
    });
    entries.collect()
}

/// Each time that phones begin to ring, and with everyone who has one of them, once.
#[test]
fn the_journal_says_who_rings() {
    let entry = |who: &[&str]| {
        let who = who.iter().map(|it| id_of(it));
        vec![(record_of(A), who.collect::<Vec<_>>())]
    };
    // 911 is away, 104 has no phone, and 101 calls.
    let mut bench = with_group(Some(to_extension("103")));
    let out = bench.call("600");
    assert_eq!(written(&out), entry(&["102", "103"]));
    let is_entry = |output: &&Output| matches!(output, Output::Journal(..));
    let first = out.iter().find(is_entry);
    assert!(matches!(
        first,
        Some(Output::Journal(_, Entry::Began { .. }))
    ));
    // That they do ring is nothing new, and neither is that one of them does not want to.
    ring(&mut bench);
    assert_eq!(written(&bench.refuse(B, Refusal::Busy)), []);
    assert_eq!(written(&bench.wait(10)), entry(&["103"]));

    // Whoever is left out because there is no room does not ring.
    let mut bench = with_a_large_group();
    leave(&mut bench, 3);
    let out = bench.call("600");
    assert_eq!(written(&out), entry(&CROWD[..3]));

    // Nobody rings.
    for (number, free) in [("104", 3), ("102", 0)] {
        let mut bench = Bench::new();
        leave(&mut bench, free);
        assert_eq!(written(&bench.call(number)), [], "{number}");
    }
}

/// It leaves 40 legs to other calls, but a few of its phones ring as long as there is any room.
#[test]
fn how_many_phones_of_a_large_group_ring() {
    let mut counts = Vec::new();
    for free in 0..=80 {
        let mut bench = with_a_large_group();
        leave(&mut bench, free);
        let out = bench.call("600");
        let phones = called(&out);
        let expected = free.saturating_sub(40).max(5).min(free).min(32);
        assert_eq!(phones.len(), expected, "{free} are free");
        assert_eq!(phones, one_after_the_other()[..expected]);
        assert_eq!(out.contains(&end(A, Cause::Full)), free == 0, "{free}");
        counts.push(phones.len());
    }
    assert!(counts.is_sorted(), "{counts:?}");
    // One place is one phone. With one for each member, each of them rings.
    assert_eq!((counts[1], counts[52]), (1, CROWD.len()));
    assert_eq!(counts[80], limits::PHONES_PER_CALL);
}

/// A few calls to a large group do not take the places of all others.
#[test]
fn other_calls_find_room_beside_a_large_group() {
    let mut bench = with_a_large_group();
    let phones = [("102", 1), ("103", 1), ("103", 2), ("103", 3), ("911", 1)];
    for (n, (extension, phone)) in (2..).zip(phones) {
        bench.call_from(theirs(n), Caller::Device(device(extension, phone)), "600");
    }
    let free = limits::LEGS - bench.exchange.legs.len();
    assert_eq!(free, limits::LEGS_KEPT);
    let out = bench.call("102");
    assert_eq!(called(&out), [place("102", 1).address]);
}

/// A phone that is switched off must not take the place of one that could be answered, also not of
/// the second one of somebody else.
#[test]
fn phones_that_reply_ring_before_those_that_do_not() {
    let gone = ContactState::Failed;
    let at = |phones: &[(&str, u8)]| -> Vec<_> {
        phones.iter().map(|(it, n)| place(it, *n).address).collect()
    };
    let begin = || {
        let mut bench = with(|site| site.groups = vec![group("600", &["102", "103", "911"], None)]);
        bench.replies("102", 1, gone);
        bench.replies("103", 1, gone);
        bench
    };
    let all = [("103", 2), ("911", 1), ("103", 3), ("102", 1), ("103", 1)];
    for free in 1..=all.len() {
        let mut bench = begin();
        leave(&mut bench, free);
        let phones = called(&bench.call("600"));
        assert_eq!(phones, at(&all[..free]), "{free} are free");
    }

    // It is there again, or signs in again, or was gone from a place where it is not any more.
    let changes: [fn(&mut Bench); 3] = [
        |bench| bench.replies("103", 1, ContactState::Alive),
        |bench| bench.register("103", 1),
        |bench| {
            let contact = ContactId(9999);
            bench.signal(SignalEvent::Registered {
                device: device("103", 1),
                contact,
                address: place("103", 1).address,
            });
            bench.replies("103", 1, ContactState::Failed);
        },
    ];
    for change in changes {
        let mut bench = begin();
        change(&mut bench);
        leave(&mut bench, 1);
        assert_eq!(called(&bench.call("103")), at(&[("103", 1)]));
    }
}

/// Somebody who calls the group from the desk is not there to take the call on the mobile.
#[test]
fn nobody_calls_their_own_phones_with_a_group() {
    let begin = |members: &[&str], then| {
        let group = group("600", members, then);
        with(|site| site.groups = vec![group])
    };
    let one_of_103 = || Caller::Device(device("103", 1));
    let mut bench = begin(&["103", "102"], None);
    bench.call_from(A, one_of_103(), "600");
    assert_eq!(who_rings(&mut bench), [device("102", 1)]);
    // The phones of a colleague all ring.
    let mut bench = begin(&["103", "102"], None);
    bench.call_from(A, Caller::Device(device("102", 1)), "600");
    assert_eq!(who_rings(&mut bench), all_of_103());

    // If nobody else is there, the call goes on at once, or ends.
    let mut bench = begin(&["103"], Some(to_extension("102")));
    bench.call_from(A, one_of_103(), "600");
    assert_eq!(who_rings(&mut bench), [device("102", 1)]);
    let mut bench = begin(&["103"], None);
    let out = bench.call_from(A, one_of_103(), "600");
    assert_eq!(end_of(&bench, &out), Cause::NoAnswer);
}

/// Whoever has called a colleague does not want to hear their own mobile when nobody answers there.
#[test]
fn no_way_leads_back_to_the_phones_of_the_caller() {
    let begin = |then: Option<Target>| {
        with(|site| {
            find(site, "102").then = Some(to_extension("103"));
            find(site, "103").then = then;
        })
    };
    let one_of_103 = || Caller::Device(device("103", 1));
    // The call goes on to whoever comes next.
    let mut bench = begin(Some(to_extension("911")));
    bench.call_from(A, one_of_103(), "102");
    assert_eq!(who_rings(&mut bench), [device("102", 1)]);
    let out = bench.wait(30);
    assert_eq!(written(&out), [(record_of(A), vec![id_of("911")])]);
    assert_eq!(who_rings(&mut bench), [device("911", 1)]);
    // Or it ends, and says why the colleague has not answered.
    let mut bench = begin(None);
    bench.call_from(A, one_of_103(), "102");
    let out = bench.refuse(B, Refusal::Busy);
    assert_eq!(end_of(&bench, &out), Cause::Busy);

    // Anybody else does come there.
    let mut bench = begin(None);
    bench.call("102");
    bench.refuse(B, Refusal::Busy);
    assert_eq!(who_rings(&mut bench), all_of_103());
    // And whoever dials their own number wants their other phones.
    let mut bench = begin(None);
    bench.call_from(A, one_of_103(), "103");
    let [_, second, third] = all_of_103();
    assert_eq!(who_rings(&mut bench), [second, third]);

    // A group on the way is like one that is dialled.
    let mut bench = with(|site| {
        find(site, "102").then = Some(Target::Group(GroupId(1)));
        site.groups = vec![group("600", &["103", "911"], None)];
    });
    bench.call_from(A, one_of_103(), "102");
    bench.refuse(B, Refusal::Busy);
    assert_eq!(who_rings(&mut bench), [device("911", 1)]);
}

/// The phones that stop make room for the next ones.
#[test]
fn a_call_goes_on_when_there_is_hardly_any_room() {
    let mut bench = with(|site| {
        site.extensions.push(extension("105", 3));
        find(site, "103").then = Some(to_extension("105"));
    });
    for n in 1..=3 {
        bench.register("105", n);
    }
    bench.call("103");
    ring(&mut bench);
    let legs = bench.exchange.legs.len();
    bench.exchange.most_legs = legs;
    bench.wait(30);
    assert_eq!(bench.exchange.legs.len(), legs);
    let phones = who_rings(&mut bench);
    for n in 1..=3 {
        assert!(phones.contains(&device("105", n)));
    }
}

/// The engine uses a site from the disk even if it does not follow the rules. Nobody may ring for
/// ever there, and nothing may stand still.
#[test]
fn a_circle_has_an_end() {
    // And how many phones ring one after the other.
    let circles: [(usize, Change); 5] = [
        (5, |site| {
            find(site, "102").then = Some(to_extension("102"));
        }),
        (5, |site| {
            find(site, "102").then = Some(to_extension("911"));
            find(site, "911").then = Some(to_extension("102"));
        }),
        (5, |site| {
            find(site, "102").then = Some(Target::Group(GroupId(1)));
            site.groups = vec![group("600", &["911"], Some(to_extension("102")))];
        }),
        (3, |site| {
            find(site, "102").then = Some(outside(Some(to_extension("102"))));
        }),
        // No circle, but one step more than there can be.
        (1, |site| {
            let last = to_extension("911");
            let way = (0..4).fold(last, |then, _| outside(Some(then)));
            find(site, "102").then = Some(way);
        }),
    ];
    for (n, circle) in circles {
        let mut bench = with(circle);
        let begins = bench.now;
        bench.call("102");
        // A second one goes on beside it.
        bench.call_from(theirs(2), Caller::Device(device("103", 1)), "101");
        let mut rung = 0;
        while bench.exchange.calls.contains_key(&1) {
            rung += ring(&mut bench).len();
            bench.wait(1);
            assert!(bench.now < begins + Duration::from_secs(151), "{n}");
        }
        assert_eq!(rung, n + 1);

        // With nobody there, it is over at once.
        let mut bench = with(circle);
        change_site(&mut bench, |site| {
            for extension in &mut site.extensions {
                extension.away = true;
            }
        });
        let out = bench.call("102");
        assert_eq!(end_of(&bench, &out), Cause::NoAnswer, "{n}");
    }
}

/// Nobody waits longer than that, also when nothing on the whole way says that it rings.
#[test]
fn five_steps_in_silence_have_an_end() {
    let mut bench = with(|site| find(site, "102").then = Some(to_extension("102")));
    let within = limits::RINGS_WITHIN.as_secs();
    let mut out = bench.call("102");
    for step in 1..=5 {
        assert_eq!(written(&out).len(), 1, "{step}");
        assert_eq!(bench.wait(within - 1), []);
        out = bench.wait(1);
    }
    assert_eq!(written(&out), []);
    assert_eq!(bench.record(&out), (None, 75, 0, Cause::NoAnswer));
    assert!(bench.is_empty());
}

/// The journal has the number that somebody had, and not the one that somebody else has now.
#[test]
fn a_number_that_changes_while_it_rings() {
    let mut bench = Bench::ringing("102");
    let out = change_site(&mut bench, |site| {
        find(site, "102").number = ExtensionNumber::parse("205").unwrap();
        find(site, "911").number = ExtensionNumber::parse("102").unwrap();
    });
    assert_eq!(out, []);
    bench.answer(B);
    bench.ours(A, T0);
    assert_eq!(bench.answered[&record_of(A)], party("102", 1));
    assert_eq!(bench.exchange.legs.len(), 2);
}
