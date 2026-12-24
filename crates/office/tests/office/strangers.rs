//! Those who try what they may not, and messages that nobody should send.

use std::net::SocketAddr;

use link::{Entry, Store};
use office::{End, Office, Phone, Setup, State, Weather};
use types::{Caller, Random, Repeatable};

use crate::common::{SECOND, both_talk, close, connect, has_ended, in_all_weathers, is, open};

const SIP: u16 = 5060;
/// In place of a code, when nothing came at all.
const NO_REPLY: u16 = 0;

/// In the office, but no phone of ours.
fn stranger() -> SocketAddr {
    ([192, 168, 1, 77], 5060).into()
}

/// The third phone has a wrong password. `None` if a storm took every answer.
fn with_a_wrong_password(setup: Setup) -> Option<Office> {
    let setup = Setup {
        extensions: vec![("101", 1), ("102", 1), ("103", 1)],
        ..setup
    };
    let mut office = setup.open();
    office.phones[2].password = "guessed".into();
    for phone in 0..3 {
        office.do_with(phone, |phone, now| phone.register(now));
    }
    office.wait("a result for all", office.patience(), |o| {
        let has_result =
            |p: &Phone| p.registered_until.is_some() || p.refused_to_register.is_some();
        o.phones.iter().all(has_result)
    });
    let refused = |p: &Phone| p.refused_to_register;
    if office.phones.iter().any(|p| refused(p) == Some(NO_REPLY)) {
        return None;
    }
    assert!(office.phones[..2].iter().all(|p| refused(p).is_none()));
    assert!(refused(&office.phones[2]).is_some(), "it could sign in");
    Some(office)
}

#[test]
fn a4_a_wrong_password_and_an_unknown_phone_look_alike() {
    in_all_weathers(|setup| {
        let Some(mut office) = with_a_wrong_password(setup) else {
            return false;
        };
        let patience = office.patience();
        let wrong = office.phones[2].refused_to_register;
        assert!(matches!(wrong, Some(401 | 403)), "{wrong:?}");
        office.phones[2].user = "d0123456789abcdef".into();
        office.phones[2].refused_to_register = None;
        office.do_with(2, |phone, now| phone.register(now));
        office.wait("the answer", patience, |o| {
            o.phones[2].refused_to_register.is_some()
        });
        let unknown = office.phones[2].refused_to_register;
        office.close();
        assert!([wrong, Some(NO_REPLY)].contains(&unknown), "{unknown:?}");
        unknown == wrong
    });
}

#[test]
fn a5_nobody_calls_without_the_password() {
    in_all_weathers(|setup| {
        let is_storm = setup.weather == Weather::Storm;
        let Some(mut office) = with_a_wrong_password(setup) else {
            return false;
        };
        let patience = office.patience();
        office.dial(2, "102");
        office.wait("the call to end", patience, |o| has_ended(o, 2));
        let end = office.state(2).unwrap();
        let is_refused = matches!(end, State::Ended(End::Refused(401 | 403)));
        assert!(is_refused || is_storm, "{end:?}");
        assert!(!is(&office, 2, State::Talking));
        assert!(office.call(1).is_none(), "the phone rang");
        assert!(office.journal.is_empty(), "{:?}", office.journal);
        // And nobody can be reached there.
        office.dial(0, "103");
        office.wait("the call to end", patience, |o| has_ended(o, 0));
        let is_good = is(&office, 0, State::Ended(End::Refused(480)));
        close(office);
        is_good && is_refused
    });
}

/// A phone that somebody has set up wrongly has to get through as well. There is no line yet, so it
/// hears that, and not that its password is wrong.
#[test]
#[ignore = "waits for the stage in which 000 works without a sign-in"]
fn a5_emergency_calls_need_no_password() {
    in_all_weathers(|setup| {
        let Some(mut office) = with_a_wrong_password(setup) else {
            return false;
        };
        let patience = office.patience();
        office.dial(2, "000");
        office.wait("the call to end", patience, |o| has_ended(o, 2));
        let is_good = is(&office, 2, State::Ended(End::Refused(503)));
        let Some((Store::Emergency, Entry::Emergency { by, address, .. })) = office.journal.first()
        else {
            panic!("{:?}", office.journal);
        };
        assert_eq!(*by, Caller::Stranger);
        assert_eq!(*address, office.phone(2).address.ip());
        assert_eq!(office.journal.len(), 1);
        close(office);
        is_good
    });
}

fn from_a_stranger(method: &str, uri: &str, more: &str) -> Vec<u8> {
    format!(
        "{method} {uri} SIP/2.0\r\nVia: SIP/2.0/UDP 192.168.1.77:5060;rport;branch=z9hG4bK{method}\r\n\
         Max-Forwards: 70\r\nFrom: <sip:x@192.168.1.2>;tag=1\r\nTo: <sip:102@192.168.1.2>\r\n\
         Call-ID: {method}-1\r\nCSeq: 1 {method}\r\n{more}Content-Length: 0\r\n\r\n"
    )
    .into_bytes()
}

