use proptest::prelude::*;

use super::*;

const KEY: &str = "dGhlIHNhbXBsZSBub25jZQ==";
const TICKET_1: &str = "abcdefghijklmnopqrstuvwxyz0123456789-_ABCDE";

/// As Chrome 143 asks.
fn page() -> Vec<String> {
    [
        "GET /ws HTTP/1.1",
        "Host: pbx.example",
        "Connection: Upgrade",
        "Pragma: no-cache",
        "Cache-Control: no-cache",
        "User-Agent: Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Chrome/143.0.0.0",
        "Upgrade: websocket",
        "Origin: https://office.example.com",
        "Sec-WebSocket-Version: 13",
        "Accept-Encoding: gzip, deflate, br, zstd",
        "Accept-Language: en-AU,en;q=0.9",
        "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==",
        "Sec-WebSocket-Extensions: permessage-deflate; client_max_window_bits",
        "Sec-WebSocket-Protocol: sip, rusterisk.ticket.abcdefghijklmnopqrstuvwxyz0123456789-_ABCDE",
    ]
    .map(String::from)
    .into()
}

/// As an app asks.
fn app() -> Vec<String> {
    [
        "GET /ws HTTP/1.1",
        "Host: pbx.example",
        "Connection: Upgrade",
        "Upgrade: websocket",
        "Origin: https://pbx.example",
        "Sec-WebSocket-Version: 13",
        "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==",
        "Sec-WebSocket-Protocol: sip",
        "Authorization: Bearer 6f0c6d1e",
    ]
    .map(String::from)
    .into()
}

fn bytes(lines: &[String]) -> Vec<u8> {
    (lines.join("\r\n") + "\r\n\r\n").into()
}

/// With another line in place of the one that begins so. An empty one takes it away.
fn with(mut lines: Vec<String>, begins: &str, new: &str) -> Vec<u8> {
    let at = lines.iter().position(|line| line.starts_with(begins));
    let at = at.expect("a line that begins so");
    match new {
        "" => drop(lines.remove(at)),
        new => lines[at] = new.into(),
    }
    bytes(&lines)
}

fn and(mut lines: Vec<String>, new: &str) -> Vec<u8> {
    lines.push(new.into());
    bytes(&lines)
}

#[test]
fn an_app_and_a_page() {
    let who = Who::Browser {
        origin: "https://office.example.com".into(),
        ticket: TICKET_1.into(),
    };
    let key = String::from(KEY);
    let opening = Opening { who, key };
    assert_eq!(read(&bytes(&page())), Ok(Some(opening.clone())));
    let who = Who::App {
        key: "6f0c6d1e".into(),
    };
    let expected = Opening { who, ..opening };
    assert_eq!(read(&bytes(&app())), Ok(Some(expected)));
    // It can come in pieces.
    let whole = bytes(&page());
    for end in 0..whole.len() {
        assert_eq!(read(&whole[..end]), Ok(None), "{end}");
    }
}

/// Firefox asks for more than one thing at once, and names can be written in any way.
#[test]
fn other_ways_to_say_the_same() {
    for (begins, new) in [
        ("Connection", "connection:keep-alive, UPGRADE"),
        ("Upgrade", "UPGRADE: WebSocket"),
        ("Origin", "origin:\thttps://office.example.com \t"),
        ("Pragma", "Content-Length: 0"),
    ] {
        let read = read(&with(page(), begins, new));
        assert!(matches!(read, Ok(Some(_))), "{new}: {read:?}");
    }
    let ticket = format!("Sec-WebSocket-Protocol: {TICKET_IS}{TICKET_1}");
    let mut lines = page();
    *lines.last_mut().unwrap() = "Sec-WebSocket-Protocol: sip".into();
    assert!(read(&and(lines, &ticket)).unwrap().is_some());
    assert!(read(&with(app(), "Origin", "")).unwrap().is_some());
}

