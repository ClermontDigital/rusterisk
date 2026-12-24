use types::limits::SENTENCE_HEARD_AFTER;

use super::*;

const SECOND: usize = 8000;

/// The tone in Tables 5 and 6 of G.711, with which each device can be compared: 1,000 Hz.
#[test]
fn the_test_tone_of_g711_is_the_same_in_both_laws() {
    let a_law = [0x34, 0x21, 0x21, 0x34, 0xb4, 0xa1, 0xa1, 0xb4];
    let u_law = [0x1e, 0x0b, 0x0b, 0x1e, 0x9e, 0x8b, 0x8b, 0x9e];
    // It is 3.14 dB below the loudest tone that there can be.
    let sample = |n: i32| {
        let wave = (TAU * (f64::from(n) + 0.5) / 8.0).sin();
        to_a_law((-2854.0 * wave) as i32)
    };
    assert_eq!([0, 1, 2, 3, 4, 5, 6, 7].map(sample), a_law);
    let convert = |codec| converter(codec).unwrap();
    assert_eq!(a_law.map(convert(Codec::Pcmu)), u_law);
    assert_eq!(a_law.map(convert(Codec::Pcma)), a_law);
    assert!(converter(Codec::Digits).is_none());
}

#[test]
fn what_is_louder_stays_louder() {
    // In A-law every second bit is turned around, and in the other one all of them.
    let louder: Vec<u8> = (0..128).map(|n| !to_u_law((n | 0x80) ^ 0x55)).collect();
    assert!(louder.is_sorted());
    assert_eq!((louder[0], louder[7], louder[8]), (1, 15, 16));
    assert_eq!(louder[127], 127);
    for byte in 0..=u8::MAX {
        assert_eq!(to_u_law(byte ^ 0x80), to_u_law(byte) ^ 0x80);
    }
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
