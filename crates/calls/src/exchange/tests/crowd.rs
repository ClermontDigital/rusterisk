//! What the journal has when somebody calls for help again and again.

use super::*;

const AT_HOME: [u8; 4] = [192, 168, 1, 1];
const SOMEWHERE: [u8; 4] = [203, 0, 113, 9];
/// How many calls of a phone are written one by one.
const WHOLE: u64 = limits::RECORD_WHOLE_OF_DEVICE as u64;

fn phone(extension: &str) -> Caller {
    Caller::Device(device(extension, 1))
}

/// An entry: which call it is, how many others it speaks for, and for how many seconds it has
/// waited.
type Short = (RecordId, u32, u32);

fn entries(out: &[Output]) -> Vec<Short> {
    let entries = out.iter().filter_map(|output| match output {
        Output::Journal(Store::Emergency, entry) => Some(entry),
        _ => None,
    });
    let entries = entries.map(|entry| match entry {
        Entry::Emergency {
            record,
            more,
            waited,
            ..
        } => (*record, *more, *waited),
        other => panic!("{other:?}"),
    });
    entries.collect()
}

/// Call `n` for help, from a text phone. Whatever the journal has of it, the phone is told at once
/// that there is no line.
fn dial(bench: &mut Bench, n: u64, from: &Caller, address: [u8; 4]) -> Vec<Short> {
    let leg = LegId {
        lane: Lane::Emergency,
        ..theirs(n)
    };
    let out = bench.signal(SignalEvent::Called {
        leg,
        record: record_of(leg),
        from: from.clone(),
        address: whence(from, address),
        is_at_home: matches!(from, Caller::Device(_)) && address != SOMEWHERE,
        dialled: Dialled::parse("106").unwrap(),
        unknown: None,
        shown: None,
        sdp: None,
    });
    assert_eq!(out[0], end(leg, Cause::NoTrunk));
    let entries = entries(&out);
    assert_eq!(entries.len(), out.len() - 1);
    entries
}

/// What the journal has when a call is written at once.
fn whole(n: u64) -> [Short; 1] {
    [(record_of(theirs(n)), 0, 0)]
}

/// So many calls from home at once, from number `first` on, that the last two are not written yet.
/// Gives what waits.
fn use_up(bench: &mut Bench, first: u64, from: &Caller) -> [Short; 1] {
    for n in first..first + WHOLE {
        assert_eq!(dial(bench, n, from, AT_HOME), whole(n));
    }
    let last = first + WHOLE + 1;
    for n in [last - 1, last] {
        assert_eq!(dial(bench, n, from, AT_HOME), []);
    }
    [(record_of(theirs(last)), 1, 0)]
}

#[test]
fn whoever_dials_again_and_again_hides_nobody() {
    for (floods, calls) in [
        ((phone("101"), AT_HOME), (phone("102"), [192, 168, 1, 2])),
        // Somebody else has the password of this phone.
        ((phone("101"), SOMEWHERE), (phone("101"), AT_HOME)),
        ((STRANGER, AT_HOME), (phone("101"), AT_HOME)),
        ((STRANGER, AT_HOME), (STRANGER, SOMEWHERE)),
        // Somebody gives the name of this phone from the internet.
        ((over_tls("101", 1), SOMEWHERE), (phone("101"), AT_HOME)),
        (
            (over_tls("101", 1), SOMEWHERE),
            (over_tls("102", 1), SOMEWHERE),
        ),
        ((over_tls("101", 1), SOMEWHERE), (STRANGER, AT_HOME)),
        ((STRANGER, AT_HOME), (over_tls("101", 1), SOMEWHERE)),
    ] {
        let mut bench = Bench::talking();
        let mut written = Vec::new();
        for n in 1..=20_001 {
            if n == 10_000 {
                assert_eq!(dial(&mut bench, n, &calls.0, calls.1), whole(n));
                written.extend(whole(n));
                continue;
            }
            written.extend(dial(&mut bench, n, &floods.0, floods.1));
            bench.now += Duration::from_millis(100);
            written.extend(entries(&bench.wait(0)));
        }
        assert_eq!(written[..5], [1, 2, 3, 4, 5].map(|n| whole(n)[0]));
        assert!(written.len() < 150, "{}", written.len());

        // The very last one waits, and not for ever.
        for _ in 0..2 {
            written.extend(entries(&bench.wait(limits::RECORD_SELDOM.as_secs())));
        }
        assert_eq!(written.last().unwrap().0, record_of(theirs(20_001)));
        let calls: BTreeSet<_> = written.iter().map(|(record, ..)| record).collect();
        assert_eq!(calls.len(), written.len());
        let more: u32 = written.iter().map(|(_, more, _)| more).sum();
        assert_eq!(calls.len() + more as usize, 20_001);

        // Two others have talked all the time.
        assert_eq!(bench.exchange.legs.len(), 2);
        assert_eq!(orders(bench.gone(A, Gone::HungUp)).len(), 3);
        assert!(bench.is_empty());
    }
}

