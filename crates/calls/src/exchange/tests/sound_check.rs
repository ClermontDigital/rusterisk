//! A phone dials the sound check. The engine answers by itself, plays a tone for a few seconds and
//! hangs up.

use types::Clip;

use super::{emergency::urgent, *};
use crate::{plan::SOUND_CHECK, round::ROUND_TIME};

const WITHIN: u64 = limits::SOUND_CHECK_WITHIN.as_secs();

fn tone() -> Output {
    Output::Sound(SoundOrder::Play {
        leg: A,
        clips: vec![Clip::Check],
        repeat: true,
    })
}

fn answers() -> Output {
    Output::Signal(SignalOrder::Answer {
        leg: A,
        shown: None,
        sdp: sdp("ours"),
    })
}

fn is_written(out: &[Output]) -> bool {
    out.iter().any(|it| matches!(it, Output::Journal(..)))
}

/// 101 has dialled it, and has our answer.
fn answered() -> Bench {
    let mut bench = Bench::new();
    let out = bench.call(SOUND_CHECK);
    // Nobody rings, and nobody is called.
    let (leg, id, like) = (A, T0, None);
    let makes_answer = Output::Sound(SoundOrder::MakeAnswer { leg, id, like });
    assert_eq!(out.last(), Some(&makes_answer));
    assert_eq!(bench.exchange.legs.len(), 1);
    assert!(!is_written(&out));
    assert_eq!(bench.ours(A, T0), [answers()]);
    bench
}

#[test]
fn a_phone_hears_whether_sound_gets_through() {
    let mut bench = answered();
    // The tone begins when the phone has our answer, or it could miss the beginning.
    assert_eq!(bench.wait(1), []);
    assert_eq!(bench.signal(SignalEvent::Confirmed { leg: A }), [tone()]);
    // It goes on for as long as a page waits for sound, whatever sound says meanwhile.
    assert_eq!(bench.sound(SoundEvent::Played { leg: A }), []);
    assert_eq!(bench.wait(WITHIN - 1), []);
    // That was all, and the journal has heard nothing of it.
    assert_eq!(bench.wait(1), [end(A, Cause::HungUp), close(A)]);
    assert!(bench.is_empty());
}

/// Our answer can take a while on a network that loses packets, and the tone waits for that.
/// Signalling says much sooner than this that a phone is gone.
#[test]
fn the_tone_of_a_sound_check_waits_until_the_phone_has_our_answer() {
    let mut bench = answered();
    assert_eq!(bench.wait(2 * WITHIN), []);
    assert_eq!(bench.signal(SignalEvent::Confirmed { leg: A }), [tone()]);
    assert_eq!(bench.wait(WITHIN - 1), []);
    assert_eq!(bench.wait(1), [end(A, Cause::HungUp), close(A)]);
    assert!(bench.is_empty());
    // Without it, it is over like any round.
    let mut bench = answered();
    let round = ROUND_TIME.as_secs();
    assert_eq!(bench.wait(round - 1), []);
    assert_eq!(bench.wait(1), [end(A, Cause::HungUp), close(A)]);
    assert!(bench.is_empty());
    // And a phone that is gone leaves nothing.
    let mut bench = answered();
    assert_eq!(bench.gone(A, Gone::Lost), [close(A)]);
    assert!(bench.is_empty());
}

#[test]
fn whoever_hangs_up_in_a_sound_check_leaves_nothing_behind() {
    for hears_tone in [false, true] {
        let mut bench = answered();
        if hears_tone {
            bench.signal(SignalEvent::Confirmed { leg: A });
        }
        assert_eq!(bench.gone(A, Gone::HungUp), [close(A)]);
        assert!(bench.is_empty());
    }
    // Sound cannot do it.
    let mut bench = answered();
    let out = bench.sound(SoundEvent::Failed { leg: A });
    assert!(!is_written(&out));
    assert!(out.contains(&close(A)));
    assert!(bench.is_empty());
}

/// It is for the phones of the site. Anybody else has dialled a number that nobody has.
#[test]
fn only_a_phone_of_the_site_checks_its_sound() {
    let mut bench = Bench::new();
    let stranger = Caller::Stranger(WayIn::LocalNetwork);
    let out = bench.call_from(A, stranger, SOUND_CHECK);
    assert_eq!(orders(out.clone()), [end(A, Cause::NotAllowed)]);
    assert_eq!(bench.record(&out), (None, 0, 0, Cause::NotAllowed));
    assert!(bench.is_empty());
}

/// That lane is for calls for help. A phone whose other calls are all taken gets no place there
/// for this.
#[test]
fn a_sound_check_has_no_place_among_the_calls_for_help() {
    let mut bench = Bench::new();
    let leg = urgent(1);
    let out = bench.call_from(leg, Caller::Device(device("101", 1)), SOUND_CHECK);
    assert!(out.contains(&end(leg, Cause::Offline)), "{out:?}");
    let is_answer = |it: &Output| matches!(it, Output::Sound(SoundOrder::MakeAnswer { .. }));
    assert!(!out.iter().any(is_answer) && !is_written(&out), "{out:?}");
    assert!(bench.is_empty());
}

/// It takes a place like any other call, and one that gets none is not written down either.
#[test]
fn a_sound_check_keeps_to_the_limits_of_its_phone() {
    let mut bench = Bench::new();
    let phone = || Caller::Device(device("101", 1));
    for n in 1..=limits::CALLS_STARTED_PER_DEVICE as u64 {
        let out = bench.call_from(theirs(n), phone(), SOUND_CHECK);
        assert!(!is_written(&out), "{n}");
    }
    assert_eq!(bench.exchange.calls.len(), limits::CALLS_STARTED_PER_DEVICE);
    let out = bench.call_from(theirs(99), phone(), SOUND_CHECK);
    assert_eq!(out, [end(theirs(99), Cause::DeviceFull)]);
    // Any other number is written down as before.
    let out = bench.call_from(theirs(98), phone(), "102");
    assert_eq!(orders(out.clone()), [end(theirs(98), Cause::DeviceFull)]);
    assert!(is_written(&out));
}
