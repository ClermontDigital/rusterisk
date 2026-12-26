//! What a browser sends once the WebSocket is open. The first byte says how it is cut on its way,
//! which must make no difference.

#![no_main]

use libfuzzer_sys::fuzz_target;
use webs::{Got, Incoming, Wrong};

const LONGEST: usize = 300;

fn read(pieces: impl Iterator<Item = Vec<u8>>) -> (Vec<Got>, Option<Wrong>) {
    let mut incoming = Incoming::new(LONGEST);
    let mut all = Vec::new();
    for piece in pieces {
        let mut rest = &piece[..];
        loop {
            match incoming.next(&mut rest) {
                Ok(None) => break,
                Ok(Some(got)) => {
                    match &got {
                        Got::Message(message) => assert!(message.len() <= LONGEST),
                        Got::Ping(content) | Got::Pong(content) => assert!(content.len() <= 125),
                        Got::Close(_) => {}
                    }
                    let is_over = matches!(got, Got::Close(_));
                    all.push(got);
                    if is_over {
                        return (all, None);
                    }
                }
                Err(wrong) => return (all, Some(wrong)),
            }
        }
        assert!(rest.is_empty());
    }
    (all, None)
}

fuzz_target!(|bytes: &[u8]| {
    let Some((cut, bytes)) = bytes.split_first() else {
        return;
    };
    let whole = read([bytes.to_vec()].into_iter());
    let size = usize::from(*cut).max(1);
    assert_eq!(read(bytes.chunks(size).map(<[u8]>::to_vec)), whole);
});