/// Somebody hears that there is no line and dials again every 20 seconds, twice more than what is
/// written at once. The entry about the last call comes later, and says when that call was.
#[test]
fn an_entry_that_is_written_later_says_when_the_call_was() {
    let callers = [
        (phone("101"), WHOLE),
        (STRANGER, 5),
        (over_tls("101", 1), 5),
    ];
    for (from, at_once) in callers {
        let mut bench = Bench::new();
        let mut written = Vec::new();
        let last = at_once + 2;
        for second in 0..=20 * last {
            let mut out = entries(&bench.wait(second.min(1)));
            if second % 20 == 0 && second < 20 * last {
                out.extend(dial(&mut bench, second / 20 + 1, &from, AT_HOME));
            }
            written.extend(out.into_iter().map(|entry| (second, entry)));
        }
        let expected = (0..at_once).map(|n| (20 * n, whole(n + 1)[0]));
        let mut expected: Vec<_> = expected.collect();
        // The last one of those was a minute before.
        let later = 20 * (at_once - 1) + 60;
        expected.push((later, (record_of(theirs(last)), 1, 20)));
        assert_eq!(written, expected, "{from:?}");
        assert_eq!(bench.exchange.crowd.next_due(), None);
    }
}

#[test]
fn what_waits_is_written_when_the_program_ends() {
    let mut bench = Bench::new();
    let phone = phone("101");
    let waits = use_up(&mut bench, 1, &phone);
    let out = bench.handle(Input::Stop);
    assert_eq!(entries(&out), waits);
    assert_eq!((out.len(), bench.exchange.next_due()), (1, None));

    // There can be calls until the very end, and each has its time or the next stop.
    assert_eq!(dial(&mut bench, 101, &phone, AT_HOME), []);
    let out = bench.wait(60);
    assert_eq!(entries(&out), [(record_of(theirs(101)), 0, 60)]);
    assert_eq!(dial(&mut bench, 102, &phone, AT_HOME), []);
    assert_eq!(entries(&bench.handle(Input::Stop)), whole(102));
    assert_eq!(bench.exchange.next_due(), None);
}

#[test]
fn after_a_restart_the_counts_go_on() {
    let entries = (1..=WHOLE).map(|n| {
        let entry = Entry::Emergency {
            record: record_of(theirs(100 + n)),
            by: phone("101"),
            address: Where::Direct(AT_HOME.into()),
            dialled: Dialled::parse("000").unwrap(),
            office: None,
            tried: None,
            connected: false,
            more: 0,
            more_tried: 0,
            more_connected: 0,
            waited: 0,
        };
        Earlier {
            at: Timestamp::UNIX_EPOCH,
            entry,
            is_at_home: true,
        }
    });
    let mut bench = Bench::new();
    assert_eq!(bench.handle(Input::Attempts(entries.collect())), []);
    assert_eq!(dial(&mut bench, 1, &phone("101"), AT_HOME), []);
    assert_eq!(dial(&mut bench, 2, &phone("101"), SOMEWHERE), whole(2));
    assert_eq!(dial(&mut bench, 3, &phone("102"), AT_HOME), whole(3));
}

/// Where a phone rings changes with each sign-in. With whom its calls count does not.
#[test]
fn signing_in_elsewhere_changes_no_count() {
    let phone = phone("101");
    let is_at = |bench: &mut Bench, address: [u8; 4]| {
        let place = Place {
            address: address.into(),
            ..place("101", 1)
        };
        let now = bench.now;
        bench.exchange.registered(now, device("101", 1), place);
    };
    let mut bench = Bench::new();
    is_at(&mut bench, SOMEWHERE);
    for n in 1..=1000 {
        dial(&mut bench, n, &phone, SOMEWHERE);
    }
    is_at(&mut bench, AT_HOME);
    let waits = use_up(&mut bench, 2000, &phone);
    // Whatever comes from there now takes nothing from what waits here.
    is_at(&mut bench, SOMEWHERE);
    assert_eq!(dial(&mut bench, 3000, &phone, SOMEWHERE), []);
    let [(here, more, _)] = waits;
    let out = entries(&bench.handle(Input::Stop));
    let elsewhere = record_of(theirs(3000));
    assert_eq!(out, [(here, more, 0), (elsewhere, 1000 - WHOLE as u32, 0)]);
}

