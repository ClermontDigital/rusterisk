use proptest::prelude::*;

use super::*;
use crate::message::{Parsed, Response, parse};

/// A reply to something that we have asked.
fn reply(start: &str, more: &str) -> Response {
    let via = "Via: SIP/2.0/UDP 198.51.100.7:5062;rport;branch=z9hG4bK1\r\n";
    whole_reply(start, &format!("{via}{more}"))
}

fn whole_reply(start: &str, headers: &str) -> Response {
    let text = format!(
        "SIP/2.0 {start}\r\n{headers}From: <sip:line@a>;tag=1\r\nTo: <sip:line@a>;tag=2\r\n\
         Call-ID: 3\r\nCSeq: 4 REGISTER\r\n\r\n"
    );
    match parse(text.as_bytes(), None) {
        Ok(Parsed::Response(response)) => *response,
        other => panic!("{other:?} for {text}"),
    }
}

/// A call that comes in on a line.
fn call(from: &str, more: &str) -> Request {
    let text = format!(
        "INVITE sip:0733334444@b SIP/2.0\r\nVia: SIP/2.0/UDP a;branch=z9hG4bK1\r\nFrom: {from}\r\n\
         To: <sip:0733334444@b>\r\nCall-ID: 3\r\nCSeq: 4 INVITE\r\n{more}\r\n"
    );
    match parse(text.as_bytes(), None) {
        Ok(Parsed::Request(request)) => *request,
        other => panic!("{other:?} for {text}"),
    }
}

/// The shortest that makes sense.
const LEAST: Challenge<'static> = Challenge {
    realm: "a",
    nonce: "b",
    opaque: None,
    algorithm: None,
    qop: None,
    is_stale: false,
};

#[test]
fn a_challenge() {
    // RFC 3261, 20.44. An empty `opaque` has to come back as well.
    let text = "Digest realm=\"atlanta.com\",\r\n\
                \x20 domain=\"sip:boxesbybob.com\", qop=\"auth\",\r\n\
                \x20 nonce=\"f84f1cec41e6cbe5aea9c8e88d359\",\r\n\
                \x20 opaque=\"\", stale=FALSE, algorithm=MD5";
    let example = Challenge {
        realm: "atlanta.com",
        nonce: "f84f1cec41e6cbe5aea9c8e88d359",
        opaque: Some(""),
        algorithm: Some("MD5"),
        qop: Some("auth"),
        is_stale: false,
    };
    for (code, header, name) in [
        (
            "401 Unauthorized",
            "WWW-Authenticate",
            Name::WwwAuthenticate,
        ),
        (
            "407 Proxy Authentication Required",
            "Proxy-Authenticate",
            Name::ProxyAuthenticate,
        ),
    ] {
        let reply = reply(code, &format!("{header}: {text}\r\n"));
        let all: Vec<_> = challenges(&reply.headers, name).collect();
        assert_eq!(all, [example]);
    }

    for (value, expected) in [
        ("Digest realm=\"a\", nonce=\"b\"", LEAST),
        ("dIGEST\tNONCE = \"b\" ,REALM=a", LEAST),
        (
            "Digest realm=\"a\",nonce=\"b\",stale=\"True\",qop=\"auth-int, auth\"",
            Challenge {
                qop: Some("auth-int, auth"),
                is_stale: true,
                ..LEAST
            },
        ),
        (
            "Digest realm=\"a, \\\"b\\\" \\\\\", nonce=\"b==\", algorithm=\"SHA-256\"",
            Challenge {
                realm: "a, \\\"b\\\" \\\\",
                nonce: "b==",
                algorithm: Some("SHA-256"),
                ..LEAST
            },
        ),
    ] {
        assert_eq!(Challenge::read(value), Some(expected), "{value}");
    }
}

#[test]
fn a_challenge_that_makes_no_sense() {
    for value in [
        "",
        "Digest",
        "Digest ",
        "Basic realm=\"a\", nonce=\"b\"",
        "realm=\"a\", nonce=\"b\"",
        "Digest realm=\"a\"",
        "Digest nonce=\"b\"",
        "Digest realm=\"a\", nonce=\"b",
        "Digest realm=\"a\", nonce=b\"",
        "Digest realm=\"a\", nonce=\"b\"c\"d\"",
        "Digest realm=\"a\", nonce=\"b\\\"",
        "Digest realm=\"a\", nonce",
        "Digest realm=\"a\", nonce=b\\",
        // Two of them in one line.
        "Digest realm=\"a\", nonce=\"b\", Digest realm=\"c\"",
        "Digest realm=\"a\", nonce=\"b\", nonce=\"c\"",
        // It would come back in a header of ours.
        "Digest realm=\"a\rb\", nonce=\"b\"",
        "Digest realm=\"a\", nonce=\"b\tc\"",
        "Digest realm=\"a\", nonce=\"b\", opaque=\"\u{1f}\"",
        "Digest realm=\"a\", nonce=\"b\", opaque=\"\\\u{7f}\"",
        "Digest realm=\"a\", nonce=\"b\", algorithm=\"MD5\0\"",
    ] {
        assert_eq!(Challenge::read(value), None, "{value}");
    }
    let long = |length: usize| format!("Digest realm=\"a\", nonce=\"{}\"", "b".repeat(length));
    let most = limits::OWN_REQUEST_BYTES;
    assert!(Challenge::read(&long(most - 1)).is_some());
    assert_eq!(Challenge::read(&long(most)), None);
}

