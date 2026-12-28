use types::{
    Maker, Repeatable,
    limits::{NEW_MESSAGES, SMALL_MAILBOX_BYTES},
};

use super::*;
use crate::files::made_up::MadeUp;

const LANE: Lane = Lane::Ordinary;
/// 20 ms, and what is in them.
const PACKET: u32 = 160;
const VOICE: u8 = 0x2a;

fn leg(lane: Lane, n: u64) -> LegId {
    let maker = Maker::Signalling;
    LegId { maker, lane, n }
}

fn extension(n: u64) -> ExtensionId {
    ExtensionId::generate(&mut Repeatable::new(n))
}

fn at(seconds: u64) -> Now {
    Now {
        since_start: Duration::from_secs(seconds),
        wall: "2026-12-24T09:31:00Z".parse::<Timestamp>().unwrap() + Duration::from_secs(seconds),
    }
}

/// Each caller has another number.
fn speaker(n: u64) -> Speaker {
    Speaker {
        leg: leg(LANE, n),
        record: RecordId::generate(&mut Repeatable::new(n)),
        extension: extension(1),
        number: Some(format!("+614915701{n:02}").into()),
        device: None,
    }
}

fn open(files: &MadeUp, seed: u64) -> Mailboxes<MadeUp> {
    let random = Box::new(Repeatable::new(seed));
    Mailboxes::open(files.clone(), 2_000_000_000, random, at(0)).unwrap()
}

/// Says something for so long, and has it written down once a second.
fn speak(mailboxes: &mut Mailboxes<MadeUp>, n: u64, seconds: u32) -> Vec<LegId> {
    let mut stuck = Vec::new();
    for packet in 0..seconds * 50 {
        mailboxes.says(leg(LANE, n), packet * PACKET, &[VOICE; PACKET as usize]);
        if packet % 50 == 49 {
            stuck.extend(mailboxes.write());
        }
    }
    stuck
}

/// The whole way of one.
fn leave(mailboxes: &mut Mailboxes<MadeUp>, n: u64, seconds: u32) -> Option<Left> {
    mailboxes.begin(at(n), speaker(n)).unwrap();
    speak(mailboxes, n, seconds);
    mailboxes.end(at(n), leg(LANE, n))
}

fn count(files: &MadeUp, kind: &str) -> usize {
    let all = files.all();
    all.iter().filter(|path| path.ends_with(kind)).count()
}

/// Nothing is there but whole messages. Gives how many.
fn messages(files: &MadeUp) -> usize {
    let folders = files
        .all()
        .iter()
        .filter(|path| !path.contains('/'))
        .count();
    let whole = count(files, ".json");
    assert_eq!(files.all().len(), folders + 2 * whole, "{:?}", files.all());
    for name in files.all().iter().filter(|path| path.ends_with(".json")) {
        let text = files.read(name, LARGEST_SHEET).unwrap().unwrap();
        let sheet = Sheet::read(&text).unwrap();
        let wav = name.replace(".json", ".wav");
        let bytes = files.read(&wav, usize::MAX).unwrap().unwrap();
        // A disk that takes no more can have taken half a sample, and nobody plays that.
        let sound = (bytes.len() - HEADER) & !1;
        assert_eq!(bytes[..HEADER], header(sound as u32));
        assert!(bytes[HEADER..].iter().any(|byte| *byte != 0));
        let seconds = (sound as u64 + BYTES_PER_SECOND / 2) / BYTES_PER_SECOND;
        assert_eq!(seconds, u64::from(sheet.seconds));
    }
    whole
}