/// Anyone can write the address of a victim into their packets.
#[test]
fn a_stranger_gets_one_reply_at_most() {
    for (request, came_back) in replies_to_a_stranger() {
        assert!(
            came_back.len() <= 1,
            "{} replies to {request}",
            came_back.len()
        );
    }
}

#[test]
#[ignore = "waits for the stage with the limits for strangers"]
fn a_stranger_never_gets_more_than_it_sent() {
    for (request, came_back) in replies_to_a_stranger() {
        let bytes: usize = came_back.iter().map(Vec::len).sum();
        assert!(
            bytes <= request.len(),
            "{bytes} bytes for {}: {request}",
            request.len()
        );
    }
}

/// What a stranger can send, and everything that came back for it.
fn replies_to_a_stranger() -> Vec<(String, Vec<Vec<u8>>)> {
    let contact = "Contact: <sip:x@192.168.1.77:5060>\r\n";
    let short =
        b"OPTIONS sip:a SIP/2.0\r\nVia: SIP/2.0/UDP h;branch=z9hG4bK1\r\nFrom: <sip:a>;tag=1\r\n\
        To: <sip:a>\r\nCall-ID: 1\r\nCSeq: 1 OPTIONS\r\nMax-Forwards: 1\r\n\r\n";
    let requests = [
        from_a_stranger("REGISTER", "sip:192.168.1.2", contact),
        from_a_stranger("INVITE", "sip:102@192.168.1.2", contact),
        from_a_stranger("INVITE", "sip:000@192.168.1.2", contact),
        from_a_stranger("OPTIONS", "sip:192.168.1.2", ""),
        from_a_stranger("BYE", "sip:102@192.168.1.2", ""),
        from_a_stranger("CANCEL", "sip:102@192.168.1.2", ""),
        from_a_stranger("SUBSCRIBE", "sip:102@192.168.1.2", contact),
        short.to_vec(),
        b"INVITE sip:102@192.168.1.2 SIP/2.0\r\n\r\n".to_vec(),
        b"hello".to_vec(),
        b"\r\n\r\n".to_vec(),
    ];
    let replies = requests.into_iter().map(|request| {
        let mut office = Setup::default().open();
        let text = String::from_utf8_lossy(&request).into_owned();
        office.send_as(stranger(), SIP, request);
        // Longer than anything would be repeated.
        office.run(70 * SECOND);
        let came_back = office.came_back(stranger()).to_vec();
        office.close();
        (text, came_back)
    });
    replies.collect()
}

#[test]
fn nobody_outside_the_office_gets_a_reply() {
    let outside = SocketAddr::from(([203, 0, 113, 9], 5060));
    let mut office = open(Setup::default());
    for bytes in office.sent.clone() {
        office.send_as(outside, SIP, bytes);
    }
    let options = from_a_stranger("OPTIONS", "sip:192.168.1.2", "");
    office.send_as(outside, SIP, options);
    office.run(70 * SECOND);
    assert_eq!(office.came_back(outside).len(), 0);
    office.close();
}

/// Everyone in the office network can read the identifiers of a call.
#[test]
fn nobody_else_can_end_or_change_a_call() {
    for (who, method) in [(0, "BYE"), (1, "BYE"), (0, "INVITE"), (1, "INVITE")] {
        let mut office = open(Setup::default());
        assert!(connect(&mut office, 0, "102", 1));
        let forged = office.do_with(who, |phone, _| phone.request_in_call(method, 0));
        office.send_as(stranger(), SIP, forged.unwrap().write());
        office.run(5 * SECOND);
        assert!(both_talk(&office, 0, 1), "{method} of phone {who}");
        assert!(office.came_back(stranger()).len() <= 1);
        // The real one still works.
        office.hang_up(who);
        office.wait("both to be free", SECOND, |o| {
            has_ended(o, 0) && has_ended(o, 1)
        });
        close(office);
    }
}

#[test]
fn nobody_else_can_cancel_a_call() {
    let mut office = open(Setup::default());
    office.dial(0, "102");
    office.wait("the phone to ring", SECOND, |o| is(o, 1, State::Ringing));
    let mut invites = office.sent.iter().filter(|m| m.starts_with(b"INVITE"));
    let signed = String::from_utf8(invites.next_back().unwrap().clone()).unwrap();
    let (head, _) = signed.split_once("\r\n\r\n").unwrap();
    let kept = |line: &&str| {
        !["Content", "Contact", "Authorization"]
            .iter()
            .any(|name| line.starts_with(name))
    };
    let lines: Vec<&str> = head.split("\r\n").filter(kept).collect();
    let forged = lines.join("\r\n").replace("INVITE", "CANCEL") + "\r\nContent-Length: 0\r\n\r\n";
    office.send_as(stranger(), SIP, forged.into_bytes());
    office.run(3 * SECOND);
    assert!(is(&office, 1, State::Ringing));
    close(office);
}