/// Those that signalling could not take count like all others.
#[test]
fn a_call_that_was_not_taken_counts_where_it_comes_from() {
    let not_taken = |bench: &mut Bench, n, address: [u8; 4]| {
        let out = bench.signal(SignalEvent::InVain {
            record: record_of(theirs(n)),
            from: phone("101"),
            address: Where::Direct(address.into()),
            is_at_home: address != SOMEWHERE,
            dialled: Dialled::parse("000").unwrap(),
            count: 1,
        });
        entries(&out)
    };
    for (here, there) in [(AT_HOME, SOMEWHERE), (SOMEWHERE, AT_HOME)] {
        let mut bench = Bench::new();
        for n in 1..=WHOLE {
            assert_eq!(dial(&mut bench, n, &phone("101"), here), whole(n));
        }
        assert_eq!(not_taken(&mut bench, 101, here), []);
        assert_eq!(not_taken(&mut bench, 102, there), whole(102));
    }
}

#[test]
fn what_waits_of_a_phone_is_written_when_it_is_removed() {
    let mut bench = Bench::new();
    let waits = use_up(&mut bench, 1, &phone("102"));
    let out = bench.handle(site_without(&[("102", 1)]));
    assert_eq!(entries(&out), waits);
    assert_eq!(out.len(), 1);
}

/// The record is there for the calls, and not the other way round. What waits in it is written,
/// unless that breaks as well.
#[test]
fn a_record_that_breaks_costs_no_call_and_no_entry_of_it() {
    type Act = fn(&mut Bench) -> Vec<Output>;
    let phone = phone("101");
    for (breaks, count) in [(1, 1), (2, 0)] {
        let mut bench = Bench::talking();
        let waits = use_up(&mut bench, 1, &phone);
        bench.exchange.breaks_the_count = breaks;
        let expected = [&waits[..count], &whole(101)].concat();
        assert_eq!(dial(&mut bench, 101, &phone, AT_HOME), expected);
        assert_eq!(bench.exchange.caught(), 1);
        // It has begun anew.
        assert_eq!(bench.exchange.crowd.next_due(), None);

        // Whatever else breaks it, the two talk on.
        let steps: [(u64, Act); 4] = [
            (2, |bench| bench.handle(Input::Attempts(Vec::new()))),
            (3, |bench| bench.handle(site_without(&[("911", 1)]))),
            (4, |bench| bench.wait(60)),
            (5, |bench| bench.handle(Input::Stop)),
        ];
        for (caught, step) in steps {
            let [(record, more, _)] = use_up(&mut bench, 1000 * caught, &phone);
            let waited = if caught == 4 { 60 } else { 0 };
            bench.exchange.breaks_the_count = breaks;
            let out = step(&mut bench);
            assert_eq!(entries(&out), [(record, more, waited)][..count]);
            assert_eq!(bench.exchange.caught(), caught);
            // Only the end of the program is the end of that call.
            assert_eq!(orders(out).len(), if caught == 5 { 4 } else { 0 });
        }
        assert!(bench.is_empty());
    }
}

/// Also if it breaks half way, each call is written or counted, and none of them twice.
#[test]
fn a_record_that_breaks_half_way_loses_nothing() {
    type Act = fn(&mut Bench, u64) -> Vec<Short>;
    let steps: [(u64, Act); 5] = [
        (0, |bench, _| entries(&bench.wait(60))),
        (0, |bench, _| entries(&bench.handle(Input::Stop))),
        (0, |bench, _| {
            let site = site_without(&[("101", 1), ("102", 1)]);
            entries(&bench.handle(site))
        }),
        // This one waits.
        (1, |bench, n| dial(bench, n, &phone("101"), AT_HOME)),
        // This one is written at once, and speaks for those before it.
        (1, |bench, n| {
            bench.now += Duration::from_secs(60);
            dial(bench, n, &phone("101"), AT_HOME)
        }),
    ];
    for (place, (more_calls, step)) in steps.into_iter().enumerate() {
        for fuse in 0.. {
            let mut bench = Bench::new();
            let mut written = Vec::new();
            let mut calls = 0;
            for from in [phone("101"), phone("102"), STRANGER] {
                for _ in 0..WHOLE + 2 {
                    calls += 1;
                    written.extend(dial(&mut bench, calls, &from, AT_HOME));
                }
            }
            bench.exchange.breaks_in_the_count = Some(fuse);
            written.extend(step(&mut bench, calls + 1));
            calls += more_calls;
            let has_broken = bench.exchange.breaks_in_the_count.take().is_none();
            assert_eq!(bench.exchange.caught(), u64::from(has_broken));
            written.extend(entries(&bench.handle(Input::Stop)));

            let records: BTreeSet<_> = written.iter().map(|(record, ..)| record).collect();
            assert_eq!(records.len(), written.len(), "step {place}, fuse {fuse}");
            let more: u32 = written.iter().map(|(_, more, _)| more).sum();
            let all = written.len() as u64 + u64::from(more);
            assert_eq!(all, calls, "step {place}, fuse {fuse}");
            if !has_broken {
                assert!(fuse >= 1, "step {place}");
                break;
            }
        }
    }
}