#[test]
fn a_message_is_a_recording_and_a_sheet() {
    let files = MadeUp::default();
    let mut mailboxes = open(&files, 1);
    let device = DeviceId::parse("d3f9c2a81b7e4d605").unwrap();
    let speaker = Speaker {
        number: Some("101".into()),
        device: Some(device.clone()),
        ..speaker(5)
    };
    mailboxes.begin(at(5), speaker.clone()).unwrap();
    assert!(!mailboxes.is_idle());
    assert_eq!(count(&files, ".part"), 1);
    assert_eq!(speak(&mut mailboxes, 5, 3), []);
    // Most of it is on the disk already.
    assert!(files.used() > 2 * BYTES_PER_SECOND as usize);
    let left = mailboxes.end(at(9), speaker.leg).unwrap();
    let Left {
        record,
        extension: of,
        message,
        seconds,
    } = left;
    assert_eq!((record, of, seconds), (speaker.record, extension(1), 3));
    assert!(mailboxes.is_idle());

    let folder = extension(1).to_string();
    let [json, wav] = [JSON, WAV].map(|kind| path(extension(1), message, kind));
    assert_eq!(files.all(), [folder, json.clone(), wav.clone()]);
    let sound = files.read(&wav, usize::MAX).unwrap().unwrap();
    assert_eq!(sound.len(), HEADER + 3 * BYTES_PER_SECOND as usize);
    assert_eq!(sound[..HEADER], header(3 * BYTES_PER_SECOND as u32));
    let text = files.read(&json, LARGEST_SHEET).unwrap().unwrap();
    let sheet = Sheet {
        left_at: at(5).wall,
        seconds: 3,
        number: Some("101".into()),
        device: Some(device),
        heard: false,
    };
    assert_eq!(Sheet::read(&text), Some(sheet));
    // Once is enough.
    assert_eq!(mailboxes.end(at(9), speaker.leg), None);
}

#[test]
fn whoever_says_nothing_leaves_nothing() {
    let files = MadeUp::default();
    let mut mailboxes = open(&files, 1);
    assert_eq!(leave(&mut mailboxes, 1, 0), None);
    assert_eq!(leave(&mut mailboxes, 2, 1), None);
    assert_eq!(messages(&files), 0);
    assert!(leave(&mut mailboxes, 3, 2).is_some());
    assert_eq!(messages(&files), 1);
    // Nobody who has not begun can say anything.
    mailboxes.says(leg(LANE, 9), 0, &[VOICE]);
    assert_eq!((mailboxes.write(), mailboxes.is_idle()), (Vec::new(), true));
}

/// The power fails before each step in turn, many times each.
#[test]
fn a_power_cut_leaves_whole_messages() {
    let mut random = Repeatable::new(1);
    let files = MadeUp::default();
    leave(&mut open(&files, 1), 1, 2).unwrap();
    let steps = files.steps();
    let (mut had_it, mut had_none) = (0, 0);
    for step in 0..=steps {
        for _ in 0..20 {
            let files = MadeUp::default();
            files.fail(step..usize::MAX);
            let mut mailboxes = open(&files, 1);
            let begins = mailboxes.begin(at(1), speaker(1)).is_ok();
            speak(&mut mailboxes, 1, 2);
            let left = mailboxes.end(at(1), leg(LANE, 1));
            assert!(begins || left.is_none());

            let files = files.power_cut(&mut random);
            let mut mailboxes = open(&files, 2);
            let found = messages(&files);
            match found {
                0 => had_none += 1,
                _ => had_it += 1,
            }
            assert!(
                left.is_none() || found == 1,
                "it was there before step {step}"
            );
            // Whatever is left, the next one goes well.
            leave(&mut mailboxes, 2, 2).unwrap();
            assert_eq!(messages(&files), found + 1);
        }
    }
    assert!(had_it > 10 && had_none > 100, "{had_it} {had_none}");
}

#[test]
fn a_step_that_fails_leaves_a_whole_message_or_none() {
    let files = MadeUp::default();
    leave(&mut open(&files, 1), 1, 2).unwrap();
    for step in 0..files.steps() {
        let files = MadeUp::default();
        files.fail(step..step + 1);
        let mut mailboxes = open(&files, 1);
        let begins = mailboxes.begin(at(1), speaker(1)).is_ok();
        speak(&mut mailboxes, 1, 2);
        let left = mailboxes.end(at(1), leg(LANE, 1));
        assert!(begins || left.is_none());
        assert_eq!(messages(&files), left.iter().count(), "step {step}");
        // It has kept no place.
        for n in 2..5 {
            leave(&mut mailboxes, n, 2).unwrap();
        }
    }
}