#[test]
fn whatever_is_no_such_request() {
    let ticket = |rest: &str| format!("Sec-WebSocket-Protocol: {rest}");
    let long = ticket(&format!("sip, {TICKET_IS}{TICKET_1}x"));
    let two = ticket(&format!(
        "sip, {TICKET_IS}{TICKET_1}, {TICKET_IS}{TICKET_1}"
    ));
    let no_sip = ticket(&format!("{TICKET_IS}{TICKET_1}"));
    let plus = ticket(&format!("sip, {TICKET_IS}{}+", &TICKET_1[1..]));
    for (begins, new) in [
        ("GET", "GET /ws?a=b HTTP/1.1"),
        ("GET", "GET /ws HTTP/1.0"),
        ("GET", "GET  /ws HTTP/1.1"),
        ("GET", "POST /ws HTTP/1.1"),
        ("GET", "GET /ws/ HTTP/1.1"),
        ("Host", ""),
        ("Connection", ""),
        ("Connection", "Connection: keep-alive"),
        ("Upgrade", ""),
        ("Upgrade", "Upgrade: h2c"),
        ("Sec-WebSocket-Version", ""),
        ("Sec-WebSocket-Version", "Sec-WebSocket-Version: 8"),
        ("Sec-WebSocket-Version", "Sec-WebSocket-Version: 13, 8"),
        ("Sec-WebSocket-Key", ""),
        ("Sec-WebSocket-Key", "Sec-WebSocket-Key: dGhlIHNhbXBsZQ=="),
        (
            "Sec-WebSocket-Key",
            "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZ===",
        ),
        ("Sec-WebSocket-Protocol", ""),
        ("Sec-WebSocket-Protocol", "Sec-WebSocket-Protocol: chat"),
        ("Sec-WebSocket-Protocol", "Sec-WebSocket-Protocol: sip, sip"),
        (
            "Sec-WebSocket-Protocol",
            "Sec-WebSocket-Protocol: sip, chat",
        ),
        ("Sec-WebSocket-Protocol", &long),
        ("Sec-WebSocket-Protocol", &two),
        ("Sec-WebSocket-Protocol", &no_sip),
        ("Sec-WebSocket-Protocol", &plus),
        ("Pragma", "Content-Length: 5"),
        ("Pragma", "Transfer-Encoding: chunked"),
        ("Pragma", "Pragma no-cache"),
        ("Pragma", "Pragma : no-cache"),
        ("Pragma", " no-cache: x"),
        ("Pragma", ": no-cache"),
        ("Pragma", "Pragma: no\ncache"),
        ("Pragma", "Pragma: no\0cache"),
        ("Pragma", "Pragma: nö"),
    ] {
        let read = read(&with(page(), begins, new));
        assert_eq!(read, Err(Refused::NotOurs), "{new}");
    }
    for twice in [
        "Host: other.example",
        "Sec-WebSocket-Version: 13",
        "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==",
    ] {
        assert_eq!(read(&and(page(), twice)), Err(Refused::NotOurs), "{twice}");
    }
    // Whoever asks has to wait.
    let more = [&bytes(&page())[..], &[0x81]].concat();
    assert_eq!(read(&more), Err(Refused::NotOurs));
}

#[test]
fn whoever_shows_nothing_or_too_much() {
    for request in [
        with(app(), "Authorization", ""),
        with(app(), "Authorization", "Authorization: Basic YTpi"),
        with(app(), "Authorization", "Authorization: Bearer"),
        with(app(), "Authorization", "Authorization: Bearer a b"),
        and(app(), "Authorization: Bearer 6f0c6d1e"),
        and(page(), "Authorization: Bearer 6f0c6d1e"),
    ] {
        let text = String::from_utf8_lossy(&request);
        assert_eq!(read(&request), Err(Refused::Unknown), "{text}");
    }
    for request in [
        with(page(), "Origin", ""),
        with(page(), "Origin", "Origin:"),
        with(page(), "Origin", "Origin: https://a.example b"),
        and(page(), "Origin: https://office.example.com"),
    ] {
        let text = String::from_utf8_lossy(&request);
        assert_eq!(read(&request), Err(Refused::Forbidden), "{text}");
    }
}

