//! What a name server says to a question of ours.
//!
//! Bytes alone hardly ever belong to the question. So they are tried as they are, and then as what
//! follows its number and the question itself: flags and counts first, and the records behind them.
//! The first byte says which kind of question it is.

#![no_main]

use libfuzzer_sys::fuzz_target;
use names::{Answer, Kind, LONGEST, MOST, Question, WholeName};

/// Number, flags and counts.
const HEADER: usize = 12;

fuzz_target!(|bytes: &[u8]| {
    if let Ok(text) = str::from_utf8(bytes) {
        try_name(text);
    }
    let Some((which, bytes)) = bytes.split_first() else {
        return;
    };
    let name = WholeName::parse("sip.example.com").unwrap();
    let question = match which & 1 {
        0 => Question::new(Kind::Address, &name, [0x12, 0x34]),
        _ => Question::new(Kind::Service, &name.for_calls().unwrap(), [0x12, 0x34]),
    };
    try_answer(&question, bytes);
    let Some((head, records)) = bytes.split_at_checked(HEADER - 2) else {
        return;
    };
    let (number, asked) = (&question.bytes()[..2], &question.bytes()[HEADER..]);
    let mut packet = [number, head, asked, records].concat();
    packet.truncate(LONGEST);
    try_answer(&question, &packet);
});

fn try_answer(question: &Question, packet: &[u8]) {
    match question.read(packet) {
        Ok(Answer::Addresses(addresses)) => assert!((1..=MOST).contains(&addresses.len())),
        Ok(Answer::Services(services)) => {
            assert!(services.len() <= MOST);
            for service in services {
                assert_ne!(service.port, 0);
                // Whatever a stranger names, the next question is one that we would ask ourselves.
                let target = service.target;
                assert_eq!(WholeName::parse(&target.to_string()), Some(target));
            }
        }
        Ok(Answer::Nothing) | Err(_) => {}
    }
}

fn try_name(text: &str) {
    let Some(name) = WholeName::parse(text) else {
        return;
    };
    let small = text.to_ascii_lowercase();
    assert_eq!(name.to_string(), small.strip_suffix('.').unwrap_or(&small));
    assert!(name.to_string().contains('.') && !name.to_string().ends_with(".invalid"));
}
