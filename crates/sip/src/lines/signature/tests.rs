use proptest::prelude::*;
use types::Repeatable;

use super::*;
use crate::message::{Parsed, parse};

const URI: &str = "sip:0491570156@203.0.113.10";
const NONCE: &str = "dcd98b7102dd2f0e8b11d0f600bfb0c093";

fn signer(user: &str, password: &str) -> Signer {
    Signer::new(&TrunkSignIn {
        user: user.into(),
        password: Secret::parse(password).unwrap(),
        register: true,
    })
}

fn random() -> Repeatable {
    Repeatable::new(3)
}

/// The refusal of a call, with these headers.
fn reply(code: u16, headers: &[&str]) -> Response {
    let mut text = format!("SIP/2.0 {code} No\r\n");
    for header in headers {
        text += &format!("{header}\r\n");
    }
    text += "Via: SIP/2.0/UDP a;branch=z9hG4bK1\r\nFrom: <sip:a@b>;tag=1\r\n\
             To: <sip:a@b>;tag=2\r\nCall-ID: 3\r\nCSeq: 4 INVITE\r\n\r\n";
    match parse(text.as_bytes(), None) {
        Ok(Parsed::Response(response)) => *response,
        other => panic!("{other:?} for {text}"),
    }
}

/// A 401 with one challenge.
fn asks(challenge: &str) -> Response {
    reply(401, &[&format!("WWW-Authenticate: Digest {challenge}")])
}

/// What one part of a signature says. `None` if it is not there.
fn part<'a>(value: &'a str, name: &str) -> Option<&'a str> {
    let rest = value.strip_prefix("Digest ").unwrap();
    let mut parts = rest.split(", ").map(|part| part.split_once('=').unwrap());
    let (_, value) = parts.find(|(known, _)| *known == name)?;
    Some(value)
}

fn md5(text: &str) -> String {
    hex(&Md5::digest(text))
}

#[test]
fn the_examples_of_the_rfcs() {
    let old = Challenge {
        realm: "testrealm@host.com",
        nonce: NONCE,
        opaque: Some("5ccc069c403ebaf9f0171e9517f40e41"),
        algorithm: None,
        qop: Some("auth,auth-int"),
        is_stale: false,
    };
    let new = Challenge {
        realm: "http-auth@example.org",
        nonce: "7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v",
        opaque: Some("FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS"),
        algorithm: Some("SHA-256"),
        ..old
    };
    let word = "f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ";
    for (challenge, hash, password, word, response) in [
        // RFC 2617, 3.5.
        (
            old,
            Hash::Md5,
            "Circle Of Life",
            Some("0a4f113b"),
            "6629fae49393a05397450978507c4ef1",
        ),
        // RFC 2069, 2.4, as it was corrected.
        (
            old,
            Hash::Md5,
            "CircleOfLife",
            None,
            "1949323746fe6a43ef61f9606e7febea",
        ),
        // RFC 7616, 3.9.1.
        (
            new,
            Hash::Md5,
            "Circle of Life",
            Some(word),
            "8ca523f5e9506fed4657c9700eebdbec",
        ),
        (
            new,
            Hash::Sha256,
            "Circle of Life",
            Some(word),
            "753927fa0e85d155564e2e272a28d1802ca10daf4496794697cf8db5856cb6c1",
        ),
    ] {
        let once = word.map(|word| ("00000001".to_owned(), word.to_owned()));
        let signer = signer("Mufasa", password);
        let value = signer.value(&challenge, hash, once, ["GET", "/dir/index.html"]);
        let quoted = format!("\"{response}\"");
        assert_eq!(part(&value, "response"), Some(&*quoted), "{password}");
    }
}

