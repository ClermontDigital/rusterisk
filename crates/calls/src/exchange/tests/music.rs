//! Whoever listens while the other one holds the call hears music.

use types::Clip;

use super::*;

const DIALLED: &str = "0491570156";

fn music(leg: LegId) -> Vec<Output> {
    let clips = vec![Clip::Hold];
    let repeat = true;
    vec![Output::Sound(SoundOrder::Play { leg, clips, repeat })]
}

fn ends(leg: LegId) -> Vec<Output> {
    vec![Output::Sound(SoundOrder::Silence { leg })]
}

impl Bench {
    /// Sound says what this phone does from now on.
    pub(super) fn turns(&mut self, leg: LegId, sends: bool, hears: bool) -> Vec<Output> {
        self.sound(SoundEvent::Direction { leg, sends, hears })
    }
}

#[test]
fn one_holds_the_call_and_the_other_one_hears_music() {
    for (one, other) in [(A, B), (B, A)] {
        let mut bench = Bench::talking();
        for sends in [true, false] {
            assert_eq!(bench.turns(one, sends, false), music(other));
            // It says the same in another way, or that it is muted from now on.
            assert_eq!(bench.turns(one, !sends, false), []);
            assert_eq!(bench.turns(one, true, true), ends(other));
            assert_eq!(bench.turns(one, false, true), []);
        }
    }
}

/// Whoever holds the call hears nothing, and also no music.
#[test]
fn both_hold_the_call() {
    for goes_on in [A, B] {
        let mut bench = Bench::talking();
        assert_eq!(bench.turns(A, true, false), music(B));
        assert_eq!(bench.turns(B, true, false), ends(B));
        let waits = if goes_on == A { B } else { A };
        assert_eq!(bench.turns(goes_on, true, true), music(goes_on));
        assert_eq!(bench.turns(waits, true, true), ends(goes_on));
    }
}

/// A phone can answer like that, or call like that.
#[test]
fn a_call_can_be_on_hold_from_its_beginning() {
    for (holds, listens) in [(A, B), (B, A)] {
        let mut bench = Bench::ringing("102");
        bench.answer(B);
        assert_eq!(bench.turns(holds, false, false), []);
        let out = orders(bench.ours(A, T0));
        let answer = Output::Signal(SignalOrder::Answer {
            leg: A,
            shown: None,
            sdp: sdp("ours"),
        });
        let join = Output::Sound(SoundOrder::Join { a: A, b: B });
        let expected = [vec![join, answer], music(listens)].concat();
        assert_eq!(out, expected);
        assert_eq!(bench.turns(holds, true, true), ends(listens));
    }
}

/// A company outside has music of its own, and that goes to us like everything else. If nothing
/// comes, ours is there.
#[test]
fn whoever_holds_a_call_outside_can_have_other_music() {
    let mut bench = Bench::for_calls_out(calls_out::open_site(1));
    bench.talks_outside(A, DIALLED);
    let line = bench.line_for(A).unwrap();
    assert_eq!(bench.turns(line, true, false), []);
    assert_eq!(bench.turns(line, false, false), music(A));
    assert_eq!(bench.turns(line, true, false), ends(A));
    assert_eq!(bench.turns(line, true, true), []);
    // Somebody outside hears music as anybody else does.
    assert_eq!(bench.turns(A, true, false), music(line));
    assert_eq!(bench.turns(A, true, true), ends(line));
}