#[test]
fn what_the_disk_has_taken_is_kept() {
    let files = MadeUp::default();
    let mut mailboxes = open(&files, 1);
    mailboxes.begin(at(1), speaker(1)).unwrap();
    assert_eq!(speak(&mut mailboxes, 1, 4), []);
    files.limit(files.used() + 1001);
    // Said once, and then nobody tries it any more.
    assert_eq!(speak_on(&mut mailboxes, 4, 3), [leg(LANE, 1)]);
    files.limit(usize::MAX);
    assert_eq!(speak_on(&mut mailboxes, 7, 3), []);
    let left = mailboxes.end(at(10), leg(LANE, 1)).unwrap();
    assert_eq!(left.seconds, 4);
    assert_eq!(messages(&files), 1);
}

/// The first caller goes on after so many seconds.
fn speak_on(mailboxes: &mut Mailboxes<MadeUp>, from: u32, seconds: u32) -> Vec<LegId> {
    let mut stuck = Vec::new();
    for packet in from * 50..(from + seconds) * 50 {
        mailboxes.says(leg(LANE, 1), packet * PACKET, &[VOICE; PACKET as usize]);
        if packet % 50 == 49 {
            stuck.extend(mailboxes.write());
        }
    }
    stuck
}

#[test]
fn the_rules_count_what_was_there_before() {
    let files = MadeUp::default();
    let mut mailboxes = open(&files, 1);
    let new = NEW_MESSAGES as u64;
    let ids: Vec<_> = (0..new)
        .map(|n| leave(&mut mailboxes, n, 2).unwrap().message)
        .collect();
    let is_full = |mailboxes: &mut Mailboxes<MadeUp>| {
        let begun = mailboxes.begin(at(1), speaker(99));
        mailboxes.end(at(1), leg(LANE, 99));
        matches!(begun, Err(Why::Rule(No::MailboxFull)))
    };
    assert!(is_full(&mut mailboxes));
    // The same after a restart.
    let mut mailboxes = open(&files, 2);
    assert!(is_full(&mut mailboxes));
    let change = Change::Heard(extension(1), ids[0]);
    assert!(mailboxes.change(change).0.is_ok());
    assert!(!is_full(&mut mailboxes));
    assert!(!is_full(&mut open(&files, 3)));
    // One that is deleted makes room as well.
    leave(&mut mailboxes, new, 2).unwrap();
    assert!(is_full(&mut mailboxes));
    let change = Change::Delete(extension(1), ids[1]);
    assert!(mailboxes.change(change).0.is_ok());
    assert!(!is_full(&mut mailboxes));
}

/// A caller can send anything as their number.
#[test]
fn only_a_number_gets_into_the_sheet() {
    let files = MadeUp::default();
    let mut mailboxes = open(&files, 1);
    let speaker = Speaker {
        number: Some("\"Eve\" <sip:eve@other.example>".into()),
        ..speaker(1)
    };
    mailboxes.begin(at(1), speaker).unwrap();
    speak(&mut mailboxes, 1, 2);
    let message = mailboxes.end(at(1), leg(LANE, 1)).unwrap().message;
    let text = files.read(&path(extension(1), message, JSON), LARGEST_SHEET);
    assert_eq!(Sheet::read(&text.unwrap().unwrap()).unwrap().number, None);
}

/// When all messages together have what they may have, only a small mailbox takes more. What
/// counts is what was found on the disk, the sheets with it.
#[test]
fn a_mailbox_that_is_not_small_takes_no_more_when_all_is_used_up() {
    let files = MadeUp::default();
    let message = leave(&mut open(&files, 1), 1, 2).unwrap().message;
    let most = 1;
    let open = |seed| {
        let random = Box::new(Repeatable::new(seed));
        Mailboxes::open(files.clone(), most, random, at(0)).unwrap()
    };
    let other = Speaker {
        extension: extension(2),
        ..speaker(3)
    };
    let mut mailboxes = open(2);
    mailboxes.begin(at(2), speaker(2)).unwrap();
    mailboxes.begin(at(3), other.clone()).unwrap();

    // Its recording alone is as large as it can be with room for one more.
    let wav = path(extension(1), message, WAV);
    let has = files.read(&wav, usize::MAX).unwrap().unwrap().len() as u64;
    let more = SMALL_MAILBOX_BYTES - Recording::most_bytes() - has;
    files.append(&wav, &vec![0; more as usize]).unwrap();
    let mut mailboxes = open(3);
    let refused = mailboxes.begin(at(2), speaker(2));
    assert!(matches!(refused, Err(Why::Rule(No::DiskFull))));
    mailboxes.begin(at(3), other).unwrap();
}