#[test]
fn several_challenges_keep_their_order() {
    let more = "WWW-Authenticate: Digest realm=\"a\", nonce=\"b\", algorithm=SHA-256\r\n\
                WWW-Authenticate: Basic realm=\"a\"\r\n\
                Proxy-Authenticate: Digest realm=\"a\", nonce=\"other\"\r\n\
                WWW-Authenticate: Digest realm=\"a\", nonce=\"b\r\n\
                www-authenticate: Digest realm=\"a\", nonce=\"b\"\r\n";
    let reply = reply("401 Unauthorized", more);
    let all: Vec<_> = challenges(&reply.headers, Name::WwwAuthenticate).collect();
    let first = Challenge {
        algorithm: Some("SHA-256"),
        ..LEAST
    };
    assert_eq!(all, [first, LEAST]);
}

#[test]
fn for_how_long_a_line_is_signed_in() {
    let own = Uri::read("sip:rusterisk@198.51.100.7:5062").unwrap();
    for (more, seconds, others) in [
        (
            "Contact: <sip:rusterisk@198.51.100.7:5062>;expires=60\r\nExpires: 3600\r\n",
            Some(60),
            0,
        ),
        (
            "m: sip:rusterisk@198.51.100.7:5062;Expires=\"60\"\r\n",
            Some(60),
            0,
        ),
        (
            "Contact: <sip:rusterisk@198.51.100.7:5062>\r\nExpires: 3600\r\n",
            Some(3600),
            0,
        ),
        (
            "Contact: <sip:rusterisk@198.51.100.7:5062>;expires=soon\r\nExpires: 90\r\n",
            Some(90),
            0,
        ),
        // Somebody else is there as well, and has more time.
        (
            "Contact: <sip:a@192.0.2.1>;expires=900, \
             <sip:rusterisk@198.51.100.7:5062>;expires=60\r\n",
            Some(60),
            1,
        ),
        // The provider has put in the address that it sees.
        (
            "Contact: <sip:rusterisk@198.51.100.7:1024>;expires=60\r\n",
            Some(60),
            0,
        ),
        // Of two others, nobody knows which is ours.
        (
            "Contact: <sip:a@192.0.2.1>;expires=900\r\nContact: <sip:b@192.0.2.1>;expires=60\r\n",
            None,
            2,
        ),
        (
            "Contact: <sip:rusterisk@198.51.100.7:5062\r\nExpires: 90\r\n",
            Some(90),
            0,
        ),
        ("Contact: *\r\n", None, 0),
        ("Expires: 90, 60\r\n", None, 0),
        ("", None, 0),
    ] {
        let reply = reply("200 OK", more);
        let found = signed_in(&reply.headers, &own);
        assert_eq!(
            (found.seconds, found.others.len()),
            (seconds, others),
            "{more}"
        );
        assert!(!found.others.contains(&own), "{more}");
    }
}

#[test]
fn times_that_a_provider_wants() {
    for (value, least) in [("300", Some(300)), ("", None), ("5 minutes", None)] {
        let reply = reply(
            "423 Interval Too Brief",
            &format!("Min-Expires: {value}\r\n"),
        );
        assert_eq!(min_expires(&reply.headers), least, "{value}");
        assert_eq!(retry_after(&reply.headers), None);
    }
    // The first two are from RFC 3261, 20.33.
    for (value, wait) in [
        ("18000;duration=3600", Some(18000)),
        ("120 (I'm in a meeting)", Some(120)),
        ("5", Some(5)),
        ("99999999999", Some(u32::MAX)),
        ("-5", None),
        ("(5)", None),
        ("", None),
    ] {
        let reply = reply(
            "503 Service Unavailable",
            &format!("Retry-After: {value}\r\n"),
        );
        assert_eq!(retry_after(&reply.headers), wait, "{value}");
        assert_eq!(min_expires(&reply.headers), None);
    }
}

#[test]
fn where_a_provider_sees_us() {
    for (params, seen, port) in [
        (
            ";received=203.0.113.9;rport=1024",
            Some("203.0.113.9"),
            Some(1024),
        ),
        (
            ";rport=1024;Received=203.0.113.9",
            Some("203.0.113.9"),
            Some(1024),
        ),
        (";received=203.0.113.9", Some("203.0.113.9"), None),
        (
            ";received=[2001:db8::1];rport=1",
            Some("2001:db8::1"),
            Some(1),
        ),
        (";rport=5062", Some("198.51.100.7"), Some(5062)),
        // As we have written it, so nobody has looked.
        (";rport", None, None),
        ("", None, None),
        (";rport=65536", None, None),
        (";received=there;rport=5062", None, Some(5062)),
        (";received;rport=5062", None, Some(5062)),
    ] {
        let via = format!("Via: SIP/2.0/UDP 198.51.100.7:5062{params};branch=z9hG4bK1\r\n");
        let reply = whole_reply("200 OK", &via);
        let address = seen.map(|address| address.parse().unwrap());
        let expected = SeenAt { address, port };
        assert_eq!(seen_at(&reply.headers), expected, "{params}");
    }
}

