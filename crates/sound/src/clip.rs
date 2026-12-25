//! Sounds that are part of the program, and how far a phone has heard them.
//!
//! They are kept in A-law, which most phones here use. For the others each byte is converted as
//! ITU-T G.711 says.

use std::{f64::consts::TAU, sync::LazyLock, time::Duration};

use types::{
    Clip,
    limits::{SENTENCE_LENGTH, SENTENCE_PAUSE, SILENCE_BEFORE_SENTENCE},
};

use crate::{
    rtp::{CLOCK, ticks},
    sdp::Codec,
};

/// The smallest sample above zero.
const SILENCE: u8 = 0xd5;

/// The peak of a tone, about 10 dB below the usual test tone. The loudest sample is 4,095.
const LOUDNESS: f64 = 900.0;

/// Until somebody has read the sentence, it is these notes in Hz, all of the same length. Each is
/// another one, so that a test can hear where it is.
const NOTES: [f64; 8] = [500.0, 600.0, 700.0, 800.0, 900.0, 1000.0, 1100.0, 1200.0];

/// Whether a person has read it. In a call for help, notes would tell nobody what to do.
const IS_READ: bool = false;

// Set by whoever builds a release, so that no office gets a program without the sentence.
const _: () = assert!(
    IS_READ || option_env!("RUSTERISK_RELEASE").is_none(),
    "a release needs the sentence for 000, read by a person"
);

/// What a caller in Australia hears while a phone rings: these two in Hz at once, and for how many
/// milliseconds there is sound or none.
const RINGING_TONE: [f64; 2] = [400.0, 450.0];
const RINGING_RHYTHM: [(bool, u64); 4] = [(true, 400), (false, 200), (true, 400), (false, 2000)];

static SENTENCE: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let length = SENTENCE_LENGTH / NOTES.len() as u32;
    let notes = NOTES.iter().map(|note| tone(&[*note], length));
    notes.collect::<Vec<_>>().concat()
});

static RINGING: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let parts = RINGING_RHYTHM.iter().map(|(sounds, length)| {
        let tones: &[f64] = if *sounds { &RINGING_TONE } else { &[] };
        tone(tones, Duration::from_millis(*length))
    });
    parts.collect::<Vec<_>>().concat()
});

/// Makes them, so that the first call to emergency services does not wait for that.
pub fn prepare() {
    LazyLock::force(&SENTENCE);
    LazyLock::force(&RINGING);
}

/// How many bytes of G.711 are heard in this time.
pub fn bytes(time: Duration) -> usize {
    ticks(time) as usize
}

fn tone(frequencies: &[f64], length: Duration) -> Vec<u8> {
    let sample = |n: u32| {
        let at = f64::from(n) / CLOCK as f64;
        let waves = frequencies.iter().map(|it| (TAU * it * at).sin());
        let share = LOUDNESS / frequencies.len().max(1) as f64;
        to_a_law((share * waves.sum::<f64>()) as i32)
    };
    (0..ticks(length)).map(sample).collect()
}

/// The sound of a clip, and how many bytes of silence come after it. `None` for those that do not
/// exist yet.
pub fn recording(clip: Clip) -> Option<(&'static [u8], usize)> {
    match clip {
        Clip::NoEmergency => Some((SENTENCE.as_slice(), bytes(SENTENCE_PAUSE))),
        Clip::Ringing => Some((RINGING.as_slice(), 0)),
        Clip::Hold | Clip::LimitReached | Clip::Closed | Clip::NotInUse | Clip::Check => None,
    }
}

/// What a phone hears before anything else. It needs a moment until it plays what comes.
pub fn first_silence() -> usize {
    bytes(SILENCE_BEFORE_SENTENCE)
}

/// One clip after the other, and how far they have been heard.
#[derive(Debug)]
pub struct Playing {
    recordings: Vec<(&'static [u8], usize)>,
    repeat: bool,
    /// Which of them it is, and how many bytes of it are over.
    which: usize,
    position: usize,
}

impl Playing {
    /// `None` if there is none, or one that does not exist yet.
    pub fn new(clips: &[Clip], repeat: bool) -> Option<Self> {
        let recordings = clips.iter().map(|clip| recording(*clip));
        let recordings: Vec<_> = recordings.collect::<Option<_>>()?;
        (!recordings.is_empty()).then_some(Self {
            recordings,
            repeat,
            which: 0,
            position: 0,
        })
    }

    /// So many bytes, with silence in front of the first word if some is left. `None` when it is
    /// over.
    pub fn sound(&mut self, bytes: usize, silence: &mut usize) -> Option<Vec<u8>> {
        self.recordings.get(self.which)?;
        let sound = (0..bytes).map(|_| {
            if let Some(left) = silence.checked_sub(1) {
                *silence = left;
                return SILENCE;
            }
            self.byte().unwrap_or(SILENCE)
        });
        Some(sound.collect())
    }

    fn byte(&mut self) -> Option<u8> {
        let (sound, pause) = self.recordings.get(self.which)?;
        let byte = sound.get(self.position).copied();
        self.position += 1;
        if self.position >= sound.len() + pause {
            self.position = 0;
            self.which += 1;
            if self.repeat && self.which == self.recordings.len() {
                self.which = 0;
            }
        }
        byte
    }
}

/// Turns a byte of A-law into what a codec wants.
pub type Convert = fn(u8) -> u8;

/// `None` if no clip can be heard in this codec.
pub fn converter(codec: Codec) -> Option<Convert> {
    match codec {
        Codec::Pcma => Some(|byte| byte),
        Codec::Pcmu => Some(to_u_law),
        Codec::Digits => None,
    }
}

/// Table 1 of G.711.
fn to_a_law(sample: i32) -> u8 {
    let size = sample.unsigned_abs().min(0x0fff);
    // The place of the highest bit, and the four bits behind it.
    let segment = (size >> 4).checked_ilog2().unwrap_or(0);
    let step = size >> segment.max(1) & 0x0f;
    let sign = if sample < 0 { 0 } else { 0x80 };
    (sign | segment << 4 | step) as u8 ^ 0x55
}

/// Table 4 of G.711. The steps of µ-law are half as large, and it counts from 33.
fn to_u_law(byte: u8) -> u8 {
    let bits = u32::from(byte ^ 0x55);
    let (segment, step) = (bits >> 4 & 0x07, bits & 0x0f);
    let size = match segment {
        0 => 2 * step + 1,
        _ => (2 * step + 33) << (segment - 1),
    };
    let size = 2 * size + 33;
    let segment = size.ilog2() - 5;
    let step = size >> (segment + 1) & 0x0f;
    let sign = if bits & 0x80 == 0 { 0x80 } else { 0 };
    !((sign | segment << 4 | step) as u8)
}

#[cfg(test)]
mod tests;
