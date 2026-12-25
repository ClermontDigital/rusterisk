use proptest::prelude::*;
use types::Repeatable;

use super::*;
use crate::message::{Parsed, parse};

const URI: &str = "sip:0491570156@203.0.113.10";
const NONCE: &str = "dcd98b7102dd2f0e8b11d0f600bfb0c093";

fn signer(user: &str, password: &str) -> Signer {
    let password = TrunkPassword::This(Secret::parse(password).unwrap());
    Signer::new(&sign_in(user, password)).unwrap()
}

fn sign_in(user: &str, password: TrunkPassword) -> TrunkSignIn {
    TrunkSignIn {
        user: user.into(),
        password,
        register: true,
    }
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

/// The signature of a request that was not signed before.
fn first(signer: &mut Signer, reply: &Response) -> Result<Signature, NotSigned> {
    let mut all = signer.sign(&mut Asked::default(), reply, URI, &mut random())?;
    assert_eq!(all.len(), 1);
    Ok(all.remove(0))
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
        let wish = Wish {
            hash,
            ..Wish::new("Authorization", &challenge).unwrap()
        };
        let value = signer.value(&wish, once, ["GET", "/dir/index.html"]);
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
        let signed = first(&mut signer, &reply(code, &[&more])).unwrap();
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
        let signed = first(&mut signer("c", "d"), &asks(challenge));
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
        let signed = first(&mut signer("c", "d"), &reply(401, &headers));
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
        let signed = first(&mut signer("c", "d"), &reply(401, &[header]));
        assert_eq!(signed, Err(why), "{header}");
    }
    let signed = first(&mut signer("c", "d"), &reply(407, &[]));
    assert_eq!(signed, Err(unsaid));
}

/// Each round is what comes back to the same request: the code, the realm, the nonce, and whether it
/// says that the nonce before was too old. The last one gets no signature, and each before it gets
/// those of these nonces.
#[test]
fn a_request_goes_out_three_times_at_most() {
    type Round = (u16, &'static str, &'static str, bool);
    const FIRST: Round = (407, "edge", "a", false);
    const SECOND: Round = (401, "behind", "b", false);
    let cases: [(&[Round], &[&[&str]]); 9] = [
        // The same password again could shut us out.
        (&[FIRST, FIRST], &[&["a"]]),
        (&[FIRST, (407, "edge", "c", false)], &[&["a"]]),
        // Only the nonce was too old, and that counts once.
        (
            &[FIRST, (407, "edge", "c", true), (407, "edge", "d", true)],
            &[&["a"], &["c"]],
        ),
        // A first one that says so has not had anything of ours.
        (
            &[
                (407, "edge", "a", true),
                (407, "edge", "c", true),
                (407, "edge", "d", true),
            ],
            &[&["a"], &["c"]],
        ),
        // Whoever stands behind the edge asks as well, and the edge still needs its own.
        (&[FIRST, SECOND, FIRST], &[&["a"], &["a", "b"]]),
        (
            &[FIRST, SECOND, (407, "edge", "c", true)],
            &[&["a"], &["a", "b"]],
        ),
        (
            &[FIRST, SECOND, (401, "third", "c", false)],
            &[&["a"], &["a", "b"]],
        ),
        // The realm and the kind of header say together who asks.
        (
            &[FIRST, (401, "edge", "b", false), SECOND],
            &[&["a"], &["a", "b"]],
        ),
        (
            &[SECOND, (401, "third", "c", false), SECOND],
            &[&["b"], &["b", "c"]],
        ),
    ];
    for (rounds, expected) in cases {
        let (mut signer, mut asked) = (signer("c", "d"), Asked::default());
        let mut random = random();
        let mut all = rounds.iter().map(|(code, realm, nonce, is_stale)| {
            let name = match code {
                401 => "WWW-Authenticate",
                _ => "Proxy-Authenticate",
            };
            let header = format!(
                "{name}: Digest realm=\"{realm}\", nonce=\"{nonce}\", qop=\"auth\", \
                 stale={is_stale}"
            );
            let reply = reply(*code, &[&header]);
            let signed = signer.sign(&mut asked, &reply, URI, &mut random)?;
            for one in &signed {
                let is_edge = part(&one.value, "realm") == Some("\"edge\"");
                if rounds[0] == FIRST && rounds[1] == SECOND {
                    let expected = ["Authorization", "Proxy-Authorization"];
                    assert_eq!(one.name, expected[usize::from(is_edge)]);
                }
            }
            let nonce = |one: &Signature| part(&one.value, "nonce").unwrap().replace('"', "");
            Ok(signed.iter().map(nonce).collect::<Vec<_>>())
        });
        for nonces in expected {
            assert_eq!(all.next().unwrap().unwrap(), *nonces, "{rounds:?}");
        }
        assert_eq!(all.next(), Some(Err(NotSigned::Refused)), "{rounds:?}");
        assert_eq!(all.next(), None, "{rounds:?}");
    }
}

