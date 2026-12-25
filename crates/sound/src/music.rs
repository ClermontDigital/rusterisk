//! What somebody hears who is on hold: soft chords, one note after the other, again and again.
//!
//! The program makes it itself when it starts. So nobody else has a right to it, and there is no
//! file that could be missing.

use std::f64::consts::TAU;

use crate::{clip::to_a_law, rtp::CLOCK};

/// The peak, a little above that of the tones, because most of it is far below its peak.
const LOUDEST: f64 = 1400.0;

/// Four notes for each bar, from low to high, as a piano counts them: 69 is 440 Hz. A telephone
/// passes nothing on that is far below the lowest of them.
const CHORDS: [[u8; 4]; 8] = [
    [60, 67, 71, 76],
    [60, 64, 69, 76],
    [65, 69, 72, 76],
    [62, 67, 71, 74],
    [60, 67, 72, 76],
    [64, 67, 71, 74],
    [65, 69, 72, 77],
    [62, 67, 72, 74],
];
/// In which order they come.
const FIGURE: [usize; 8] = [0, 1, 2, 3, 2, 3, 2, 1];

/// From one note to the next, in thousandths of a second, and how long each can be heard.
const STEP: u32 = 400;
const RINGS_FOR: u32 = 2400;
/// How long a note needs to begin, so that it does not click, and to fade to about a third.
const RISE: f64 = 0.012;
const FADE: f64 = 0.7;
/// How much there is of the note itself and of what sounds above it.
const OVERTONES: [f64; 3] = [1.0, 0.3, 0.1];

/// In A-law. Its end goes over into its beginning.
pub fn music() -> Vec<u8> {
    let notes = CHORDS
        .iter()
        .flat_map(|chord| FIGURE.map(|which| chord.get(which).copied()));
    let notes: Vec<f64> = notes.flatten().map(frequency).collect();
    let mut waves = vec![0.0; notes.len() * samples(STEP)];
    let length = waves.len().max(1);
    for (n, note) in notes.into_iter().enumerate() {
        for at in 0..samples(RINGS_FOR) {
            // The last notes can still be heard when the first ones come again.
            if let Some(wave) = waves.get_mut((n * samples(STEP) + at) % length) {
                *wave += sound(note, at);
            }
        }
    }
    let peak = waves
        .iter()
        .fold(1.0, |most: f64, wave| most.max(wave.abs()));
    let waves = waves.iter().map(|wave| LOUDEST / peak * wave);
    waves.map(|wave| to_a_law(wave as i32)).collect()
}

fn samples(milliseconds: u32) -> usize {
    (milliseconds * CLOCK as u32 / 1000) as usize
}

fn frequency(note: u8) -> f64 {
    440.0 * 2f64.powf((f64::from(note) - 69.0) / 12.0)
}

/// One note, so many samples after its beginning.
fn sound(frequency: f64, at: usize) -> f64 {
    let time = at as f64 / CLOCK as f64;
    let end = f64::from(RINGS_FOR) / 1000.0;
    // It is over at its end and does not break off.
    let loudness = (time / RISE).min(1.0) * (-time / FADE).exp() * (1.0 - time / end);
    let waves = (1..).zip(OVERTONES);
    let waves =
        waves.map(|(times, share)| share * (TAU * frequency * f64::from(times) * time).sin());
    loudness * waves.sum::<f64>()
}

#[cfg(test)]
mod tests;