/// Until calls can change, the phone hears that it does not work, and the call goes on.
#[test]
fn an_offer_during_a_call_is_refused_and_the_call_goes_on() {
    for who in [0, 1] {
        in_all_weathers(|setup| {
            let is_storm = setup.weather == Weather::Storm;
            let mut office = open(setup);
            let patience = office.patience();
            let mut is_good = connect(&mut office, 0, "102", 1);
            if is_good {
                office.do_with(who, |phone, now| phone.offer_again(now, 0));
                office.wait("the reply", patience, |o| {
                    !o.call(who).unwrap().later_offers.is_empty()
                });
                let got = office.call(who).unwrap().later_offers.clone();
                is_good = got == [488];
                assert!(is_good || (is_storm && got == [NO_REPLY]), "{got:?}");
                office.run(5 * SECOND);
                // A storm can still take every ACK of the call itself, and that ends it.
                assert!(both_talk(&office, 0, 1) || is_storm);
            }
            close(office);
            is_good
        });
    }
}

#[test]
fn nobody_else_is_heard_in_a_call() {
    let mut office = open(Setup::default());
    assert!(connect(&mut office, 0, "102", 1));
    let ports: Vec<u16> = [0, 1]
        .map(|p| office.call(p).unwrap().voice.as_ref().unwrap().to.port())
        .into();
    let mut sound = vec![0x80, 8, 0, 1, 0, 0, 0, 1, 1, 2, 3, 4];
    sound.extend([0x55; 160]);
    for _ in 0..50 {
        for port in &ports {
            office.send_as(stranger(), *port, sound.clone());
            office.send_as(([192, 168, 1, 77], 20000).into(), *port, sound.clone());
        }
        office.run(SECOND / 10);
    }
    // The phones complain about sound that is not from the other one, and `close` looks at that.
    assert!(both_talk(&office, 0, 1));
    assert!(office.came_back(stranger()).is_empty());
    close(office);
}

/// Damaged on the way, or on purpose. They come from a stranger, so the call must go on.
#[test]
fn garbage_does_no_harm() {
    let mut examples = Vec::new();
    let mut office = open(Setup::default());
    assert!(connect(&mut office, 0, "102", 1));
    office.hang_up(0);
    office.run(SECOND);
    office.dial(1, "101");
    office.run(SECOND);
    office.hang_up(1);
    office.run(SECOND);
    examples.append(&mut office.sent);
    close(office);

    let mut random = Repeatable::new(7);
    let mut below = |limit: usize| {
        let mut bytes = [0; 8];
        random.fill(&mut bytes);
        usize::try_from(u64::from_le_bytes(bytes) % limit.max(1) as u64).unwrap()
    };
    for seed in 0..20 {
        let mut office = open(Setup {
            seed,
            weather: Weather::Fine,
            ..Setup::default()
        });
        assert!(connect(&mut office, 0, "102", 1));
        for _ in 0..300 {
            let mut bytes = examples[below(examples.len())].clone();
            for _ in 0..=below(4) {
                let at = below(bytes.len());
                match below(5) {
                    0 => bytes[at] = u8::try_from(below(256)).unwrap(),
                    1 => bytes.truncate(at),
                    2 => {
                        let end = (at + below(40)).min(bytes.len());
                        bytes.drain(at..end);
                    }
                    3 => {
                        let end = (at + below(40)).min(bytes.len());
                        let part = bytes[at..end].to_vec();
                        bytes.splice(at..at, part);
                    }
                    _ => {
                        let nasty = [
                            "99999999999999999999",
                            "-1",
                            "\0",
                            "%",
                            "\r\n",
                            "\"",
                            "<",
                            ";",
                            "Content-Length: 4294967296\r\n",
                            "\u{fe0f}",
                            ",",
                        ];
                        let part = nasty[below(nasty.len())].bytes();
                        bytes.splice(at..at, part);
                    }
                }
                if bytes.is_empty() {
                    break;
                }
            }
            office.send_as(stranger(), SIP, bytes);
            office.run(SECOND / 50);
        }
        assert!(both_talk(&office, 0, 1), "a stranger ended the call");
        close(office);
    }
}

#[test]
fn a_phone_that_signs_out_does_not_ring() {
    in_all_weathers(|setup| {
        let mut office = open(setup);
        let patience = office.patience();
        office.do_with(1, |phone, now| phone.unregister(now));
        office.wait("it to be signed out", patience, |o| {
            o.phones[1].registered_until.is_none() || o.phones[1].refused_to_register.is_some()
        });
        if office.phones[1].refused_to_register.is_some() {
            close(office);
            return false;
        }
        office.dial(0, "102");
        office.wait("the call to end", patience, |o| has_ended(o, 0));
        let is_good = is(&office, 0, State::Ended(End::Refused(480)));
        assert!(office.call(1).is_none());
        close(office);
        is_good
    });
}
