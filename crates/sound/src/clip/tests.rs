use types::limits::{SENTENCE_HEARD_AFTER, SOUND_CHECK_LENGTH};

use super::*;

const SECOND: usize = 8000;

/// The tone in Table 5 of G.711, with which each device can be compared: 1,000 Hz.
#[test]
fn the_test_tone_of_g711_has_these_bytes() {
    let a_law = [0x34, 0x21, 0x21, 0x34, 0xb4, 0xa1, 0xa1, 0xb4];
    // It is 3.14 dB below the loudest tone that there can be.
    let sample = |n: i32| {
        let wave = (TAU * (f64::from(n) + 0.5) / 8.0).sin();
        to_a_law((-2854.0 * wave) as i32)
    };
    assert_eq!([0, 1, 2, 3, 4, 5, 6, 7].map(sample), a_law);
}

#[test]
fn what_is_louder_stays_louder() {
    // Every second bit is turned around.
    let mut louder: Vec<u8> = (0..4096).map(|sample| to_a_law(sample) ^ 0x55).collect();
    assert!(louder.is_sorted());
    louder.dedup();
    assert_eq!(louder, (0x80..=0xff).collect::<Vec<u8>>());
    assert_eq!((to_a_law(0), to_a_law(-1)), (SILENCE, SILENCE ^ 0x80));
    assert_eq!(to_a_law(i32::MAX), to_a_law(4095));
}

/// How often the sound goes through zero.
fn turns(sound: &[u8]) -> usize {
    let is_turn = |pair: &&[u8]| (pair[0] ^ pair[1]) & 0x80 != 0;
    sound.windows(2).filter(is_turn).count()
}

#[test]
fn the_sentence_is_as_long_as_the_limits_say() {
    let (sound, pause) = recording(Clip::NoEmergency).unwrap();
    assert_eq!((sound.len(), pause), (8 * SECOND, 2 * SECOND));
    let whole = first_silence() + sound.len() + pause;
    assert_eq!(whole, bytes(SENTENCE_HEARD_AFTER));
    for (note, sound) in NOTES.iter().zip(sound.chunks(SECOND)) {
        let expected = 2 * *note as usize;
        assert!(turns(sound).abs_diff(expected) <= 2, "{note}");
    }
}

#[test]
fn a_ringing_tone_has_its_rhythm() {
    let (sound, pause) = recording(Clip::Ringing).unwrap();
    assert_eq!((sound.len(), pause), (3 * SECOND, 0));
    // Each 20 ms of it, so that no part can be shorter or longer.
    let sounds = |part: &[u8]| part.iter().any(|byte| *byte != SILENCE);
    let parts: Vec<bool> = sound.chunks(160).map(sounds).collect();
    let expected = [(true, 20), (false, 10), (true, 20), (false, 100)];
    let expected = expected.map(|(sounds, times)| vec![sounds; times]);
    assert_eq!(parts, expected.concat());
    // The two that are the strongest in it, of all that end with a whole wave.
    let mut tones: Vec<u32> = (300..600).step_by(50).collect();
    tones.sort_by(|a, b| strength(&sound[..3200], *b).total_cmp(&strength(&sound[..3200], *a)));
    tones.truncate(2);
    tones.sort();
    assert_eq!(tones, [400, 450]);
}

#[test]
fn the_tone_of_the_sound_check_is_no_other_one() {
    let (sound, pause) = recording(Clip::Check).unwrap();
    assert_eq!((sound.len(), pause), (bytes(SOUND_CHECK_LENGTH), 0));
    for second in sound.chunks(SECOND) {
        assert!(turns(second).abs_diff(2 * 440) <= 2);
    }
    // Nothing else that a phone can hear from us begins like it.
    for other in [Clip::NoEmergency, Clip::Ringing, Clip::Tone, Clip::Hold] {
        let (other, _) = recording(other).unwrap();
        assert_ne!(other.get(..800), sound.get(..800));
    }
}

/// How much of a tone is in this sound, by its signs alone.
fn strength(sound: &[u8], tone: u32) -> f64 {
    let (mut x, mut y) = (0.0, 0.0);
    for (n, byte) in (0..).zip(sound) {
        let angle = TAU * f64::from(tone * n) / 8000.0;
        let sign = if byte & 0x80 == 0 { -1.0 } else { 1.0 };
        x += sign * angle.cos();
        y += sign * angle.sin();
    }
    f64::hypot(x, y)
}
