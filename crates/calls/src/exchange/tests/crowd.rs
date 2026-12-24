//! What the journal has when somebody calls for help again and again.

use super::*;

const AT_HOME: [u8; 4] = [192, 168, 1, 1];
const SOMEWHERE: [u8; 4] = [203, 0, 113, 9];

fn phone(extension: &str) -> Caller {
    Caller::Device(device(extension, 1))
}

/// The entries: which call it is, and how many others each of them speaks for.
fn entries(out: &[Output]) -> Vec<(RecordId, u32)> {
    let entries = out.iter().filter_map(|output| match output {
        Output::Journal(Store::Emergency, Entry::Emergency { record, more, .. }) => {
            Some((*record, *more))
        }
        _ => None,
    });
    entries.collect()
}

/// Call `n` for help. Whatever the journal has of it, the phone is told at once that there is no
/// line.
fn dial(bench: &mut Bench, n: u64, from: &Caller, address: [u8; 4]) -> Vec<(RecordId, u32)> {
    let leg = LegId {
        lane: Lane::Emergency,
        ..theirs(n)
    };
    let out = bench.signal(SignalEvent::Called {
        leg,
        record: record_of(leg),
        from: from.clone(),
        address: address.into(),
        dialled: Dialled::parse("000").unwrap(),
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
fn whole(n: u64) -> [(RecordId, u32); 1] {
    [(record_of(theirs(n)), 0)]
}

#[test]
fn whoever_dials_again_and_again_hides_nobody() {
    let stranger = Caller::Stranger;
    for (floods, calls) in [
        ((phone("101"), AT_HOME), (phone("102"), [192, 168, 1, 2])),
        // Somebody else has the password of this phone.
        ((phone("101"), SOMEWHERE), (phone("101"), AT_HOME)),
        ((stranger.clone(), AT_HOME), (phone("101"), AT_HOME)),
        ((stranger.clone(), AT_HOME), (stranger, SOMEWHERE)),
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
        assert!(written.len() < 100, "{}", written.len());

        // The very last one waits, and not for ever.
        for _ in 0..2 {
            written.extend(entries(&bench.wait(limits::RECORD_SELDOM.as_secs())));
        }
        assert_eq!(written.last().unwrap().0, record_of(theirs(20_001)));
        let calls: BTreeSet<_> = written.iter().map(|(record, _)| record).collect();
        assert_eq!(calls.len(), written.len());
        let more: u32 = written.iter().map(|(_, more)| more).sum();
        assert_eq!(calls.len() + more as usize, 20_001);

        // Two others have talked all the time.
        assert_eq!(bench.exchange.legs.len(), 2);
        assert_eq!(orders(bench.gone(A, Gone::HungUp)).len(), 3);
        assert!(bench.is_empty());
    }
}

#[test]
fn what_waits_is_written_when_the_program_ends() {
    let mut bench = Bench::new();
    let phone = phone("101");
    for n in 1..=5 {
        assert_eq!(dial(&mut bench, n, &phone, AT_HOME), whole(n));
    }
    for n in 6..=10 {
        assert_eq!(dial(&mut bench, n, &phone, AT_HOME), []);
    }
    let out = bench.handle(Input::Stop);
    assert_eq!(entries(&out), [(record_of(theirs(10)), 4)]);
    assert_eq!((out.len(), bench.exchange.next_due()), (1, None));

    // There can be calls until the very end, and each has its time or the next stop.
    assert_eq!(dial(&mut bench, 11, &phone, AT_HOME), []);
    let out = bench.wait(limits::RECORD_THEN_EVERY.as_secs());
    assert_eq!(entries(&out), whole(11));
    assert_eq!(dial(&mut bench, 12, &phone, AT_HOME), []);
    assert_eq!(entries(&bench.handle(Input::Stop)), whole(12));
    assert_eq!(bench.exchange.next_due(), None);
}

#[test]
fn after_a_restart_the_counts_go_on() {
    let entries = (1..=5).map(|n| {
        let entry = Entry::Emergency {
            record: record_of(theirs(100 + n)),
            by: phone("101"),
            address: AT_HOME.into(),
            dialled: Dialled::parse("000").unwrap(),
            office: None,
            tried: None,
            connected: false,
            more: 0,
            more_tried: 0,
        };
        (Timestamp::UNIX_EPOCH, entry)
    });
    let mut bench = Bench::new();
    assert_eq!(bench.handle(Input::Attempts(entries.collect())), []);
    assert_eq!(dial(&mut bench, 1, &phone("101"), AT_HOME), []);
    assert_eq!(dial(&mut bench, 2, &phone("101"), SOMEWHERE), whole(2));
    assert_eq!(dial(&mut bench, 3, &phone("102"), AT_HOME), whole(3));
}

#[test]
fn what_waits_of_a_phone_is_written_when_it_is_removed() {
    let mut bench = Bench::new();
    for n in 1..=7 {
        dial(&mut bench, n, &phone("102"), AT_HOME);
    }
    let out = bench.handle(site_without(&[("102", 1)]));
    assert_eq!(entries(&out), [(record_of(theirs(7)), 1)]);
    assert_eq!(out.len(), 1);
}

/// The record is there for the calls, and not the other way round.
#[test]
fn a_record_that_breaks_costs_no_call_and_no_entry_of_it() {
    type Act = fn(&mut Bench) -> Vec<Output>;
    let phone = phone("101");
    let mut bench = Bench::talking();
    for n in 1..=6 {
        dial(&mut bench, n, &phone, AT_HOME);
    }
    bench.exchange.breaks_the_count = true;
    assert_eq!(dial(&mut bench, 7, &phone, AT_HOME), whole(7));
    assert_eq!(bench.exchange.caught(), 1);
    // It has begun anew.
    assert_eq!(bench.exchange.crowd.next_due(), None);
    assert_eq!(dial(&mut bench, 8, &phone, AT_HOME), whole(8));

    // Whatever else breaks it, the two talk on.
    let steps: [(u64, Act); 3] = [
        (2, |bench| bench.wait(limits::RECORD_SELDOM.as_secs())),
        (3, |bench| bench.handle(Input::Attempts(Vec::new()))),
        (4, |bench| bench.handle(site_without(&[("911", 1)]))),
    ];
    for (caught, step) in steps {
        for n in 1..=6 {
            dial(&mut bench, 10 * caught + n, &phone, AT_HOME);
        }
        bench.exchange.breaks_the_count = true;
        assert_eq!(step(&mut bench), []);
        assert_eq!(bench.exchange.caught(), caught);
        assert_eq!(bench.exchange.legs.len(), 2);
    }
    bench.exchange.breaks_the_count = true;
    assert_eq!(orders(bench.handle(Input::Stop)).len(), 4);
    assert!(bench.is_empty());
}
