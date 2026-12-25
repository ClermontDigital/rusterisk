//! What we play to a phone ourselves.

use types::limits::{SENTENCE_LENGTH, SENTENCE_PAUSE, SILENCE_BEFORE_SENTENCE};

use super::*;
use crate::clip::{bytes, recording};

const SECOND: Duration = Duration::from_secs(1);
const READY: SoundEvent = SoundEvent::Ready { leg: A };
const PLAYED: SoundEvent = SoundEvent::Played { leg: A };
/// In A-law, and the same for the other one.
const SILENCE: u8 = 0xd5;

fn play(clips: &[Clip], repeat: bool) -> SoundOrder {
    let clips = clips.to_vec();
    SoundOrder::Play {
        leg: A,
        clips,
        repeat,
    }
}

fn sentence() -> SoundOrder {
    play(&[Clip::NoEmergency], true)
}

/// The same in another codec.
fn heard_in(codec: Codec, mut sound: Vec<u8>) -> Vec<u8> {
    let converter = Converter::new(Codec::Pcma, codec).unwrap();
    converter.convert(&mut sound);
    sound
}

fn silence(time: Duration) -> Vec<u8> {
    vec![SILENCE; bytes(time)]
}

/// The clip and what comes after it.
fn whole(clip: Clip) -> Vec<u8> {
    let (sound, pause) = recording(clip).unwrap();
    [sound, &vec![SILENCE; pause]].concat()
}

/// All the sound in these packets, which have to follow each other without a gap.
pub(super) fn in_a_row(heard: &[Heard]) -> Vec<u8> {
    for pair in heard.windows(2) {
        let (old, new) = (&pair[0], &pair[1]);
        let expected = Heard {
            marker: false,
            sequence: old.sequence.wrapping_add(1),
            timestamp: old.timestamp.wrapping_add(old.sound.len() as u32),
            sound: new.sound.clone(),
            ..old.clone()
        };
        assert_eq!(*new, expected);
    }
    heard.iter().flat_map(|it| it.sound.clone()).collect()
}

/// One phone that has called us, and that has our answer.
fn caller(formats: &str, more: &str) -> Bench {
    let mut bench = Bench::new([10000]);
    bench.open(A, A_IP);
    bench.take_offer(A, &(sdp(A_IP, 5004, formats) + more));
    bench.ours(A, THEIRS, None);
    bench
}

#[test]
fn a_phone_hears_the_sentence_again_and_again() {
    let once = whole(Clip::NoEmergency);
    let expected = [silence(SILENCE_BEFORE_SENTENCE), once.clone(), once].concat();
    for (formats, more, codec, number, length) in [
        ("8 101", "", Codec::Pcma, 8, 160),
        ("0", "", Codec::Pcmu, 0, 160),
        // The first one that it names, and as much in a packet as it wants.
        ("0 8", "a=ptime:30\r\n", Codec::Pcmu, 0, 240),
        ("101 8 0", "a=ptime:10\r\n", Codec::Pcma, 8, 80),
    ] {
        let mut bench = caller(formats, more);
        assert_eq!(bench.order(sentence()), [READY]);
        // It does not wait for anything.
        assert_eq!(bench.sound.next_due(), Some(bench.now));
        let time = SILENCE_BEFORE_SENTENCE + (SENTENCE_LENGTH + SENTENCE_PAUSE) * 2;
        let heard = bench.listen(time);
        let first = &heard[0];
        assert!(first.marker);
        assert_eq!((first.port, first.to.as_str()), (10000, A_AT));
        assert_eq!((first.number, first.sound.len()), (number, length));
        let sound = in_a_row(&heard);
        let expected = heard_in(codec, expected.clone());
        // The last packet can be longer than what is left.
        assert!(sound.starts_with(&expected), "{formats}");
        assert!(sound.len() < expected.len() + length, "{formats}");
        assert_eq!(bench.out.events, []);
    }
}

