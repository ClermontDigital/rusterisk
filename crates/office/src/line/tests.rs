//! The made-up provider against an engine that is only a few messages. Its rules are looked at here,
//! so that a test with the real engine can believe it.

use link::{TrunkPassword, TrunkSignIn};
use types::{DisplayName, FullNumber, OfficeId, Secret, TrunkId};

use super::*;

const ENGINE: ([u8; 4], u16) = ([198, 51, 100, 7], 5062);
const PASSWORD: &str = "a made-up password";
const SOUND: &str = "v=0\r\no=- 1 1 IN IP4 198.51.100.7\r\ns=-\r\nc=IN IP4 198.51.100.7\r\nt=0 0\r\n\
                     m=audio 20000 RTP/AVP 8\r\n";

/// What the engine says next, and the line that hears it.
struct World {
    line: Line,
    now: Duration,
    /// For branches, and for the number in `CSeq`.
    count: u32,
}

/// One signature: its realm, its nonce and how often that was signed.
type Sign<'a> = (&'a str, &'a str, u32);

impl World {
    fn new(moods: Moods) -> Self {
        let sign_in = TrunkSignIn {
            user: "line-0".into(),
            password: TrunkPassword::This(Secret::parse(PASSWORD).unwrap()),
            register: true,
        };
        let terms = Trunk {
            id: TrunkId(1),
            name: DisplayName::parse("Line 0").unwrap(),
            office: OfficeId(1),
            server: "sip0.phones.invalid".into(),
            port: None,
            networks: vec!["203.0.113.0/24".parse().unwrap()],
            our_port: ENGINE.1,
            inside: false,
            sign_in: Some(sign_in),
            domain: None,
            from_user: None,
            shown_in: ShownIn::From,
            main_number: FullNumber::parse("+61755501210").unwrap(),
            sends: NumberFormat::National,
            calls: 4,
            minutes_a_day: 1000,
        };
        let provider = Provider {
            line: terms,
            address: ([203, 0, 113, 10], 5060).into(),
            moods,
        };
        let numbers = vec!["+61755501210".to_owned()];
        let secrets = vec!["the name of a phone".to_owned()];
        Self {
            line: Line::new(0, provider, ENGINE.into(), numbers, secrets, 1),
            now: Duration::ZERO,
            count: 0,
        }
    }

    fn request(&mut self, method: &str, to: &str, tag: &str) -> Message {
        self.count += 1;
        let us = "198.51.100.7:5062";
        let (host, n) = ("sip0.phones.invalid", self.count);
        let user = match method {
            "REGISTER" => "sip:line-0".to_owned(),
            _ => format!("sip:{to}"),
        };
        let uri = match method {
            "REGISTER" => format!("sip:{host}"),
            _ => format!("{user}@{host}"),
        };
        let (caller, call) = match method {
            "REGISTER" => ("line-0", "sign-in"),
            _ => ("0755501210", "call"),
        };
        Message::request(method, &uri)
            .with("Via", format!("SIP/2.0/UDP {us};rport;branch=z9hG4bK{n}"))
            .with("Max-Forwards", "70")
            .with("From", format!("<sip:{caller}@{host}>;tag=ours"))
            .with("To", format!("<{user}@{host}>{tag}"))
            .with("Call-ID", call)
            .with("CSeq", format!("{n} {method}"))
            .with("Contact", format!("<sip:rusterisk@{us}>"))
    }

