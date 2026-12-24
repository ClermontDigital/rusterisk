//! What comes through the socket between the engine and the server. A letter at the beginning says
//! what the rest of the input is.

#![no_main]

use std::fmt::Debug;

use libfuzzer_sys::fuzz_target;
use link::{
    DeskPhones, Event, FrameError, KeptSite, Message, Order, Reader, Unreadable, check, write,
};
use types::FileSum;

fuzz_target!(|input: &[u8]| {
    let Some((kind, rest)) = input.split_first() else {
        return;
    };
    match kind {
        b'o' => drop(one::<Order>(rest)),
        b'e' => drop(one::<Event>(rest)),
        b's' => site(rest),
        // Any bytes, and how many of them come at a time.
        size => {
            stream::<Order>(rest, *size);
            stream::<Event>(rest, *size);
        }
    }
});

/// Everything that comes out, and the length that nobody may send, if there is one.
type Read<M> = (Vec<Result<M, Unreadable>>, Option<usize>);

fn read<M: Message>(bytes: &[u8], size: usize) -> Read<M> {
    let (mut reader, mut found) = (Reader::new(), Vec::new());
    for piece in bytes.chunks(size) {
        reader.add(piece);
        loop {
            match reader.next() {
                Ok(Some(message)) => found.push(message),
                Ok(None) => break,
                Err(FrameError::Length(length)) => return (found, Some(length)),
                Err(FrameError::Write(why)) => panic!("nothing was written: {why}"),
            }
        }
    }
    (found, None)
}

/// It does not matter how the bytes were cut on the way.
fn stream<M: Message + Clone + Debug + PartialEq>(bytes: &[u8], size: u8) {
    let at_once = read::<M>(bytes, usize::MAX);
    assert_eq!(at_once, read(bytes, usize::from(size).max(1)));
    at_once.0.iter().flatten().for_each(again);
}

/// The rest of the input as one whole message.
fn one<M: Message + Clone + Debug + PartialEq>(json: &[u8]) -> Option<M> {
    let length = u32::try_from(json.len()).ok()?;
    let bytes = [&length.to_be_bytes(), json].concat();
    let (found, too_long) = read::<M>(&bytes, usize::MAX);
    assert_eq!(found.len() + usize::from(too_long.is_some()), 1);
    let message = found.into_iter().flatten().next()?;
    again(&message);
    Some(message)
}

/// What was read can be written, and says the same then.
fn again<M: Message + Clone + Debug + PartialEq>(message: &M) {
    match write(message) {
        Ok(bytes) => {
            let expected: Read<M> = (vec![Ok(message.clone())], None);
            assert_eq!(read(&bytes, usize::MAX), expected);
        }
        // Whoever has sent it may have left something out that we write.
        Err(FrameError::Length(_)) => {}
        Err(FrameError::Write(why)) => panic!("could not be written: {why}"),
    }
}

/// A site that breaks a rule is refused, and the server hears why.
fn site(json: &[u8]) {
    let before = br#"{"Apply":{"allow":{"remove_all_phones":false,"other_database":false,"remove_emergency":false},"site":"#;
    let Some(Order::Apply { site, .. }) = one(&[&before[..], json, b"}}"].concat()) else {
        return;
    };
    if let Err(why) = check(&site) {
        assert!(!why.is_empty(), "refused without a reason");
        let told = Event::rejected(site.revision, why);
        write(&told).expect("a refusal fits into a message");
        return;
    }
    let sum = FileSum::of(json);
    let Some(phones) = DeskPhones::of(&site, sum) else {
        assert_eq!(site.revision, 0);
        return;
    };
    let (small, _) = site.with_desk_phones(&phones);
    assert_eq!(check(&small), Ok(()));
    match site.without_removed_phones(None, Some(&phones)) {
        KeptSite::Cut { site, .. } => assert_eq!(check(&site), Ok(())),
        KeptSite::Newest(_) => panic!("another site is not the newest one"),
    }
}