/// While a line rings, the caller hears a ringing tone in between.
#[test]
fn after_another_clip_the_sentence_begins_at_its_first_word() {
    let mut bench = caller("8", "");
    let mut heard = Vec::new();
    // Each change comes between two packets.
    for (order, time) in [
        (sentence(), SECOND * 3 + PACKET / 2),
        (play(&[Clip::Ringing], true), SECOND * 4),
        (sentence(), SECOND * 5),
    ] {
        let due = bench.sound.next_due();
        assert_eq!(bench.order(order), [READY]);
        // The first packet of the new clip comes when the next one of the old clip would have come.
        if !heard.is_empty() {
            assert_eq!(bench.sound.next_due(), due);
        }
        heard.extend(bench.listen(time));
    }
    let sound = in_a_row(&heard);
    let (first, sound) = sound.split_at(bytes(SECOND * 3 + PACKET));
    let (second, third) = sound.split_at(bytes(SECOND * 4));
    let (sentence, tone) = (whole(Clip::NoEmergency), whole(Clip::Ringing));
    let begins = [silence(SILENCE_BEFORE_SENTENCE), sentence.clone()].concat();
    assert!(begins.starts_with(first));
    assert!([tone.clone(), tone].concat().starts_with(second));
    assert!(!third.is_empty() && sentence.starts_with(third));
}

#[test]
fn a_clip_waits_until_both_have_agreed() {
    let mut bench = Bench::new([10000]);
    bench.open(A, A_IP);
    assert_eq!(bench.order(sentence()), []);
    bench.take_offer(A, &sdp(A_IP, 5004, "8"));
    assert_eq!(bench.listen(SECOND), []);
    let events = bench.order(make(A, THEIRS, None));
    assert!(matches!(&events[..], [SoundEvent::Ours { .. }, it] if *it == READY));
    let sound = in_a_row(&bench.listen(SECOND));
    let expected = whole(Clip::NoEmergency);
    assert_eq!(sound[..4000], silence(SILENCE_BEFORE_SENTENCE));
    assert_eq!(sound[4000..], expected[..4000]);

    // What the phone agrees to later does not begin with it again.
    assert_eq!(
        bench.order(take_offer(A, their(1), &sdp(A_IP, 5004, "0"))),
        []
    );
    bench.ours(A, their(1), None);
    let heard = bench.listen(PACKET);
    let next = heard_in(Codec::Pcmu, expected[4000..4160].to_vec());
    assert_eq!((heard[0].number, &heard[0].sound), (0, &next));
}

#[test]
fn a_clip_waits_again_if_what_was_agreed_is_taken_back() {
    let withdraw = SoundOrder::Withdraw { leg: A, id: THEIRS };
    let clip = play(&[Clip::NoEmergency], false);
    // It is new, or the phone has heard a second of it.
    for (first, second, over) in [(&withdraw, &clip, 0), (&clip, &withdraw, 8000)] {
        let mut bench = Bench::new([10000, 10002]);
        bench.call("8", "8");
        assert_eq!(bench.order(play(&[Clip::Ringing], false)), [READY]);
        assert_eq!(bench.listen(SECOND).len(), 50);
        let mut told = bench.order(first.clone());
        assert_eq!(bench.listen(SECOND).len() * 160, over);
        told.extend(bench.order(second.clone()));
        assert_eq!(told, vec![READY; over / 8000]);
        assert_eq!(bench.listen(SECOND * 20), []);
        assert_eq!(bench.out.events, []);

        let offer = take_offer(A, their(1), &sdp(A_IP, 5004, "8"));
        assert_eq!(bench.order(offer), []);
        let events = bench.order(make(A, their(1), Some(B)));
        assert!(matches!(&events[..], [SoundEvent::Ours { .. }, it] if *it == READY));
        let sound = in_a_row(&bench.listen(SECOND));
        assert_eq!(sound, whole(Clip::NoEmergency)[over..][..8000]);
    }
}

#[test]
fn without_repeat_it_is_told_when_all_of_it_was_played() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8", "8");
    bench.hear_each_other(5004, 6000);
    let clips = [Clip::Ringing, Clip::NoEmergency];
    assert_eq!(bench.order(play(&clips, false)), [READY]);
    let expected = clips.map(whole).concat();
    let heard = bench.listen(SECOND * 13);
    // It has heard the other phone, so there is no silence at the beginning.
    assert_eq!(in_a_row(&heard), expected);
    assert_eq!(bench.out.events, []);
    // When the last packet is over.
    assert_eq!(bench.listen(PACKET), []);
    assert_eq!(std::mem::take(&mut bench.out.events), [PLAYED]);
    assert_eq!(bench.listen(SECOND), []);
    bench.hear_each_other(5004, 6000);
}