#[test]
fn a_whole_signature() {
    for (code, asks, header) in [
        (401, "WWW-Authenticate", "Authorization"),
        (407, "Proxy-Authenticate", "Proxy-Authorization"),
    ] {
        let more = format!(
            "{asks}: Digest realm=\"a\", nonce=\"{NONCE}\", opaque=\"\", algorithm=MD5, \
             qop=\"auth\""
        );
        let mut signer = signer("line@7", "secret");
        let signed = signer.sign(&reply(code, &[&more]), URI, 0, &mut random());
        let signed = signed.unwrap();
        assert_eq!(signed.name, header);
        let word = part(&signed.value, "cnonce").unwrap();
        assert_eq!(word.len(), 18, "{word}");
        let (secret, what) = (md5("line@7:a:secret"), md5(&format!("INVITE:{URI}")));
        let word = word.trim_matches('"');
        let response = md5(&format!("{secret}:{NONCE}:00000001:{word}:auth:{what}"));
        assert_eq!(
            signed.value,
            format!(
                "Digest username=\"line@7\", realm=\"a\", nonce=\"{NONCE}\", uri=\"{URI}\", \
                 response=\"{response}\", algorithm=MD5, qop=auth, nc=00000001, \
                 cnonce=\"{word}\", opaque=\"\""
            )
        );
    }
}

#[test]
fn only_what_was_asked_for_stands_in_it() {
    for challenge in [
        "realm=\"a\", nonce=\"b\"",
        "realm=\"a\", nonce=\"b\", qop=\"\"",
    ] {
        let signed = signer("c", "d").sign(&asks(challenge), URI, 0, &mut random());
        let (secret, what) = (md5("c:a:d"), md5(&format!("INVITE:{URI}")));
        let response = md5(&format!("{secret}:b:{what}"));
        assert_eq!(
            signed.unwrap().value,
            format!(
                "Digest username=\"c\", realm=\"a\", nonce=\"b\", uri=\"{URI}\", \
                 response=\"{response}\""
            )
        );
    }
}

#[test]
fn the_first_that_we_can_sign_counts() {
    let [md5, sha] = ["MD5", "SHA-256"].map(|name| {
        format!("WWW-Authenticate: Digest realm=\"a\", nonce=\"{name}\", algorithm={name}")
    });
    let plain = "WWW-Authenticate: Digest realm=\"a\", nonce=\"plain\"";
    let others = [
        "WWW-Authenticate: Basic realm=\"a\"",
        "WWW-Authenticate: Digest realm=\"a\", nonce=\"x\", algorithm=SHA-512-256",
        "WWW-Authenticate: Digest realm=\"a\", nonce=\"x\", algorithm=MD5-sess, qop=\"auth\"",
        "WWW-Authenticate: Digest realm=\"a\", nonce=\"x\", qop=\"auth-int\"",
        "Proxy-Authenticate: Digest realm=\"a\", nonce=\"x\"",
    ];
    for (headers, nonce, length) in [
        (vec![&*sha, &*md5], "SHA-256", 64),
        (vec![&*md5, &*sha], "MD5", 32),
        (vec![plain, &*sha], "plain", 32),
        ([&others[..], &[&*sha, &*md5]].concat(), "SHA-256", 64),
    ] {
        let signed = signer("c", "d").sign(&reply(401, &headers), URI, 0, &mut random());
        let value = signed.unwrap().value;
        let expected = format!("\"{nonce}\"");
        assert_eq!(part(&value, "nonce"), Some(&*expected), "{headers:?}");
        let response = part(&value, "response").unwrap();
        assert_eq!(response.len(), length + 2, "{value}");
    }

    let unknown = NotSigned::Impossible("it wants a kind of signature that we do not have");
    let unsaid = NotSigned::Impossible("it wants a signature and does not say which");
    for (header, why) in others
        .into_iter()
        .zip([unsaid, unknown, unknown, unknown, unsaid])
    {
        let signed = signer("c", "d").sign(&reply(401, &[header]), URI, 0, &mut random());
        assert_eq!(signed, Err(why), "{header}");
    }
    let signed = signer("c", "d").sign(&reply(407, &[]), URI, 0, &mut random());
    assert_eq!(signed, Err(unsaid));
}