/// With every one of them, the counter goes on and the word is new.
#[test]
fn what_was_asked_first_is_signed_anew() {
    let (mut signer, mut asked) = (signer("c", "d"), Asked::default());
    let mut random = random();
    let edge = reply(
        407,
        &["Proxy-Authenticate: Digest realm=\"a\", nonce=\"b\", qop=\"auth\""],
    );
    let behind = asks("realm=\"c\", nonce=\"e\", qop=\"auth\"");
    let one = signer.sign(&mut asked, &edge, URI, &mut random).unwrap();
    let both = signer.sign(&mut asked, &behind, URI, &mut random).unwrap();
    let all: Vec<_> = one.iter().chain(&both).collect();
    let counts: Vec<_> = all.iter().map(|it| part(&it.value, "nc")).collect();
    assert_eq!(counts, ["00000001", "00000002", "00000001"].map(Some));
    let mut words: Vec<_> = all.iter().map(|it| part(&it.value, "cnonce")).collect();
    words.sort();
    words.dedup();
    assert_eq!(words.len(), 3, "a word came twice");
}

#[test]
fn the_same_nonce_is_counted() {
    let (mut signer, mut random) = (signer("c", "d"), random());
    let mut words = Vec::new();
    // Only so many are kept: "b" is the oldest when "h" comes.
    for (nonce, count) in [
        ("b", "00000001"),
        ("b", "00000002"),
        ("e", "00000001"),
        ("b", "00000003"),
        ("e", "00000002"),
        ("f", "00000001"),
        ("g", "00000001"),
        ("h", "00000001"),
        ("e", "00000003"),
        ("b", "00000001"),
    ] {
        let reply = asks(&format!("realm=\"a\", nonce=\"{nonce}\", qop=\"auth\""));
        let mut asked = Asked::default();
        let signed = signer.sign(&mut asked, &reply, URI, &mut random).unwrap();
        assert_eq!(part(&signed[0].value, "nc"), Some(count), "{nonce}");
        words.extend(part(&signed[0].value, "cnonce").map(str::to_owned));
        // Nothing was signed, so nothing counts.
        let refused = signer.sign(&mut asked, &reply, URI, &mut random);
        assert_eq!(refused, Err(NotSigned::Refused));
    }
    assert_eq!(words.len(), 10);
    words.sort();
    words.dedup();
    assert_eq!(words.len(), 10, "a word came twice");
}

/// The signature is made without the slashes, and the parts go back with them.
#[test]
fn quotes_within_a_part() {
    let reply = asks("realm=\"a \\\"b\\\\\", nonce=\"\\n\", opaque=\"\\\"\"");
    let signed = first(&mut signer("c", "d"), &reply);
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
    let mut asked = Asked::default();
    let signed = signer.sign(&mut asked, &reply, URI, &mut random()).unwrap();
    let refused = signer.sign(&mut asked, &reply, URI, &mut random());
    assert_eq!(refused, Err(NotSigned::Refused));
    let printed = format!("{signer:?} {asked:?} {signed:?} {refused:?}");
    let response = part(&signed[0].value, "response").unwrap();
    let response = response.trim_matches('"');
    assert!(!printed.contains("example-secret"), "{printed}");
    assert!(!printed.contains(response), "{printed}");
}

#[test]
fn nobody_signs_without_a_password() {
    assert!(Signer::new(&sign_in("c", TrunkPassword::Kept)).is_none());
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
        let signed = first(&mut signer("c", "d"), &asks(&text));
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