#[test]
fn whoever_hears_a_clip_does_not_hear_the_other_phone() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8", "8");
    let from_b = |bench: &mut Bench, n: u16| {
        let packet = rtp(8, n, u32::from(n) * 160, 1, &[1; 160]);
        bench.packet(10002, B_AT, &packet)
    };
    let mut n = 0;
    for end in [
        SoundOrder::Silence { leg: A },
        SoundOrder::Join { a: A, b: B },
        SoundOrder::Join { a: B, b: A },
    ] {
        n += 1;
        let before = Heard::read(&from_b(&mut bench, n)[0]);
        assert_eq!(bench.order(play(&[Clip::Ringing], true)), [READY]);
        n += 1;
        assert_eq!(from_b(&mut bench, n), []);
        let heard = bench.listen(SECOND);
        assert_eq!(heard.len(), 50);
        assert_eq!(heard[0].sequence, before.sequence.wrapping_add(1));
        assert!(heard[0].marker);
        in_a_row(&heard);
        // The other one hears this phone all the time.
        let packet = rtp(8, n, u32::from(n) * 160, 1, &[1; 160]);
        assert_eq!(bench.heard(10000, A_AT, &packet).to, B_AT);

        assert_eq!(bench.order(end), []);
        n += 1;
        let after = Heard::read(&from_b(&mut bench, n)[0]);
        assert_eq!(after.sequence, heard[49].sequence.wrapping_add(1));
        assert_eq!(after.source, heard[49].source);
        assert!(after.marker);
        assert_eq!(bench.listen(SECOND), []);
    }
}

#[test]
fn on_hold_a_phone_hears_nothing_and_the_clip_goes_on() {
    let mut bench = caller("8", "");
    assert_eq!(bench.order(play(&[Clip::Ringing], true)), [READY]);
    let first = bench.listen(SECOND);
    let hold = sdp(A_IP, 5004, "8") + "a=sendonly\r\n";
    let back = sdp(A_IP, 5004, "8");
    let round = |bench: &mut Bench, n, sdp: &str| {
        assert_eq!(bench.order(take_offer(A, their(n), sdp)), []);
        bench.ours(A, their(n), None);
    };
    round(&mut bench, 1, &hold);
    assert_eq!(bench.listen(SECOND), []);
    round(&mut bench, 2, &back);
    let second = bench.listen(SECOND);
    let expected = [silence(SILENCE_BEFORE_SENTENCE), whole(Clip::Ringing)].concat();
    assert_eq!(in_a_row(&first), expected[..8000]);
    assert_eq!(in_a_row(&second), expected[16000..24000]);
    // The phone sees that there was a pause, and no packet is missing.
    let (last, next) = (&first[49], &second[0]);
    assert_eq!(next.sequence, last.sequence.wrapping_add(1));
    let passed = next.timestamp.wrapping_sub(last.timestamp);
    assert_eq!(passed, 8000 + 160);
}

#[test]
fn after_a_delay_a_clip_goes_on_where_it_was() {
    let mut bench = caller("8", "");
    let mut expected = silence(SILENCE_BEFORE_SENTENCE);
    expected.extend(whole(Clip::NoEmergency));
    bench.order(sentence());
    bench.listen(SECOND);
    let late = |bench: &mut Bench, time: Duration| {
        bench.now += time;
        let now = bench.now();
        bench.sound.due(now, &mut bench.out);
        let packets = std::mem::take(&mut bench.out.packets);
        let sound = packets.iter().filter(|(port, ..)| port % 2 == 0);
        sound.map(Heard::read).collect::<Vec<_>>()
    };
    // A short one is made up for.
    let heard = late(&mut bench, PACKET * 4);
    assert_eq!(in_a_row(&heard), expected[8000..8800]);
    // After a long one, all that is missing would come at once.
    let heard = late(&mut bench, SECOND);
    assert_eq!(in_a_row(&heard), expected[8800..8960]);
    bench.now += PACKET;
    assert_eq!(in_a_row(&bench.listen(PACKET)), expected[8960..9120]);
}