/// What stands in front of the at sign of each caller, or the whole number of a `tel`.
fn users(request: &Request) -> String {
    let users = callers(request).into_iter().map(|uri| uri.user);
    let users: Vec<Box<str>> = users.map(Option::unwrap_or_default).collect();
    users.join(" ")
}

#[test]
fn who_calls() {
    let from = "\"Ben\" <sip:0733330001@a>;tag=1";
    for (more, expected) in [
        ("", "0733330001"),
        // The examples of RFC 3325 have both kinds of address. They can also stand in one line.
        (
            "P-Asserted-Identity: \"Cullen Jennings\" <sip:fluffy@cisco.com>\r\n\
             P-Asserted-Identity: tel:+14085264000\r\n",
            "fluffy +14085264000 0733330001",
        ),
        (
            "p-asserted-identity: \"a, b\" <sip:0733330002@a>, <tel:+61733330003>\r\n",
            "0733330002 +61733330003 0733330001",
        ),
        (
            "Remote-Party-ID: <sip:0733330004@a>;party=calling;screen=yes\r\n\
             P-Asserted-Identity: <sip:0733330002@a>\r\n",
            "0733330002 0733330004 0733330001",
        ),
        (
            "Remote-Party-ID: <sip:0733330004@a>\r\n",
            "0733330004 0733330001",
        ),
        (
            "Remote-Party-ID: <sip:0733330004@a>;party=called\r\n",
            "0733330001",
        ),
        // One that cannot be read takes nothing from the others.
        (
            "P-Asserted-Identity: <sip:0733330002@a\r\n\
             P-Asserted-Identity: 0733330003\r\n\
             P-Asserted-Identity: \r\n\
             P-Asserted-Identity: <sip:0733330005@a>\r\n",
            "0733330005 0733330001",
        ),
    ] {
        assert_eq!(users(&call(from, more)), expected, "{more}");
    }
}

#[test]
fn who_does_not_want_to_be_seen() {
    let shown = "<sip:0733330001@a>";
    for from in [
        "\"Anonymous\" <sip:0733330001@a>",
        "anonymous <sip:0733330001@a>",
        "sip:Anonymous@a",
        "<sip:x@anonymous.invalid>;tag=1",
    ] {
        assert!(is_hidden(&call(from, "")), "{from}");
    }
    for more in [
        "Privacy: id\r\n",
        "Privacy: critical; ID\r\n",
        "Privacy: header,user\r\n",
        "Privacy: none\r\nPrivacy: user\r\n",
        "Remote-Party-ID: <sip:0733330001@a>;privacy=full;party=calling\r\n",
        "Remote-Party-ID: <sip:0733330001@a>;privacy=\"name, uri-network\"\r\n",
    ] {
        assert!(is_hidden(&call(shown, more)), "{more}");
    }
    for more in [
        "",
        "Privacy: none\r\n",
        "Privacy: session;critical\r\n",
        "Privacy: identity\r\n",
        "Remote-Party-ID: <sip:0733330001@a>;party=calling;privacy=off\r\n",
        // It is about who is called.
        "Remote-Party-ID: <sip:0733330001@a>;party=called;privacy=full\r\n",
    ] {
        assert!(!is_hidden(&call(shown, more)), "{more}");
    }
    assert!(!is_hidden(&call(
        "\"Anonymous Ltd\" <sip:anonymous1@a>",
        ""
    )));
}

proptest! {
    /// Whatever stands in these headers, the message counts, and the challenge is a part of it.
    #[test]
    fn any_value(value in "\\PC{0,60}|[a-zA-Z ,;=\"\\\\<>@:()0-9-]{0,60}") {
        let mut more = String::new();
        for name in ["WWW-Authenticate", "Proxy-Authenticate", "Min-Expires", "Retry-After"] {
            more += &format!("{name}: Digest realm=a, nonce={value}\r\n{name}: {value}\r\n");
        }
        let reply = reply("401 Unauthorized", &more);
        // `parse` writes a question mark for what is no text.
        let value = value.replace(char::REPLACEMENT_CHARACTER, "?");
        for challenge in challenges(&reply.headers, Name::WwwAuthenticate) {
            prop_assert!(value.contains(challenge.nonce));
        }
        let _ = (min_expires(&reply.headers), retry_after(&reply.headers));
        let mut more = String::new();
        for name in ["P-Asserted-Identity", "Remote-Party-ID", "Privacy"] {
            more += &format!("{name}: <sip:a@b>;privacy={value}\r\n{name}: {value}\r\n");
        }
        let call = call("<sip:0733330001@a>", &more);
        prop_assert!(users(&call).ends_with("0733330001"));
        let _ = is_hidden(&call);
    }
}
