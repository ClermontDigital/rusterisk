//! The sound of one message, from the packets of a phone to the bytes of a file.

use std::{collections::VecDeque, time::Duration};

use types::limits::LONGEST_MESSAGE;

/// Samples in a second.
const CLOCK: u32 = 8_000;
/// Bytes of a sample in the file.
const WIDTH: u32 = 2;
/// The bytes in front of the sound.
pub const HEADER: usize = 44;

/// How long a packet can be late and still have its place. After that, its place is silent.
const PATIENCE: u32 = CLOCK / 2;

/// Puts packets in order, and silence where none came.
///
/// Whoever calls says when a packet belongs, and can say anything. So nothing here is longer than
/// `LONGEST_MESSAGE`, whatever comes.
#[derive(Debug, Default)]
pub struct Recording {
    /// So many samples have been given away.
    given: u32,
    /// Those that come next.
    waiting: VecDeque<i16>,
}

impl Recording {
    /// `at` is the place of the first sample, counted from the beginning of the message. The sound
    /// is in A-law.
    pub fn add(&mut self, at: u32, sound: &[u8]) {
        for (place, byte) in (at..longest()).zip(sound) {
            let Some(place) = place.checked_sub(self.given) else {
                continue;
            };
            let place = place as usize;
            if place >= self.waiting.len() {
                self.waiting.resize(place + 1, 0);
            }
            if let Some(sample) = self.waiting.get_mut(place) {
                *sample = linear(*byte);
            }
        }
    }

    /// What has nothing more to wait for, as it stands in the file.
    pub fn ready(&mut self) -> Vec<u8> {
        let ready = self.waiting.len().saturating_sub(PATIENCE as usize);
        self.give(ready)
    }

    /// Everything that is left.
    pub fn rest(&mut self) -> Vec<u8> {
        self.give(self.waiting.len())
    }

    fn give(&mut self, samples: usize) -> Vec<u8> {
        self.given += samples as u32;
        let samples = self.waiting.drain(..samples);
        samples.flat_map(i16::to_le_bytes).collect()
    }

    /// How long it is by now.
    pub fn length(&self) -> Duration {
        let samples = u64::from(self.given) + self.waiting.len() as u64;
        Duration::from_micros(samples * 1_000_000 / u64::from(CLOCK))
    }

    /// Of the whole file, with what still waits.
    pub fn bytes(&self) -> u64 {
        let samples = u64::from(self.given) + self.waiting.len() as u64;
        HEADER as u64 + samples * u64::from(WIDTH)
    }

    /// The largest file that a message can become.
    pub fn most_bytes() -> u64 {
        HEADER as u64 + u64::from(longest()) * u64::from(WIDTH)
    }
}

/// In samples.
fn longest() -> u32 {
    LONGEST_MESSAGE.as_secs() as u32 * CLOCK
}

/// The beginning of a WAV file with one voice, 16 bit and 8 kHz, for so many bytes of sound.
pub fn header(sound: u32) -> [u8; HEADER] {
    let mut header = [0; HEADER];
    let numbers = [
        *b"RIFF",
        (sound.saturating_add(HEADER as u32 - 8)).to_le_bytes(),
        *b"WAVE",
        *b"fmt ",
        16_u32.to_le_bytes(),
        // Plain samples, and one voice.
        [1, 0, 1, 0],
        CLOCK.to_le_bytes(),
        (CLOCK * WIDTH).to_le_bytes(),
        // Bytes and bits of a sample.
        [2, 0, 16, 0],
        *b"data",
        sound.to_le_bytes(),
    ];
    for (place, number) in header.chunks_exact_mut(4).zip(numbers) {
        place.copy_from_slice(&number);
    }
    header
}

/// Table 1 of G.711, read from right to left. The samples there have 13 bits.
fn linear(byte: u8) -> i16 {
    let byte = byte ^ 0x55;
    let segment = (byte >> 4) & 0x07;
    // In the middle of its step.
    let step = i16::from(byte & 0x0f) * 2 + 1;
    let size = match segment {
        0 => step,
        _ => (step + 32) << (segment - 1),
    };
    let sample = size << 3;
    match byte & 0x80 {
        0 => -sample,
        _ => sample,
    }
}

#[cfg(test)]
mod tests;