#[test]
fn a_change_that_comes_again_does_nothing() {
    let files = MadeUp::default();
    let mut mailboxes = open(&files, 1);
    let first = leave(&mut mailboxes, 1, 2).unwrap().message;
    let second = leave(&mut mailboxes, 2, 2).unwrap().message;
    let heard = |message| {
        let text = files.read(&path(extension(1), message, JSON), LARGEST_SHEET);
        Sheet::read(&text.unwrap().unwrap()).unwrap().heard
    };
    for _ in 0..2 {
        let (done, speakers) = mailboxes.change(Change::Heard(extension(1), first));
        assert!(done.is_ok() && speakers.is_empty());
        assert_eq!([heard(first), heard(second)], [true, false]);
    }
    for _ in 0..2 {
        let (done, _) = mailboxes.change(Change::Delete(extension(1), first));
        assert!(done.is_ok());
        assert_eq!(messages(&files), 1);
    }
    // Of a message that is gone, and of one that has never been.
    for change in [
        Change::Heard(extension(1), first),
        Change::Heard(extension(2), first),
        Change::Delete(extension(2), first),
        Change::Erase(extension(2)),
    ] {
        assert!(mailboxes.change(change).0.is_ok(), "{change:?}");
        assert_eq!(messages(&files), 1);
    }
    for _ in 0..2 {
        assert!(mailboxes.change(Change::Erase(extension(1))).0.is_ok());
        assert_eq!(files.all(), Vec::<String>::new());
    }
}

/// The server hears that it is done only when a power cut does not undo it.
#[test]
fn a_change_is_on_the_disk_when_it_is_done() {
    let mut random = Repeatable::new(1);
    let begin = || {
        let files = MadeUp::default();
        let message = leave(&mut open(&files, 1), 1, 2).unwrap().message;
        (files, message)
    };
    let changes: [fn(MessageId) -> Change; 3] = [
        |message| Change::Heard(extension(1), message),
        |message| Change::Delete(extension(1), message),
        |_| Change::Erase(extension(1)),
    ];
    let is_done = |files: &MadeUp, change: Change| match change {
        Change::Heard(of, message) => {
            let text = files.read(&path(of, message, JSON), LARGEST_SHEET);
            Sheet::read(&text.unwrap().unwrap()).unwrap().heard
        }
        Change::Delete(..) => messages(files) == 0,
        Change::Erase(_) => files.all().is_empty(),
    };
    for change in changes {
        let mut steps = 0..;
        loop {
            let step = steps.next().unwrap();
            let (files, message) = begin();
            let change = change(message);
            files.fail(step..usize::MAX);
            let mut mailboxes = open(&files, 2);
            let (done, _) = mailboxes.change(change);
            for _ in 0..20 {
                let files = files.power_cut(&mut random);
                let mut mailboxes = open(&files, 3);
                messages(&files);
                assert!(
                    done.is_err() || is_done(&files, change),
                    "{change:?} {step}"
                );
                // The server asks until it is done.
                assert!(mailboxes.change(change).0.is_ok());
                assert!(is_done(&files, change), "{change:?} {step}");
            }
            if done.is_ok() {
                break;
            }
        }
    }
}

#[test]
fn whoever_speaks_to_an_extension_that_goes_speaks_to_nobody() {
    let files = MadeUp::default();
    let mut mailboxes = open(&files, 1);
    leave(&mut mailboxes, 1, 2).unwrap();
    mailboxes.begin(at(2), speaker(2)).unwrap();
    let other = Speaker {
        extension: extension(2),
        ..speaker(3)
    };
    mailboxes.begin(at(3), other).unwrap();
    speak(&mut mailboxes, 2, 2);
    speak(&mut mailboxes, 3, 2);
    let (done, speakers) = mailboxes.change(Change::Erase(extension(1)));
    assert!(done.is_ok());
    assert_eq!(speakers, [leg(LANE, 2)]);
    assert_eq!(mailboxes.speakers(), [leg(LANE, 3)]);
    speak(&mut mailboxes, 2, 2);
    assert_eq!(mailboxes.end(at(4), leg(LANE, 2)), None);
    assert!(mailboxes.end(at(4), leg(LANE, 3)).is_some());
    assert_eq!(messages(&files), 1);
    assert!(files.all()[0].starts_with(&extension(2).to_string()));
}