    fn sign_in(&mut self, seconds: u32, signs: &[Sign<'_>]) -> Message {
        let request = self.request("REGISTER", "", "");
        let request = request.with("Expires", seconds.to_string());
        self.asks(&signed(request, "Authorization", signs))
    }

    fn invite(&mut self, number: &str, signs: &[Sign<'_>]) -> Message {
        let mut request = self.request("INVITE", number, "");
        request.body = SOUND.to_owned();
        signed(request, "Proxy-Authorization", signs)
    }

    /// Returns the last reply.
    fn asks(&mut self, request: &Message) -> Message {
        self.line
            .received(self.now, ENGINE.into(), &request.write());
        self.now += Duration::from_millis(20);
        self.line.due(self.now);
        let (own, people) = (
            std::mem::take(&mut self.line.out),
            &mut self.line.people.out,
        );
        let all = own.into_iter().chain(std::mem::take(people));
        let mut replies = all.filter_map(|(_, _, bytes)| Message::read_any(&bytes).ok());
        replies.next_back().expect("a reply")
    }

    #[track_caller]
    fn is_content(&self) {
        assert_eq!(self.line.complaints, [""; 0]);
        assert_eq!(self.line.people.complaints, [""; 0]);
    }

    #[track_caller]
    fn complains(&self, about: &str) {
        let all = &self.line.complaints;
        assert_eq!(all.len(), 1, "{all:?}");
        assert!(all[0].contains(about), "{all:?}");
    }
}

fn signed(mut request: Message, header: &str, signs: &[Sign<'_>]) -> Message {
    for (realm, nonce, count) in signs {
        let uri = target(&request).to_owned();
        let secret = hash(&format!("line-0:{realm}:{PASSWORD}"));
        let asked = hash(&format!("{}:{uri}", request.method()));
        let count = format!("{count:08x}");
        let right = hash(&format!("{secret}:{nonce}:{count}:ours:auth:{asked}"));
        let value = format!(
            "Digest username=\"line-0\", realm=\"{realm}\", nonce=\"{nonce}\", uri=\"{uri}\", \
             response=\"{right}\", algorithm=MD5, qop=auth, nc={count}, cnonce=\"ours\""
        );
        request = request.with(header, value);
    }
    request
}

#[track_caller]
fn code(reply: &Message) -> u16 {
    match reply.start {
        Start::Reply { code, .. } => code,
        Start::Request { .. } => panic!("no reply: {reply:?}"),
    }
}

/// The realm and the nonce of a challenge, and whether the one before was too old.
#[track_caller]
fn challenge(reply: &Message) -> (String, String, bool) {
    let name = match code(reply) {
        401 => "WWW-Authenticate",
        407 => "Proxy-Authenticate",
        other => panic!("{other} is no challenge"),
    };
    let all: Vec<_> = reply.all(name).collect();
    assert_eq!(all.len(), 1, "{all:?}");
    let part = |name| in_challenge(all[0], name);
    let is_stale = part("stale").as_deref() == Some("true");
    (part("realm").unwrap(), part("nonce").unwrap(), is_stale)
}

fn moods(nonces: Nonces) -> Moods {
    Moods {
        nonces,
        ..Moods::default()
    }
}

const REALM: &str = "phones.example";

#[test]
fn signs_in_whoever_has_the_password() {
    let mut world = World::new(Moods::default());
    let (realm, nonce, is_stale) = challenge(&world.sign_in(120, &[]));
    assert_eq!((&*realm, is_stale), (REALM, false));
    assert!(!world.line.is_signed_in(world.now));
    assert_eq!(code(&world.sign_in(120, &[(REALM, &nonce, 1)])), 200);
    assert!(world.line.is_signed_in(world.now));
    assert!(
        !world
            .line
            .is_signed_in(world.now + Duration::from_secs(120))
    );
    world.is_content();
}

#[test]
fn a_nonce_for_one_request() {
    let mut world = World::new(moods(Nonces::Once));
    let (_, first, _) = challenge(&world.sign_in(120, &[]));
    assert_eq!(code(&world.sign_in(120, &[(REALM, &first, 1)])), 200);
    let (_, second, is_stale) = challenge(&world.sign_in(120, &[(REALM, &first, 2)]));
    assert!(is_stale);
    assert_ne!(first, second);
    assert_eq!(code(&world.sign_in(120, &[(REALM, &second, 1)])), 200);
    world.is_content();
}

#[test]
fn a_nonce_for_every_request() {
    let mut world = World::new(moods(Nonces::Kept));
    let (_, first, _) = challenge(&world.sign_in(120, &[]));
    assert_eq!(code(&world.sign_in(120, &[(REALM, &first, 1)])), 200);
    // The same one is given out again, and counted on.
    let (_, again, is_stale) = challenge(&world.sign_in(120, &[]));
    assert_eq!((&again, is_stale), (&first, false));
    assert_eq!(code(&world.sign_in(120, &[(REALM, &first, 2)])), 200);
    // A count that was there before.
    let (_, other, is_stale) = challenge(&world.sign_in(120, &[(REALM, &first, 2)]));
    assert!(is_stale);
    assert_ne!(other, first);
    // From then on the first one is worth nothing.
    let (_, still, is_stale) = challenge(&world.sign_in(120, &[(REALM, &first, 3)]));
    assert!(is_stale);
    assert_eq!(still, other);
    assert_eq!(code(&world.sign_in(120, &[(REALM, &other, 1)])), 200);
    world.is_content();
}

#[test]
fn a_nonce_that_is_never_good() {
    for (nonces, says_so) in [(Nonces::AlwaysStale, true), (Nonces::Refused, false)] {
        let mut world = World::new(moods(nonces));
        let (_, mut nonce, is_stale) = challenge(&world.sign_in(120, &[]));
        assert!(!is_stale);
        for _ in 0..3 {
            let (_, next, is_stale) = challenge(&world.sign_in(120, &[(REALM, &nonce, 1)]));
            assert_eq!(is_stale, says_so, "{nonces:?}");
            assert_ne!(next, nonce, "{nonces:?}");
            nonce = next;
        }
        assert!(!world.line.is_signed_in(world.now));
        world.is_content();
    }
}

/// The first one asks, then the one behind it, and both look at the call that they get.
#[test]
fn one_realm_after_the_other() {
    let mut world = World::new(Moods {
        realms: vec!["one.example", "two.example"],
        ..moods(Nonces::Kept)
    });
    let call = world.invite("0491570156", &[]);
    let (realm, one, _) = challenge(&world.asks(&call));
    assert_eq!(realm, "one.example");
    let call = world.invite("0491570156", &[("one.example", &one, 1)]);
    let (realm, two, is_stale) = challenge(&world.asks(&call));
    assert_eq!((&*realm, is_stale), ("two.example", false));
    let both = [("one.example", &*one, 2), ("two.example", &*two, 1)];
    let call = world.invite("0491570156", &both);
    assert!(code(&world.asks(&call)) < 200);
    assert_eq!(world.line.called.len(), 1);
    assert!(world.line.called[0].is_signed);
    world.is_content();
}

#[test]
fn a_wrong_password_and_a_strange_nonce() {
    let mut world = World::new(Moods::default());
    challenge(&world.sign_in(120, &[]));
    let request = world.request("REGISTER", "", "").with("Expires", "120");
    let request = signed(request, "Authorization", &[(REALM, "nobody's", 1)]);
    world
        .line
        .received(world.now, ENGINE.into(), &request.write());
    world.complains("nobody has given out the nonce");

    let mut world = World::new(Moods::default());
    let (_, nonce, _) = challenge(&world.sign_in(120, &[]));
    let request = world.request("REGISTER", "", "").with("Expires", "120");
    let mut request = signed(request, "Authorization", &[(REALM, &nonce, 1)]);
    let (_, value) = request.headers.last_mut().unwrap();
    *value = value.replace("cnonce=\"ours\"", "cnonce=\"other\"");
    world
        .line
        .received(world.now, ENGINE.into(), &request.write());
    world.complains("the signature");
}

/// If a reply gets lost, the same request comes again, with the signature that was good before.
#[test]
fn a_call_that_comes_again() {
    for nonces in [Nonces::Once, Nonces::Kept] {
        let mut world = World::new(Moods {
            asks: Asks::Everything,
            ..moods(nonces)
        });
        let call = world.invite("0491570156", &[]);
        let refused = world.asks(&call);
        assert_eq!(challenge(&world.asks(&call)), challenge(&refused));
        let (_, nonce, _) = challenge(&refused);
        let call = world.invite("0491570156", &[(REALM, &nonce, 1)]);
        for _ in 0..2 {
            assert!(code(&world.asks(&call)) < 200, "{nonces:?}");
        }
        assert_eq!(world.line.called.len(), 1);
        world.is_content();
    }
}

#[test]
fn after_the_engine_has_begun_anew() {
    let sign_in = |world: &mut World, call: &str| {
        let mut request = world.request("REGISTER", "", "").with("Expires", "120");
        set(&mut request, "Call-ID", call.to_owned());
        world
            .line
            .received(world.now, ENGINE.into(), &request.write());
    };
    let mut world = World::new(Moods::default());
    sign_in(&mut world, "first");
    sign_in(&mut world, "first");
    world.is_content();
    world.line.engine_begins_anew();
    sign_in(&mut world, "second");
    world.is_content();
    sign_in(&mut world, "third");
    world.complains("Call-ID");
}

/// What a provider could refuse, and what nobody outside may learn.
#[test]
fn complains_about_what_is_not_right() {
    type Change = fn(&mut Message);
    let wrong: [(&str, Change); 7] = [
        ("no test may dial +61755512345", |call| {
            let uri = "sip:0755512345@sip0.phones.invalid";
            call.start = Start::Request {
                method: "INVITE".into(),
                uri: uri.into(),
            };
            set(call, "To", format!("<{uri}>"));
        }),
        ("is no number of this line", |call| {
            let from = "<sip:0755501299@sip0.phones.invalid>;tag=ours";
            set(call, "From", from.into());
        }),
        ("the host in From", |call| {
            set(
                call,
                "From",
                "<sip:0755501210@198.51.100.7>;tag=ours".into(),
            );
        }),
        ("Contact", |call| {
            set(call, "Contact", "<sip:101@192.168.1.2:5062>".into());
        }),
        ("nobody outside may read", |call| {
            let agent = ("User-Agent".into(), "the name of a phone".into());
            call.headers.push(agent);
        }),
        ("a call of", |call| {
            let long = ("Subject".into(), "x".repeat(1200));
            call.headers.push(long);
        }),
        ("the number stands in", |call| {
            let id = "<sip:0755501210@sip0.phones.invalid>";
            let id = ("P-Asserted-Identity".into(), id.into());
            call.headers.push(id);
        }),
    ];
    for (what, change) in wrong {
        let mut world = World::new(Moods {
            asks: Asks::Nothing,
            ..Moods::default()
        });
        let mut call = world.invite("0491570156", &[]);
        change(&mut call);
        world.line.received(world.now, ENGINE.into(), &call.write());
        world.complains(what);
    }
}

#[test]
fn reads_and_writes_numbers_as_the_line_does() {
    use NumberFormat::*;
    for (number, all) in [
        (
            "+61755501210",
            ["+61755501210", "61755501210", "0755501210", "755501210"],
        ),
        (
            "+611300975707",
            ["+611300975707", "611300975707", "1300975707", "1300975707"],
        ),
        (
            "+6421555012",
            [
                "+6421555012",
                "6421555012",
                "00116421555012",
                "00116421555012",
            ],
        ),
    ] {
        let formats = [
            InternationalWithPlus,
            International,
            National,
            NationalWithoutZero,
        ];
        for (format, text) in formats.into_iter().zip(all) {
            assert_eq!(write(format, number), text, "{format:?}");
            assert_eq!(read(format, text).as_deref(), Some(number), "{format:?}");
        }
    }
    assert_eq!(read(National, "755501210"), None);
    assert_eq!(read(InternationalWithPlus, "61755501210"), None);
    assert_eq!(read(National, "000").as_deref(), Some("000"));
}