#[test]
fn a_request_has_an_end() {
    let rest = bytes(&page()).len() + "\r\nX: ".len();
    let longest = and(page(), &format!("X: {}", "x".repeat(LONGEST - rest)));
    assert_eq!(longest.len(), LONGEST);
    assert!(read(&longest).unwrap().is_some());
    let longer = and(page(), &format!("X: {}", "x".repeat(LONGEST - rest + 1)));
    assert_eq!(read(&longer), Err(Refused::NotOurs));
    assert_eq!(read(&longer[..LONGEST]), Err(Refused::NotOurs));
    assert_eq!(read(&longer[..LONGEST - 1]), Ok(None));
}

#[test]
fn which_requests_are_meant() {
    for (text, meant) in [
        ("", None),
        ("G", None),
        ("GET /", None),
        ("GET /ws", None),
        ("GET /ws ", Some(true)),
        ("GET /ws HTTP/1.1\r\n", Some(true)),
        ("GET /ws?x", Some(true)),
        ("P", Some(false)),
        ("GET /a", Some(false)),
        ("GET /wsx", Some(false)),
        ("GET /ws/", Some(false)),
        ("GET / HTTP/1.1\r\n", Some(false)),
        ("get /ws ", Some(false)),
    ] {
        assert_eq!(is_meant(text.as_bytes()), meant, "{text:?}");
    }
}

/// RFC 6455, 1.3.
#[test]
fn the_proof_that_we_know_what_a_websocket_is() {
    let opening = read(&bytes(&page())).unwrap().unwrap();
    let text = "dGhlIHNhbXBsZSBub25jZQ==258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
    assert_eq!(opening.to_hash(), text);
    let sha1 = [
        0xb3, 0x7a, 0x4f, 0x2c, 0xc0, 0x62, 0x4f, 0x16, 0x90, 0xf6, 0x46, 0x06, 0xcf, 0x38, 0x59,
        0x45, 0xb2, 0xbe, 0xc4, 0xea,
    ];
    let yes = Opening::yes(sha1);
    assert!(yes.contains("\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n"));
    assert!(yes.starts_with("HTTP/1.1 101 ") && yes.ends_with("\r\n\r\n"));
    // RFC 4648, 10.
    for (bytes, text) in [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
    ] {
        assert_eq!(base64(bytes.as_bytes()), text);
    }
}

#[test]
fn what_they_hear_when_they_may_not_come_in() {
    for (refused, code) in [
        (Refused::NotOurs, "400"),
        (Refused::Unknown, "401"),
        (Refused::Forbidden, "403"),
    ] {
        let begin = format!("HTTP/1.1 {code} ");
        assert!(no(refused).starts_with(&begin));
    }
    for answer in Answer::ALL {
        let Some(text) = refusal(answer) else {
            assert_eq!(answer, Answer::ComeIn);
            continue;
        };
        let code = answer.line().trim();
        assert!(text.starts_with(&format!("HTTP/1.1 {code} ")), "{text}");
        assert!(text.ends_with("\r\nConnection: close\r\n\r\n"), "{text}");
        let waits = matches!(answer, Answer::TooMany | Answer::NotNow);
        assert_eq!(text.contains("\r\nRetry-After: "), waits, "{text}");
    }
}

proptest! {
    #[test]
    fn nothing_makes_it_fall_over(bytes in prop::collection::vec(any::<u8>(), 0..300)) {
        let _ = (is_meant(&bytes), read(&bytes));
        let ends = [b"GET /ws HTTP/1.1\r\n", &bytes[..], b"\r\n\r\n"].concat();
        let _ = read(&ends);
    }
}