#[test]
fn a_request_is_signed_again_only_if_its_nonce_was_too_old() {
    let fresh = asks("realm=\"a\", nonce=\"b\", qop=\"auth\"");
    let stale = asks("realm=\"a\", nonce=\"b\", qop=\"auth\", stale=true");
    for (reply, before, is_signed) in [
        (&fresh, 0, true),
        (&stale, 0, true),
        (&fresh, 1, false),
        (&stale, 1, true),
        (&stale, 2, false),
    ] {
        let signed = signer("c", "d").sign(reply, URI, before, &mut random());
        match is_signed {
            true => assert_eq!(signed.unwrap().name, "Authorization"),
            false => assert_eq!(signed, Err(NotSigned::Refused), "{before}"),
        }
    }
}

#[test]
fn the_same_nonce_is_counted() {
    let (mut signer, mut random) = (signer("c", "d"), random());
    let mut words = Vec::new();
    for (nonce, before, count) in [
        ("b", 0, Some("00000001")),
        ("b", 0, Some("00000002")),
        // Nothing was signed, so nothing counts.
        ("b", 1, None),
        ("b", 0, Some("00000003")),
        ("e", 0, Some("00000001")),
        ("b", 0, Some("00000001")),
    ] {
        let reply = asks(&format!("realm=\"a\", nonce=\"{nonce}\", qop=\"auth\""));
        let signed = signer.sign(&reply, URI, before, &mut random).ok();
        let value = signed.map(|signed| signed.value);
        let part = |name| part(value.as_deref()?, name);
        assert_eq!(part("nc"), count, "{nonce}");
        words.extend(part("cnonce").map(str::to_owned));
    }
    assert_eq!(words.len(), 5);
    words.sort();
    words.dedup();
    assert_eq!(words.len(), 5, "a word came twice");
}

/// The signature is made without the slashes, and the parts go back with them.
#[test]
fn quotes_within_a_part() {
    let reply = asks("realm=\"a \\\"b\\\\\", nonce=\"\\n\", opaque=\"\\\"\"");
    let signed = signer("c", "d").sign(&reply, URI, 0, &mut random());
    let (secret, what) = (md5("c:a \"b\\:d"), md5(&format!("INVITE:{URI}")));
    let response = md5(&format!("{secret}:n:{what}"));
    assert_eq!(
        signed.unwrap().value,
        format!(
            "Digest username=\"c\", realm=\"a \\\"b\\\\\", nonce=\"\\n\", uri=\"{URI}\", \
             response=\"{response}\", opaque=\"\\\"\""
        )
    );
}

#[test]
fn nobody_can_print_what_it_is_made_with() {
    let mut signer = signer("c", "example-secret");
    let reply = asks("realm=\"a\", nonce=\"b\"");
    let signed = signer.sign(&reply, URI, 0, &mut random()).unwrap();
    let refused = signer.sign(&reply, URI, 1, &mut random());
    let printed = format!("{signer:?} {signed:?} {refused:?}");
    let response = part(&signed.value, "response").unwrap().trim_matches('"');
    assert!(!printed.contains("example-secret"), "{printed}");
    assert!(!printed.contains(response), "{printed}");
}

/// What can stand between quotes.
fn quoted() -> impl Strategy<Value = String> {
    "([^\\pC\"\\\\\u{fffd}]|\\\\[a\"\\\\]){0,20}"
}

proptest! {
    /// Whatever a provider writes, it gets it back as it was.
    #[test]
    fn any_challenge(parts in [quoted(), quoted(), quoted()]) {
        let [realm, nonce, opaque] = &parts;
        let text = format!("realm=\"{realm}\", nonce=\"{nonce}\", opaque=\"{opaque}\", qop=auth");
        let signed = signer("c", "d").sign(&asks(&text), URI, 0, &mut random());
        let header = format!("WWW-Authenticate: {}", signed.unwrap().value);
        let again = reply(401, &[&header]);
        let again: Vec<_> = challenges(&again.headers, Name::WwwAuthenticate).collect();
        let expected = Challenge {
            realm,
            nonce,
            opaque: Some(&**opaque),
            algorithm: None,
            qop: Some("auth"),
            is_stale: false,
        };
        prop_assert_eq!(again, vec![expected]);
    }
}
