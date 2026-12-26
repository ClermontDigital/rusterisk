use std::sync::LazyLock;

use super::*;

static MUSIC: LazyLock<Vec<u8>> = LazyLock::new(music);
const SECOND: usize = 8000;

/// Table 1 of G.711, the other way: the middle of each step.
fn sample(byte: u8) -> f64 {
    let byte = byte ^ 0x55;
    let (segment, step) = (u32::from(byte >> 4 & 7), i32::from(byte & 0x0f));
    let size = match segment {
        0 => 2 * step + 1,
        _ => (2 * step + 33) << (segment - 1),
    };
    f64::from(if byte & 0x80 == 0 { -size } else { size })
}

fn loudness(sound: &[u8]) -> f64 {
    let squares = sound.iter().map(|byte| sample(*byte).powi(2));
    (squares.sum::<f64>() / sound.len() as f64).sqrt()
}

/// How much of a tone is in this.
fn strength(sound: &[u8], tone: f64) -> f64 {
    let (mut x, mut y) = (0.0, 0.0);
    for (n, byte) in sound.iter().enumerate() {
        let angle = TAU * tone * n as f64 / SECOND as f64;
        x += sample(*byte) * angle.cos();
        y += sample(*byte) * angle.sin();
    }
    f64::hypot(x, y)
}

#[test]
fn it_is_soft_and_never_stops() {
    // 64 notes, 400 ms from one to the next.
    assert_eq!(MUSIC.len(), 64 * 2 * SECOND / 5);
    let loudest = MUSIC.iter().map(|byte| sample(*byte).abs());
    let loudest = loudest.fold(0.0, f64::max);
    assert!((1300.0..=1500.0).contains(&loudest), "{loudest}");
    // Whoever hears nothing for a second thinks that the call is over. Also not where it begins
    // again.
    let twice = [MUSIC.as_slice(), &MUSIC].concat();
    for (n, part) in twice.chunks(SECOND / 4).enumerate() {
        let loudness = loudness(part);
        assert!((60.0..700.0).contains(&loudness), "{n}: {loudness}");
    }
}

/// A click is a step from one sample to the next that no tone makes.
#[test]
fn nobody_hears_where_it_begins_again() {
    let step = |pair: &[u8]| (sample(pair[1]) - sample(pair[0])).abs();
    let largest = MUSIC.windows(2).map(step).fold(0.0, f64::max);
    let seam = step(&[MUSIC[MUSIC.len() - 1], MUSIC[0]]);
    assert!(seam <= largest / 2.0, "{seam} of {largest}");
}

/// The first note has hardly begun in the first thousandth of a second. What is heard there is what
/// still rings of the last ones.
#[test]
fn the_last_notes_ring_on_into_the_beginning() {
    let loudness = loudness(&MUSIC[..SECOND / 1000]);
    assert!(loudness > 200.0, "{loudness}");
}

/// A note that is there at once clicks, and so does one that breaks off.
#[test]
fn a_note_comes_and_goes_softly() {
    let whole: f64 = OVERTONES.iter().sum();
    let (rise, last) = (samples(12), samples(RINGS_FOR) - 1);
    for note in CHORDS.concat() {
        let tone = frequency(note);
        for at in 0..rise {
            let most = whole * at as f64 / rise as f64;
            assert!(sound(tone, at).abs() <= most, "{note} {at}");
        }
        for at in last - 8..=last {
            assert!(sound(tone, at).abs() < 0.001, "{note} {at}");
        }
    }
}

#[test]
fn each_note_can_be_heard_when_it_comes() {
    let step = 2 * SECOND / 5;
    for (n, part) in MUSIC.chunks(step).enumerate() {
        let note = CHORDS[n / 8][FIGURE[n % 8]];
        // Stronger than its neighbours, which are not in any of the chords at that place.
        let here = strength(part, frequency(note));
        for other in [note - 1, note + 1] {
            let is_in_chord = CHORDS[n / 8].contains(&other);
            let other = strength(part, frequency(other));
            assert!(is_in_chord || here > other, "{n}: {here} {other}");
        }
    }
}

/// What is lower does not get through a telephone, and what is higher sounds shrill in one.
#[test]
fn all_notes_are_in_the_middle_of_what_a_telephone_passes_on() {
    assert!((439.9..440.1).contains(&frequency(69)));
    for note in CHORDS.concat() {
        assert!((250.0..=800.0).contains(&frequency(note)), "{note}");
    }
}