#[test]
fn what_is_not_ours_stays_where_it_is() {
    let files = MadeUp::default();
    let message = leave(&mut open(&files, 1), 1, 2).unwrap().message;
    let folder = extension(1).to_string();
    let other = MessageId::generate(&mut Repeatable::new(77));
    let strange = [
        format!("{folder}/{other}.json"),
        format!("{folder}/{other}.wav"),
        format!("{folder}/greeting.wav"),
        format!("{folder}/note"),
        "lost+found".into(),
    ];
    for name in &strange {
        files.create(name).unwrap();
        files.append(name, b"no sheet").unwrap();
    }
    let rests = [PART, NEW].map(|kind| path(extension(1), other, kind));
    for name in &rests {
        files.create(name).unwrap();
    }
    let mut mailboxes = open(&files, 2);
    for name in &strange {
        assert!(files.all().contains(name), "{name}");
    }
    assert!(!files.all().iter().any(|name| rests.contains(name)));
    // Nobody can say that it was heard, but it can be deleted.
    let change = Change::Heard(extension(1), other);
    assert!(mailboxes.change(change).0.is_err());
    for message in [message, other] {
        let change = Change::Delete(extension(1), message);
        assert!(mailboxes.change(change).0.is_ok());
    }
    assert_eq!((count(&files, ".json"), count(&files, ".wav")), (0, 1));
}

#[test]
fn nobody_leaves_one_in_a_call_for_help() {
    let files = MadeUp::default();
    let mut mailboxes = open(&files, 1);
    let for_help = Speaker {
        leg: leg(Lane::Emergency, 1),
        ..speaker(1)
    };
    assert!(mailboxes.begin(at(1), for_help).is_err());
    assert_eq!(files.all(), Vec::<String>::new());
    // Nor twice in the same one.
    mailboxes.begin(at(1), speaker(1)).unwrap();
    assert!(mailboxes.begin(at(1), speaker(1)).is_err());
    assert_eq!(mailboxes.speakers(), [leg(LANE, 1)]);
}

/// Or a mailbox with one such file would count a part of what it holds, and take more than it
/// may.
#[test]
fn a_message_that_cannot_be_read_hides_no_other() {
    let files = MadeUp::default();
    let mut mailboxes = open(&files, 1);
    for n in 1..=3 {
        leave(&mut mailboxes, n, 2).unwrap();
    }
    let all = mailboxes.boxes.bytes();
    let sheets = files
        .all()
        .into_iter()
        .filter(|path| path.ends_with(".json"));
    let sheets: Vec<String> = sheets.collect();
    assert_eq!(sheets.len(), 3);
    for sheet in &sheets {
        let whole = files.read(sheet, LARGEST_SHEET).unwrap().unwrap();
        // Longer than a sheet may be, which nobody reads.
        files.damage(sheet, |bytes| bytes.resize(LARGEST_SHEET + 1, b' '));
        let counted = open(&files, 2).boxes.bytes();
        assert!(all / 2 < counted && counted < all, "{counted} of {all}");
        files.damage(sheet, |bytes| *bytes = whole);
    }
    assert_eq!(open(&files, 2).boxes.bytes(), all);
    assert_eq!(messages(&files), 3);
}

#[test]
fn a_disk_that_takes_nothing_takes_no_message() {
    let files = MadeUp::default();
    let mut mailboxes = open(&files, 1);
    // There is hardly any room left on it.
    files.limit(1_000_000);
    let refused = mailboxes.begin(at(1), speaker(1));
    assert!(matches!(refused, Err(Why::Rule(No::DiskFull))));
    files.limit(usize::MAX);
    // It can only be read.
    files.fail(0..usize::MAX);
    for n in 1..=2 {
        let refused = mailboxes.begin(at(1), speaker(n));
        assert!(matches!(refused, Err(Why::Disk(_))));
    }
    files.fail(0..0);
    // Neither of the two has kept a place.
    leave(&mut mailboxes, 3, 2).unwrap();
    // It does not even say what is on it.
    files.hide_names();
    let random = Box::new(Repeatable::new(1));
    assert!(Mailboxes::open(files, 1, random, at(0)).is_err());
}
