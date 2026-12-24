use proptest::prelude::*;

use super::*;

fn uri(text: &str) -> Option<Uri> {
    Uri::read(text)
}

#[test]
fn addresses() {
    let read = uri("SIP:Anna%41;x=y:secret@Example.COM:5070;transport=udp").unwrap();
    assert_eq!(read.scheme, Scheme::Sip);
    assert_eq!(read.user.as_deref(), Some("Anna%41;x=y"));
    assert_eq!((&*read.host, read.port), ("example.com", Some(5070)));
    let read = uri("sips:[2001:db8::A]").unwrap();
    assert_eq!((&*read.host, read.port), ("[2001:db8::a]", None));
    assert_eq!(read.user, None);
    let read = uri("tel:+61-7;phone-context=a").unwrap();
    assert_eq!(read.user.as_deref(), Some("+61-7;phone-context=a"));
    // A slash or a question mark can be a part of the user.
    assert_eq!(uri("sip:a/b?c@d").unwrap().user.as_deref(), Some("a/b?c"));
}

#[test]
fn the_same_place() {
    let same = |a, b| uri(a).unwrap().is_same_place(&uri(b).unwrap());
    assert!(same("sip:a@B.c:5060;x", "SIP:a@b.C;y"));
    for other in [
        "sip:A@b.c",
        "sips:a@b.c",
        "sip:a@b.d",
        "sip:a@b.c:5061",
        "sip:b.c",
    ] {
        assert!(!same("sip:a@b.c", other), "{other}");
    }
}

#[test]
fn splitting() {
    let commas = |text| split(text, ',');
    assert_eq!(
        commas(" a , \"b,\\\",c\" ,<d,e> f"),
        Some(vec!["a", "\"b,\\\",c\"", "<d,e> f"])
    );
    assert_eq!(commas(""), Some(vec![""]));
    assert_eq!(commas(",é,"), Some(vec!["", "é", ""]));
    for open in ["\"a", "<a", "\"a\\\"", "\"\\", "a, \""] {
        assert_eq!(commas(open), None, "{open}");
    }
}

#[test]
fn numbers() {
    assert_eq!(seconds("0060"), Some(60));
    assert_eq!(seconds("99999999999"), Some(u32::MAX));
    for bad in ["", "-1", "+1", " 1", "1.5", "１"] {
        assert_eq!(seconds(bad), None, "{bad}");
    }
}

#[test]
fn nobody_can_add_a_line() {
    let draft = Draft::request(&Method::Bye, "sip:a").header("X", "a\r\nEvil: yes\n\r");
    assert_eq!(
        draft.finish(None),
        b"BYE sip:a SIP/2.0\r\nX: a  Evil: yes  \r\nContent-Length: 0\r\n\r\n"
    );
}

/// Somebody may write one into a log some day. A signature has no place there.
#[test]
fn to_print_a_request_shows_only_names() {
    let text = "REGISTER sip:secret-a SIP/2.0\r\nVia: SIP/2.0/UDP secret-b\r\n\
                From: <sip:secret-c@a>\r\nTo: <sip:secret-d@a>\r\nCall-ID: secret-e\r\n\
                CSeq: 1 REGISTER\r\nContact: <sip:secret-f@a>\r\n\
                Authorization: Digest username=\"secret-g\"\r\n\r\nsecret-h";
    let Ok(Parsed::Request(request)) = parse(text.as_bytes(), None) else {
        panic!("not a request");
    };
    let shown = format!("{request:?} {:?}", request.headers);
    assert!(!shown.contains("secret"), "{shown}");
    for name in ["Register", "Authorization", "Contact"] {
        assert!(shown.contains(name), "no {name} in {shown}");
    }
}

/// Pieces that messages are made of, so that chance gets further than the first line.
fn piece() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("\r\n".to_owned()),
        Just("\r\n\r\n".to_owned()),
        Just("INVITE sip:102@192.168.1.2 SIP/2.0\r\n".to_owned()),
        Just("SIP/2.0 200 OK\r\n".to_owned()),
        Just("Via: SIP/2.0/UDP a;branch=z9hG4bK1;rport\r\n".to_owned()),
        Just("From: <sip:a@b>;tag=1\r\n".to_owned()),
        Just("To: \"a\" <sip:a@b>\r\n".to_owned()),
        Just("Call-ID: 1\r\nCSeq: 1 INVITE\r\n".to_owned()),
        Just("Content-Length: 3\r\n".to_owned()),
        "[ \t\r\n:;,<>\"\\\\=@/\\[\\]?%]{1,4}",
        "\\PC{0,8}",
        "[a-zA-Z0-9]{1,8}",
    ]
}

proptest! {
    #[test]
    fn any_bytes(bytes in proptest::collection::vec(any::<u8>(), 0..300)) {
        let _ = parse(&bytes, None);
    }

    #[test]
    fn any_pieces(pieces in proptest::collection::vec(piece(), 0..20)) {
        let source = "192.168.1.5:5060".parse().ok();
        let echo = match parse(pieces.concat().as_bytes(), source) {
            Ok(Parsed::Request(request)) => request.echo,
            Ok(Parsed::Refused { echo, .. }) => echo,
            Ok(Parsed::Response(_)) | Err(_) => return Ok(()),
        };
        // Whoever gets our reply can find the request that it is for.
        let reply = echo.reply(400, "ours").finish(None);
        let text = String::from_utf8(reply).unwrap();
        prop_assert_eq!(text.matches("\r\n\r\n").count(), 1);
        for line in text.trim_end().split("\r\n").skip(1) {
            let (name, _) = line.split_once(": ").unwrap();
            let known = ["Via", "From", "To", "Call-ID", "CSeq", "Timestamp", "Content-Length"];
            prop_assert!(known.contains(&name), "{}", line);
        }
    }

    #[test]
    fn any_text_as_a_part(text in "\\PC{0,40}") {
        if let Some(uri) = Uri::read(&text) {
            prop_assert!(uri.is_same_place(&uri));
        }
        if let Some(address) = Address::read(&text) {
            prop_assert!(text.contains(address.uri));
        }
        if let Some(via) = Via::read(&text) {
            prop_assert_eq!(Via::read(&via.with_source(None)).unwrap().branch, via.branch);
        }
        if let Some(parts) = split(&text, ',') {
            prop_assert!(parts.iter().all(|part| text.contains(part)));
        }
    }
}
