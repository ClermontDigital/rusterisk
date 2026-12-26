//! How a line signs in at its provider, is asked whether it is there, and signs out.

use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicBool, Ordering},
};

use link::{Trunk, TrunkPassword, TrunkSignIn};
use types::{TrunkId, TrunkState, limits};

use super::{
    lines::{PROVIDER, call_out, changes, dropped, help, line, mobile, urgent, with},
    signed::is_signed,
    upkeep::breaks,
    *,
};
use crate::{LineAt, LineLook, SeenAt};
use TrunkState::{NoAddress, NoReply, Ready, SignInFailed};

const PUBLIC: &str = "198.51.100.7";
/// Another machine in the networks of the line, and one that is not in them.
const SECOND: &str = "1/203.0.113.11:5060";
const OUTSIDE: &str = "1/192.0.2.10:5060";
const USER: &str = "0733334444";
const PASSWORD: &str = "a word of ours";
const HOUR: f64 = 3600.0;
const DAY: f64 = 24.0 * HOUR;

/// The usual line, but it signs in.
fn signs_in() -> Trunk {
    Trunk {
        sign_in: Some(TrunkSignIn {
            user: USER.into(),
            password: TrunkPassword::This(Secret::parse(PASSWORD).unwrap()),
            register: true,
        }),
        ..line()
    }
}

fn with_password(password: TrunkPassword) -> Trunk {
    let mut line = signs_in();
    line.sign_in.as_mut().unwrap().password = password;
    line
}

/// The server of this line has a name.
fn by_name(line: Trunk) -> Trunk {
    Trunk {
        server: "sip.example.invalid".into(),
        ..line
    }
}

/// These lines, on a machine that may sign in. Nobody replies to a question by itself.
fn world(lines: Vec<Trunk>) -> World {
    world_with(lines, true, Box::new(Repeatable::new(7)))
}

fn world_with(lines: Vec<Trunk>, signs_in: bool, random: Box<dyn Random>) -> World {
    let mut world = World::made_of(with(lines), signs_in, random);
    world.phones_say_yes = false;
    world.is_reached_at(Some(PUBLIC.parse().unwrap()));
    world
}

/// The first line has this server, and its name leads there.
fn found(server: &str, at: &[&str]) -> LineAt {
    LineAt {
        line: TrunkId(1),
        server: server.into(),
        port: None,
        addresses: at.iter().map(|at| path(at).remote().unwrap()).collect(),
    }
}

fn is_at(world: &mut World, at: &[&str]) {
    let server = &world.sip.site.trunks[0].server;
    let found = found(server, at);
    world.act(|sip, now, _| sip.line_is_at(now, &found));
}

fn look(world: &World) -> LineLook {
    world.sip.lines().remove(0)
}

fn states(world: &World) -> Vec<TrunkState> {
    world.states.iter().map(|(_, _, state)| *state).collect()
}

/// How many seconds after the start.
fn since_start(time: Duration) -> f64 {
    (time - Duration::from_secs(1000)).as_secs_f64()
}

/// The provider of a line. It knows nothing of how we do this.
struct Provider {
    password: &'static str,
    /// Where somebody replies.
    there: Vec<&'static str>,
    /// For how long it takes a line. `None`: it does not say so.
    grants: Option<u32>,
    /// The shortest time that it takes.
    at_least: u32,
    /// Status and headers in place of everything else, and where.
    says: Vec<(&'static str, String)>,
    is_always_stale: bool,
    /// So many copies of each request and of each reply get lost.
    loses: usize,
    /// Where the line is signed in, and until when.
    contacts: BTreeMap<String, Duration>,
    nonces: usize,
    copies: BTreeMap<String, usize>,
    heard: Vec<(Duration, Path, Got)>,
}

impl Provider {
    fn new() -> Self {
        Self {
            password: PASSWORD,
            there: vec![PROVIDER],
            grants: Some(60),
            at_least: 0,
            says: Vec::new(),
            is_always_stale: false,
            loses: 0,
            contacts: BTreeMap::new(),
            nonces: 0,
            copies: BTreeMap::new(),
            heard: Vec::new(),
        }
    }

    fn says(&mut self, what: &str) {
        self.says = vec![(PROVIDER, what.into())];
    }

    /// Time goes on for so many seconds, and it replies to everything at once.
    fn goes_on(&mut self, world: &mut World, seconds: f64) {
        let end = world.now + Duration::from_secs_f64(seconds);
        loop {
            self.reads(world);
            let Some(next) = world.sip.next_due().filter(|next| *next <= end) else {
                break;
            };
            world.now = next;
            world.act(|sip, now, out| sip.due(now, out));
        }
        world.now = end;
    }

    fn reads(&mut self, world: &mut World) {
        while let Some((from, got)) = world.packets.pop_front() {
            let is_there = self.there.iter().any(|at| path(at) == from);
            self.heard.push((world.now, from, got.clone()));
            if !is_there {
                continue;
            }
            let copies = self.copies.entry(got.text.clone()).or_default();
            *copies += 1;
            if *copies <= self.loses {
                continue;
            }
            let is_lost = *copies <= 2 * self.loses;
            if let Some(reply) = self.reply(world.now, from, &got).filter(|_| !is_lost) {
                world.receive(from, &reply);
            }
        }
    }

    fn reply(&mut self, now: Duration, at: Path, got: &Got) -> Option<String> {
        if let Some((_, says)) = self.says.iter().find(|(it, _)| path(it) == at) {
            return Some(reply(got, says));
        }
        if got.what() == "OPTIONS" {
            return Some(reply(got, "200 OK"));
        }
        if got.what() != "REGISTER" {
            return None;
        }
        let wants: u32 = got.header("Expires").parse().unwrap();
        if wants > 0 && wants < self.at_least {
            let more = format!("423 Interval Too Brief\r\nMin-Expires: {}", self.at_least);
            return Some(reply(got, &more));
        }
        if self.is_always_stale || !self.is_signed(got) {
            self.nonces += 1;
            let stale = if self.is_always_stale {
                ", stale=true"
            } else {
                ""
            };
            let more = format!(
                "401 Unauthorized\r\nWWW-Authenticate: Digest realm=\"provider\", \
                 nonce=\"n{}\", algorithm=MD5, qop=\"auth\"{stale}",
                self.nonces
            );
            return Some(reply(got, &more));
        }
        let contact = got.header("Contact").to_owned();
        self.contacts.retain(|_, until| *until > now);
        if wants == 0 {
            self.contacts.remove(&contact);
            return Some(reply(got, "200 OK"));
        }
        let granted = self.grants.unwrap_or(wants);
        let until = now + Duration::from_secs(granted.max(1).into());
        self.contacts.insert(contact, until);
        let mut more = "200 OK".to_owned();
        for contact in self.contacts.keys() {
            more += &format!("\r\nContact: {contact}");
            if self.grants.is_some() {
                more += &format!(";expires={granted}");
            }
        }
        Some(reply(got, &more))
    }

    /// As in RFC 2617, with our own arithmetic.
    fn is_signed(&self, got: &Got) -> bool {
        let Some(value) = got.all("Authorization").first().copied() else {
            return false;
        };
        let parts = value.strip_prefix("Digest ").unwrap().split(", ");
        let parts: BTreeMap<&str, &str> = parts.map(|part| part.split_once('=').unwrap()).collect();
        let part = |name: &str| parts[name].trim_matches('"');
        let md5 = |text: String| -> String {
            let sum = Md5::digest(text);
            sum.iter().map(|byte| format!("{byte:02x}")).collect()
        };
        assert_eq!(part("username"), USER);
        assert_eq!(part("nonce"), format!("n{}", self.nonces));
        let who = md5(format!("{USER}:provider:{}", self.password));
        let uri = got.start().split(' ').nth(1).unwrap();
        assert_eq!(part("uri"), uri);
        let what = md5(format!("REGISTER:{uri}"));
        let (nonce, nc, cnonce) = (part("nonce"), part("nc"), part("cnonce"));
        part("response") == md5(format!("{who}:{nonce}:{nc}:{cnonce}:auth:{what}"))
    }

    /// Each request once, however often it came.
    fn requests(&self) -> Vec<&(Duration, Path, Got)> {
        let mut seen = BTreeSet::new();
        let new = self
            .heard
            .iter()
            .filter(|(_, _, got)| seen.insert(&got.text));
        new.collect()
    }

    /// When each round began.
    fn rounds(&self) -> Vec<f64> {
        let requests = self.requests().into_iter();
        let unsigned = requests.filter(|(_, _, got)| got.all("Authorization").is_empty());
        unsigned.map(|(at, ..)| since_start(*at)).collect()
    }

    fn signed(&self) -> usize {
        let is_signed =
            |(_, _, got): &&&(Duration, Path, Got)| !got.all("Authorization").is_empty();
        self.requests().iter().filter(is_signed).count()
    }
}

/// `says` can have headers behind the status.
fn reply(got: &Got, says: &str) -> String {
    let mut text = format!("SIP/2.0 {says}\r\n");
    for name in ["Via", "From", "Call-ID", "CSeq"] {
        text += &format!("{name}: {}\r\n", got.header(name));
    }
    let to = got.header("To");
    text + &format!("To: {to};tag=p\r\nContent-Length: 0\r\n\r\n")
}

/// Between one and the next.
fn gaps(times: &[f64]) -> Vec<f64> {
    let gap = |two: &[f64]| ((two[1] - two[0]) * 1000.0).round() / 1000.0;
    times.windows(2).map(gap).collect()
}

/// Whether each of them is this long, but for a tenth.
#[track_caller]
fn are_about(gaps: &[f64], expected: &[f64]) {
    assert!(gaps.len() >= expected.len(), "{gaps:?}");
    for (n, gap) in gaps.iter().enumerate() {
        let expected = expected.get(n).or(expected.last()).unwrap();
        let range = expected * 0.899..=expected * 1.101;
        assert!(range.contains(gap), "{n}: {gap}, not about {expected}");
    }
}

// Signing in.

#[test]
fn a_line_signs_in_again_after_half_of_its_time() {
    for (grants, every) in [
        (Some(60), 30.0),
        (Some(300), 150.0),
        (Some(3600), 300.0),
        (Some(7200), 300.0),
        (Some(1), 20.0),
        // Nobody can mean this, so it counts as what we have asked for.
        (Some(0), 60.0),
        (None, 60.0),
    ] {
        let (mut world, mut provider) = (world(vec![signs_in()]), Provider::new());
        provider.grants = grants;
        provider.goes_on(&mut world, HOUR);
        let rounds = provider.rounds();
        assert_eq!(rounds[0], 0.2);
        assert!(gaps(&rounds).iter().all(|gap| *gap == every), "{rounds:?}");
        assert!(rounds.last().unwrap() + every > HOUR, "{grants:?}");
        // Each of them was signed once.
        assert_eq!(provider.signed(), rounds.len());
        assert_eq!(states(&world), [Ready], "{grants:?}");
        world.no_event();
    }
}

#[test]
fn what_a_provider_reads() {
    let text = |value: &str| Some(value.into());
    for (domain, from_user, port, ours, target) in [
        (
            None,
            None,
            None,
            "0733334444@203.0.113.10",
            "sip:203.0.113.10",
        ),
        (
            None,
            None,
            Some(5070),
            "0733334444@203.0.113.10",
            "sip:203.0.113.10:5070",
        ),
        (
            text("example.invalid"),
            None,
            None,
            "0733334444@example.invalid",
            "sip:example.invalid",
        ),
        (
            text("example.invalid"),
            text("trunk 7"),
            Some(5070),
            "trunk%207@example.invalid",
            "sip:example.invalid",
        ),
    ] {
        let line = Trunk {
            domain,
            from_user,
            port,
            ..signs_in()
        };
        let mut world = world(vec![line]);
        world.wait(1.0);
        let at = format!("1/203.0.113.10:{}", port.unwrap_or(5060));
        let first = world.got_all(&at, &["REGISTER", "REGISTER"]).remove(0);
        let tag = first.tag("From").to_owned();
        let expected = |n: u32, more: &str| {
            format!(
                "REGISTER {target} SIP/2.0\r\n\
                 Via: SIP/2.0/UDP {PUBLIC}:5062;rport;branch=z9hG4bK{tag}-{n}\r\n\
                 Max-Forwards: 70\r\n\
                 From: <sip:{ours}>;tag={tag}\r\n\
                 To: <sip:{ours}>\r\n\
                 Call-ID: {tag}@rusterisk\r\n\
                 CSeq: {n} REGISTER\r\n\
                 User-Agent: Rusterisk\r\n\
                 Contact: <sip:rusterisk@{PUBLIC}:5062>\r\n\
                 Expires: 120\r\n\
                 {more}Content-Length: 0\r\n\r\n"
            )
        };
        assert_eq!(first.text, expected(1, ""));
        let challenge = "401 No\r\nWWW-Authenticate: Digest realm=\"a\", nonce=\"b\"";
        world.send(&at, &reply(&first, challenge));
        let second = world.got_one(&at, "REGISTER");
        let signature = second.header("Authorization");
        assert!(
            signature.contains(&format!("uri=\"{target}\"")),
            "{signature}"
        );
        let signature = format!("Authorization: {signature}\r\n");
        assert_eq!(second.text, expected(2, &signature));
    }
}

#[test]
fn a_provider_can_want_more_time() {
    let (mut world, mut provider) = (world(vec![signs_in()]), Provider::new());
    (provider.at_least, provider.grants) = (300, None);
    provider.goes_on(&mut world, 400.0);
    let requests = provider.requests();
    let what = requests.iter().map(|(_, _, got)| {
        let is_signed = !got.all("Authorization").is_empty();
        (got.header("Expires"), is_signed)
    });
    let what: Vec<_> = what.collect();
    // After that it asks for the right time at once.
    let again = [("300", false), ("300", true)];
    let expected = [&[("120", false)][..], &again, &again, &again].concat();
    assert_eq!(what, expected);
    assert_eq!(states(&world), [Ready]);

    // It wants more than we ask for, or does not say what.
    for says in [
        "423 No\r\nMin-Expires: 3601",
        "423 No\r\nMin-Expires: 120",
        "423 No\r\nMin-Expires: 99999999999999999999",
        "423 No",
    ] {
        let (mut world, mut provider) = (self::world(vec![signs_in()]), Provider::new());
        provider.says(says);
        provider.goes_on(&mut world, 50.0);
        assert_eq!(provider.requests().len(), 1, "{says}");
        assert_eq!(states(&world), [SignInFailed], "{says}");
        assert_eq!(look(&world).why_failed.as_deref(), Some("it said 423"));
    }
}

/// Some providers shut an address out after a few of these, and with it the calls for help.
#[test]
fn a_wrong_password_is_tried_less_and_less() {
    let lines = Lines::default();
    let wrong = Secret::parse("not this one").unwrap();
    with_log(&lines, || {
        let line = with_password(TrunkPassword::This(wrong));
        let (mut world, mut provider) = (world(vec![line]), Provider::new());
        provider.goes_on(&mut world, DAY);
        let rounds = provider.rounds();
        are_about(&gaps(&rounds), &[60.0, 120.0, 240.0, 480.0, 600.0]);
        assert!(rounds.len() <= 150, "{}", rounds.len());
        // Each of them once with a signature.
        assert_eq!(provider.signed(), rounds.len());
        assert_eq!(states(&world), [SignInFailed]);
        let why = "it said 401 to our name and password";
        assert_eq!(look(&world).why_failed.as_deref(), Some(why));

        // The right one is tried at once.
        changes(&mut world, vec![signs_in()]);
        provider.goes_on(&mut world, 1.0);
        assert_eq!(states(&world), [SignInFailed, Ready]);
        assert_eq!(look(&world).why_failed, None);
    });
    let said = lines.lock().unwrap().join("");
    assert!(said.contains("a phone line cannot sign in"), "{said}");
    for secret in [PASSWORD, "not this one", "response="] {
        assert!(!said.contains(secret), "{said}");
    }
}

#[test]
fn how_long_it_waits_after_each_kind_of_no() {
    let no = [60.0, 120.0, 240.0, 480.0, 600.0];
    let no_time = [5.0, 10.0, 20.0, 40.0, 60.0];
    for (says, expected) in [
        ("403 Forbidden", &no[..]),
        ("302 Moved", &no),
        ("600 Busy", &no),
        // It wants a signature and does not say which, or one that we cannot make.
        ("401 No", &no),
        ("407 No\r\nProxy-Authenticate: Basic realm=\"a\"", &no),
        ("503 Busy", &no_time),
        ("500 Broken", &no_time),
        ("480 Later", &no_time),
        // The longer one of the two counts.
        ("503 Busy\r\nRetry-After: 1", &no_time),
        (
            "503 Busy\r\nRetry-After: 30 (soon)",
            &[30.0, 30.0, 30.0, 40.0, 60.0],
        ),
        ("503 Busy\r\nRetry-After: 99999999999999999999", &[600.0]),
    ] {
        let (mut world, mut provider) = (world(vec![signs_in()]), Provider::new());
        provider.says(says);
        provider.goes_on(&mut world, HOUR);
        are_about(&gaps(&provider.rounds()), expected);
        assert_eq!(provider.signed(), 0, "{says}");
        assert_eq!(states(&world), [SignInFailed], "{says}");
    }
}

/// What it has said before still holds.
#[test]
fn a_line_stays_signed_in_while_its_provider_has_no_time() {
    let (mut world, mut provider) = (world(vec![signs_in()]), Provider::new());
    provider.grants = Some(300);
    provider.goes_on(&mut world, 1.0);
    provider.says("503 Busy");
    provider.goes_on(&mut world, 290.0);
    assert_eq!(states(&world), [Ready]);
    provider.goes_on(&mut world, 70.0);
    assert_eq!(states(&world), [Ready, SignInFailed]);
    provider.says.clear();
    provider.goes_on(&mut world, 70.0);
    assert_eq!(states(&world), [Ready, SignInFailed, Ready]);
}

#[test]
fn a_packet_that_gets_lost_does_not_matter() {
    let (mut world, mut provider) = (world(vec![signs_in()]), Provider::new());
    provider.loses = 1;
    // The last round comes to its end as well.
    provider.goes_on(&mut world, HOUR + 5.0);
    assert_eq!(states(&world), [Ready]);
    // Three copies of each, and nothing but those.
    for (_, _, got) in provider.requests() {
        assert_eq!(provider.copies[&got.text], 3, "{}", got.text);
    }
    assert_eq!(provider.signed(), provider.rounds().len());
}

/// Whatever a provider says for an hour, we do not ask it without a wait.
#[test]
fn nothing_makes_a_line_ask_without_end() {
    type Change = fn(&mut Provider);
    let kinds: [(&str, Change); 5] = [
        ("stale", |it| it.is_always_stale = true),
        ("too short", |it| it.at_least = 10_000),
        ("for no time", |it| it.grants = Some(0)),
        ("for a second", |it| it.grants = Some(1)),
        ("wrong", |it| it.password = "another"),
    ];
    for (kind, change) in kinds {
        let (mut world, mut provider) = (world(vec![signs_in()]), Provider::new());
        change(&mut provider);
        provider.goes_on(&mut world, HOUR);
        let rounds = provider.rounds().len();
        assert!(rounds <= 180, "{kind}: {rounds}");
        // One without a signature, and at most two with one.
        assert!(provider.signed() <= 2 * rounds, "{kind}");
        for copies in provider.copies.values() {
            assert_eq!(*copies, 1, "{kind}");
        }
    }
}

#[test]
fn a_reply_that_nobody_waits_for_changes_nothing() {
    let mut world = world(vec![signs_in()]);
    world.wait(0.3);
    let register = world.got_one(PROVIDER, "REGISTER");
    let challenge = "401 No\r\nWWW-Authenticate: Digest realm=\"a\", nonce=\"b\"";
    let right = reply(&register, challenge);
    let branch = register.header("Via").split("branch=").nth(1).unwrap();
    for (at, wrong) in [
        (PROVIDER, right.replace(branch, "z9hG4bKsomebody-1")),
        (PROVIDER, right.replace(branch, "somebody")),
        (PROVIDER, right.replace("1 REGISTER", "1 OPTIONS")),
        // It is only on its way.
        (PROVIDER, reply(&register, "100 Trying")),
        ("1/198.51.100.99:5060", right.clone()),
        ("2/203.0.113.10:5060", right.clone()),
        (ANNA_AT, right.clone()),
    ] {
        world.send(at, &wrong);
        world.nothing_went_out();
    }
    assert_eq!(states(&world), []);
    // Another machine of the provider can say it.
    world.send(SECOND, &right);
    world.got_one(PROVIDER, "REGISTER");
    // And nobody can say it twice, or later.
    world.send(PROVIDER, &right);
    world.nothing_went_out();
    world.wait(9.0);
    world.packets.clear();
    world.send(PROVIDER, &right);
    world.nothing_went_out();
}

/// Or the machine may be a copy of the one that signs in. Both are only asked.
#[test]
fn a_line_that_may_not_sign_in_is_only_asked() {
    let copy = world_with(vec![signs_in()], false, Box::new(Repeatable::new(7)));
    let without = world(vec![with_password(TrunkPassword::Kept)]);
    for (mut world, why, held_back) in [
        (without, "its password is missing", false),
        (copy, "this machine may be a copy", true),
    ] {
        let mut provider = Provider::new();
        provider.goes_on(&mut world, HOUR);
        let requests = provider.requests();
        assert!(requests.iter().all(|(_, _, got)| got.what() == "OPTIONS"));
        assert_eq!(requests.len(), 120, "{why}");
        assert_eq!(states(&world), [SignInFailed]);
        let look = look(&world);
        assert_eq!(look.why_failed.as_deref(), Some(why));
        assert_eq!(look.held_back, held_back);
        assert_eq!(world.small, []);

        // It never was signed in, so it does not sign out.
        world.act(|sip, now, out| sip.sign_lines_out(now, out));
        world.nothing_went_out();
        assert_eq!(world.sip.lines_leaving(), 0);
    }
}

/// The disk says which machine this is, and can take a while for that.
#[test]
fn a_line_signs_in_as_soon_as_it_may() {
    for waits in [0.0, 10.0, 100.0] {
        let mut world = world_with(vec![signs_in()], false, Box::new(Repeatable::new(7)));
        let mut provider = Provider::new();
        provider.goes_on(&mut world, waits);
        let requests = provider.requests();
        assert!(requests.iter().all(|(_, _, got)| got.what() == "OPTIONS"));
        world.act(|sip, now, _| sip.may_sign_in(now, true));
        // The question from the start can still be open.
        let most = if waits == 0.0 { 31.0 } else { 1.0 };
        provider.goes_on(&mut world, most);
        assert_eq!(look(&world).state, Ready, "{waits}");
        assert!(!look(&world).held_back);

        // Whoever says so again changes nothing.
        let next = world.sip.next_due();
        world.act(|sip, now, _| sip.may_sign_in(now, true));
        assert_eq!(world.sip.next_due(), next);
    }
}

/// The site can have changed while somebody looked for the name.
#[test]
fn what_was_found_for_another_server_does_not_count() {
    let mut world = world(vec![Trunk {
        server: "sip.example.net".into(),
        ..signs_in()
    }]);
    for (server, port, line) in [
        ("sip.example.com", None, 1),
        ("sip.example.net", Some(5070), 1),
        ("sip.example.net", None, 2),
    ] {
        let found = LineAt {
            line: TrunkId(line),
            port,
            ..found(server, &[PROVIDER])
        };
        world.act(|sip, now, _| sip.line_is_at(now, &found));
        assert_eq!(world.sip.lines_at(), []);
    }
    let found = found("SIP.example.net", &[PROVIDER]);
    world.act(|sip, now, _| sip.line_is_at(now, &found));
    assert_eq!(world.sip.lines_at().len(), 1);
}

#[test]
fn a_router_keeps_the_way_open_to_a_line_that_is_signed_in() {
    let lines = vec![
        signs_in(),
        Trunk {
            id: TrunkId(2),
            our_port: 5063,
            ..line()
        },
    ];
    let (mut world, mut provider) = (world(lines), Provider::new());
    provider.there.push("2/203.0.113.10:5060");
    provider.goes_on(&mut world, 600.0);
    let times: Vec<f64> = world.small.iter().map(|(at, _)| since_start(*at)).collect();
    // Each time that it signs in is as good as such a packet.
    assert!(times.len() >= 15, "{times:?}");
    assert!(
        gaps(&times).iter().all(|gap| (20.0..=30.0).contains(gap)),
        "{times:?}"
    );
    assert!(world.small.iter().all(|(_, to)| *to == path(PROVIDER)));
    // Nobody is there any more, so nothing has to stay open.
    provider.there.clear();
    provider.goes_on(&mut world, 60.0);
    world.small.clear();
    provider.goes_on(&mut world, 600.0);
    assert_eq!(world.small, []);
}

#[test]
fn lines_begin_a_little_apart_and_have_names_of_their_own() {
    let line = |n: u16| Trunk {
        id: TrunkId(n.into()),
        our_port: 5061 + n,
        ..signs_in()
    };
    let mut world = world((1..=5).map(line).collect());
    let mut names = BTreeSet::new();
    for n in 1..=5 {
        world.wait(0.2);
        let at = format!("{n}/203.0.113.10:5060");
        let new = world.packets.drain(..).filter(|(to, _)| *to == path(&at));
        let new: Vec<Got> = new.map(|(_, got)| got).collect();
        assert_eq!(new.len(), 1, "{n}");
        names.insert(new[0].header("Call-ID").to_owned());
    }
    assert_eq!(names.len(), 5);
}

#[test]
fn what_the_status_says_of_a_line() {
    let (mut world, mut provider) = (world(vec![signs_in()]), Provider::new());
    assert_eq!(world.sip.lines(), []);
    provider.goes_on(&mut world, 1.0);
    assert!(!look(&world).signed_in_elsewhere);
    // What the provider sees, and who else is signed in with the same name.
    let ours = format!("<sip:rusterisk@{PUBLIC}:5062>");
    let says = "200 OK\r\nContact: <sip:old@192.0.2.77>;expires=60\r\nContact: ";
    provider.says(&format!("{says}{ours};expires=60"));
    provider.goes_on(&mut world, 30.0);
    let (_, _, register) = provider.heard.last().unwrap();
    assert!(look(&world).signed_in_elsewhere);
    assert_eq!(look(&world).seen_at, SeenAt::default());
    let via = register.header("Via").to_owned();
    let seen = via.replace(";rport;", ";received=192.0.2.5;rport=1024;");
    // Until the first copy of the next one is there.
    while world.packets.is_empty() {
        world.wait(0.4);
    }
    let register = world.got_one(PROVIDER, "REGISTER");
    let own = register.header("Via").to_owned();
    let branch = own.split("branch=").nth(1).unwrap();
    let seen = format!("{}branch={branch}", seen.split("branch=").next().unwrap());
    let yes = format!("200 OK\r\nContact: {ours};expires=60");
    world.send(PROVIDER, &reply(&register, &yes).replace(&own, &seen));
    let look = look(&world);
    assert!(!look.signed_in_elsewhere);
    assert_eq!(look.seen_at.address, Some("192.0.2.5".parse().unwrap()));
    assert_eq!(look.seen_at.port, Some(1024));
    assert_eq!(look.state, Ready);
    assert_eq!(since_start(look.since), 0.2);
}

#[test]
fn a_new_address_of_ours_is_told_at_once() {
    let (mut world, mut provider) = (world(vec![signs_in()]), Provider::new());
    provider.grants = Some(3600);
    provider.goes_on(&mut world, 10.0);
    let before = provider.requests().len();
    // The same one changes nothing.
    world.is_reached_at(Some(PUBLIC.parse().unwrap()));
    provider.goes_on(&mut world, 10.0);
    assert_eq!(provider.requests().len(), before);
    world.is_reached_at(Some("198.51.100.8".parse().unwrap()));
    provider.goes_on(&mut world, 1.0);
    assert_eq!(provider.requests().len(), before + 2);
    let there: Vec<&str> = provider.contacts.keys().map(String::as_str).collect();
    let both = [
        "<sip:rusterisk@198.51.100.7:5062>",
        "<sip:rusterisk@198.51.100.8:5062>",
    ];
    assert_eq!(there, both);
    // The old one there is nobody else.
    assert!(!look(&world).signed_in_elsewhere);
    assert_eq!(states(&world), [Ready]);
}

// Several addresses.

#[test]
fn the_next_address_takes_a_line_when_one_is_silent() {
    let (mut world, mut provider) = (world(vec![by_name(signs_in())]), Provider::new());
    provider.goes_on(&mut world, 60.0);
    assert_eq!(states(&world), [NoAddress]);
    assert_eq!(provider.heard.len(), 0);
    is_at(&mut world, &[PROVIDER, SECOND]);
    provider.grants = Some(3600);
    provider.goes_on(&mut world, 1.0);
    assert_eq!(states(&world), [NoAddress, Ready]);
    provider.there = vec![SECOND];
    provider.goes_on(&mut world, 310.0);
    let (_, last, _) = provider.heard.last().unwrap();
    assert_eq!(*last, path(SECOND));
    // The one that took it stays the first.
    provider.there.push(PROVIDER);
    provider.heard.clear();
    provider.goes_on(&mut world, HOUR);
    assert!(provider.heard.iter().all(|(_, at, _)| *at == path(SECOND)));
    assert_eq!(states(&world), [NoAddress, Ready]);
}

#[test]
fn an_address_that_has_no_time_makes_way_for_the_next_one() {
    let (mut world, mut provider) = (world(vec![by_name(signs_in())]), Provider::new());
    provider.there.push(SECOND);
    provider.says("503 Busy");
    is_at(&mut world, &[PROVIDER, SECOND]);
    provider.goes_on(&mut world, 1.0);
    assert_eq!(states(&world), [Ready]);
    provider.heard.clear();
    provider.goes_on(&mut world, 100.0);
    assert!(provider.heard.iter().all(|(_, at, _)| *at == path(SECOND)));
}

#[test]
fn a_provider_that_is_gone_is_noticed_soon() {
    let (mut world, mut provider) = (world(vec![signs_in()]), Provider::new());
    provider.grants = Some(3600);
    provider.goes_on(&mut world, 1.0);
    provider.there.clear();
    provider.heard.clear();
    provider.goes_on(&mut world, 359.0);
    assert_eq!(states(&world), [Ready, NoReply]);
    provider.goes_on(&mut world, HOUR);
    assert_eq!(states(&world), [Ready, NoReply]);
    // 8 seconds of each of them are the time in which it could reply.
    let gaps: Vec<f64> = gaps(&provider.rounds())
        .iter()
        .map(|gap| gap - 8.0)
        .collect();
    are_about(&gaps, &[5.0, 10.0, 20.0, 40.0, 60.0]);
    provider.there.push(PROVIDER);
    provider.goes_on(&mut world, 75.0);
    assert_eq!(states(&world), [Ready, NoReply, Ready]);

    // One round without a reply says nothing about a line that was there.
    provider.there.clear();
    let (since, ..) = *world.states.last().unwrap();
    let is_silent_until = since + Duration::from_millis(308_100);
    let left = is_silent_until - world.now;
    provider.goes_on(&mut world, left.as_secs_f64());
    provider.there.push(PROVIDER);
    provider.goes_on(&mut world, 60.0);
    assert_eq!(states(&world), [Ready, NoReply, Ready]);
}

/// Nobody signs what a name server says. So whoever is outside of the networks of the line gets
/// nothing to try passwords on, and cannot say that all is well.
#[test]
fn somebody_outside_of_the_networks_gets_no_signature() {
    let challenge = "401 No\r\nWWW-Authenticate: Digest realm=\"a\", nonce=\"b\"";
    for says in [
        challenge,
        "407 No\r\nProxy-Authenticate: Digest realm=\"a\", nonce=\"b\"",
        "200 OK\r\nExpires: 3600",
        "423 No\r\nMin-Expires: 300",
        "503 Busy",
        "403 No",
    ] {
        let (mut world, mut provider) = (world(vec![by_name(signs_in())]), Provider::new());
        provider.there = vec![OUTSIDE];
        provider.says = vec![(OUTSIDE, says.into())];
        is_at(&mut world, &[OUTSIDE, PROVIDER, SECOND]);
        // First both of the others, 8 seconds each.
        provider.goes_on(&mut world, 16.0);
        assert!(provider.heard.iter().all(|(_, at, _)| *at != path(OUTSIDE)));
        provider.goes_on(&mut world, HOUR);
        let requests = provider.requests();
        let outside = requests.iter().filter(|(_, at, _)| *at == path(OUTSIDE));
        assert!(outside.count() > 10, "{says}");
        assert_eq!(provider.signed(), 0, "{says}");
        assert_eq!(states(&world), [SignInFailed], "{says}");
        let why = "it replies from outside of its networks";
        assert_eq!(look(&world).why_failed.as_deref(), Some(why));
        assert_eq!(world.small, []);
        world.act(|sip, now, out| sip.sign_lines_out(now, out));
        assert!(world.packets.iter().all(|(at, _)| *at != path(OUTSIDE)));
    }
}

/// A first request has no signature, so it can have got to a machine outside of the networks, and
/// no reply has come yet. A goodbye would be signed as soon as that machine asked for it.
#[test]
fn no_goodbye_goes_to_a_place_outside_of_the_networks() {
    let (mut world, mut provider) = (world(vec![by_name(signs_in())]), Provider::new());
    provider.there.clear();
    is_at(&mut world, &[OUTSIDE]);
    provider.goes_on(&mut world, 1.0);
    let asked: Vec<Path> = provider.requests().iter().map(|(_, at, _)| *at).collect();
    assert_eq!(asked, [path(OUTSIDE)]);
    world.act(|sip, now, out| sip.sign_lines_out(now, out));
    world.nothing_went_out();
    assert_eq!(world.sip.lines_leaving(), 0);
}

/// A 403 to a call can be about its number. From a provider that does not let the line sign in
/// either, it is about our password, and each further call would be one more wrong password.
#[test]
fn a_403_to_a_signed_call_is_about_us_while_the_line_cannot_sign_in() {
    let (mut world, mut provider) = (world(vec![signs_in()]), Provider::new());
    provider.password = "another word";
    provider.goes_on(&mut world, 1.0);
    assert_eq!(states(&world), [SignInFailed]);
    assert!(is_signed(&mut world, leg(1), mobile(), "403 Forbidden"));
    assert!(!is_signed(&mut world, leg(2), mobile(), "403 Forbidden"));
    // One for help never waits.
    assert!(is_signed(
        &mut world,
        urgent(1),
        help("000"),
        "403 Forbidden"
    ));
}

// A line that does not sign in.

#[test]
fn whatever_a_line_replies_to_a_question_it_is_there() {
    for says in [
        "200 OK",
        "403 Forbidden",
        "500 Broken",
        "401 No",
        "486 Busy",
    ] {
        let (mut world, mut provider) = (world(vec![line()]), Provider::new());
        provider.says(says);
        provider.goes_on(&mut world, 600.0);
        assert_eq!(states(&world), [Ready], "{says}");
        let rounds = provider.rounds();
        assert!(gaps(&rounds).iter().all(|gap| *gap == 30.0), "{rounds:?}");
        assert_eq!(rounds[0], 0.2);
        assert_eq!(world.small, []);
    }
}

#[test]
fn what_a_line_is_asked() {
    let without_register = |mut line: Trunk| {
        line.sign_in.as_mut().unwrap().register = false;
        line
    };
    let ours = format!("sip:0733334444@{PUBLIC}");
    let at_provider = "sip:0733334444@203.0.113.10";
    for (line, ours) in [
        (line(), &*ours),
        (without_register(signs_in()), at_provider),
    ] {
        let mut world = world(vec![line]);
        world.wait(0.3);
        let question = world.got_one(PROVIDER, "OPTIONS");
        let tag = question.tag("From");
        let expected = format!(
            "OPTIONS sip:203.0.113.10 SIP/2.0\r\n\
             Via: SIP/2.0/UDP {PUBLIC}:5062;rport;branch=z9hG4bK{tag}-1\r\n\
             Max-Forwards: 70\r\n\
             From: <{ours}>;tag={tag}\r\n\
             To: <sip:203.0.113.10>\r\n\
             Call-ID: {tag}@rusterisk\r\n\
             CSeq: 1 OPTIONS\r\n\
             User-Agent: Rusterisk\r\n\
             Contact: <sip:rusterisk@{PUBLIC}:5062>\r\n\
             Accept: application/sdp\r\n\
             Content-Length: 0\r\n\r\n"
        );
        assert_eq!(question.text, expected);
    }
}

#[test]
fn a_line_is_gone_after_two_questions_without_a_reply() {
    let (mut world, mut provider) = (world(vec![line()]), Provider::new());
    provider.goes_on(&mut world, 35.0);
    provider.there.clear();
    // The next one goes out after 60.2 seconds, and the one after it 30 seconds later.
    provider.goes_on(&mut world, 63.0);
    assert_eq!(states(&world), [Ready]);
    provider.goes_on(&mut world, 1.0);
    assert_eq!(states(&world), [Ready, NoReply]);
    provider.there.push(PROVIDER);
    provider.goes_on(&mut world, 30.0);
    assert_eq!(states(&world), [Ready, NoReply, Ready]);
    // One lost packet is not enough.
    provider.loses = 1;
    provider.goes_on(&mut world, HOUR);
    assert_eq!(states(&world), [Ready, NoReply, Ready]);

    // One that has never replied was never there.
    let mut world = self::world(vec![line()]);
    world.wait(8.1);
    assert_eq!(states(&world), []);
    world.wait(0.2);
    assert_eq!(states(&world), [NoReply]);
}

#[test]
fn a_reply_in_a_call_says_as_well_that_a_line_is_there() {
    let mut world = world(vec![line()]);
    world.wait(20.0);
    assert_eq!(states(&world), [NoReply]);
    world.packets.clear();
    call_out(&mut world, urgent(1), 1, help("000"));
    let invite = world.got_one(PROVIDER, "INVITE");
    assert_eq!(states(&world), [NoReply]);
    world.send(PROVIDER, &invite.reply("100 Trying", "", ""));
    assert_eq!(states(&world), [NoReply, Ready]);
}

// Signing out.

#[test]
fn a_line_signs_out_when_the_engine_stops() {
    let (mut world, mut provider) = (world(vec![signs_in()]), Provider::new());
    // Somebody else has signed in with the same name, and stays.
    let other = "<sip:other@192.0.2.77>".to_owned();
    provider.contacts.insert(other.clone(), Duration::MAX);
    provider.goes_on(&mut world, 10.0);
    assert_eq!(provider.contacts.len(), 2);
    provider.heard.clear();
    world.act(|sip, now, out| sip.sign_lines_out(now, out));
    assert_eq!(world.sip.lines_leaving(), 1);
    provider.reads(&mut world);
    assert_eq!(world.sip.lines_leaving(), 0);
    let left: Vec<&String> = provider.contacts.keys().collect();
    assert_eq!(left, [&other]);
    let requests = provider.requests();
    assert_eq!(requests.len(), 2);
    let ours = format!("<sip:rusterisk@{PUBLIC}:5062>");
    for (_, _, got) in requests {
        assert_eq!(got.header("Contact"), ours);
        assert_eq!(got.header("Expires"), "0");
    }
    // And that is all.
    provider.goes_on(&mut world, HOUR);
    assert_eq!(provider.requests().len(), 2);
    assert_eq!(world.sip.next_due(), None);
}

#[test]
fn nobody_waits_for_a_provider_that_does_not_reply_to_a_goodbye() {
    // Its first request may have got there, although no reply has come.
    for is_signed_in in [true, false] {
        let (mut world, mut provider) = (world(vec![signs_in()]), Provider::new());
        if !is_signed_in {
            provider.there.clear();
        }
        provider.goes_on(&mut world, 1.0);
        provider.there.clear();
        provider.heard.clear();
        world.act(|sip, now, out| sip.sign_lines_out(now, out));
        provider.goes_on(&mut world, 7.9);
        assert_eq!(world.sip.lines_leaving(), 1);
        provider.goes_on(&mut world, 0.2);
        assert_eq!(world.sip.lines_leaving(), 0);
        assert_eq!(provider.requests().len(), 1);
        assert_eq!(world.sip.next_due(), None);
    }
}

#[test]
fn a_line_that_goes_from_the_site_signs_out() {
    let elsewhere = Trunk {
        id: TrunkId(1),
        our_port: 5064,
        ..signs_in()
    };
    for (lines, signs_in_again) in [(vec![], false), (vec![elsewhere], true)] {
        let (mut world, mut provider) = (world(vec![signs_in()]), Provider::new());
        provider.there.push("3/203.0.113.10:5060");
        provider.goes_on(&mut world, 1.0);
        changes(&mut world, lines);
        let bye = world.packets.front().unwrap().1.clone();
        assert_eq!(bye.header("Expires"), "0");
        // Its port still knows the replies, although it is in no site any more.
        provider.goes_on(&mut world, 1.0);
        let there: Vec<&str> = provider.contacts.keys().map(String::as_str).collect();
        match signs_in_again {
            true => assert_eq!(there, [format!("<sip:rusterisk@{PUBLIC}:5064>")]),
            false => assert_eq!(there, [""; 0]),
        }
        assert_eq!(world.sip.lines_leaving(), 0);
        // After that it is closed.
        world.act(|sip, now, out| sip.due(now, out));
        assert_eq!(dropped(&world, PROVIDER), 0);
        world.send(PROVIDER, &reply(&bye, "200 OK"));
        assert_eq!(dropped(&world, PROVIDER), 1);
    }
}

#[test]
fn a_line_with_another_word_or_limit_stays_signed_in() {
    let word = Secret::parse("another word").unwrap();
    let more_calls = Trunk {
        calls: 9,
        ..signs_in()
    };
    for (line, password, asks) in [
        (with_password(TrunkPassword::This(word)), "another word", 2),
        (more_calls, PASSWORD, 2),
        // The same line changes nothing.
        (signs_in(), PASSWORD, 0),
    ] {
        let (mut world, mut provider) = (world(vec![signs_in()]), Provider::new());
        provider.goes_on(&mut world, 1.0);
        provider.heard.clear();
        changes(&mut world, vec![line]);
        world.nothing_went_out();
        provider.password = password;
        provider.goes_on(&mut world, 1.0);
        assert_eq!(provider.requests().len(), asks);
        let ends = provider
            .requests()
            .iter()
            .any(|(_, _, got)| got.header("Expires") == "0");
        assert!(!ends);
    }
}

// Faults of our own.

/// Breaks when it is told to.
pub struct Breaks(pub Repeatable, pub Arc<AtomicBool>);

impl Random for Breaks {
    fn fill(&mut self, bytes: &mut [u8]) {
        assert!(!self.1.load(Ordering::Relaxed), "it breaks on purpose");
        self.0.fill(bytes);
    }
}

#[test]
fn a_fault_in_a_line_stops_nothing_else() {
    let is_broken = Arc::new(AtomicBool::new(false));
    let random = Box::new(Breaks(Repeatable::new(7), Arc::clone(&is_broken)));
    let mut world = world_with(vec![signs_in()], true, random);
    let mut anna = Phone::anna();
    anna.register(&mut world);
    world.wait(0.3);
    world.packets.clear();
    is_broken.store(true, Ordering::Relaxed);
    // It is silent, and what comes then breaks.
    world.now = world.sip.next_due().unwrap();
    while world.now < Duration::from_secs(1008) {
        world.act(|sip, now, out| sip.due(now, out));
        world.now = world.sip.next_due().unwrap();
    }
    let out = breaks(&mut world, Out::default(), |sip, now, out| {
        sip.due(now, out)
    });
    // The status says so as well, whatever has broken.
    let is_silent = SignalEvent::Trunk {
        trunk: TrunkId(1),
        state: NoReply,
    };
    let told = Out {
        events: vec![is_silent.clone()],
        ..Out::default()
    };
    assert_eq!(out, told);
    world.hears(is_silent);
    is_broken.store(false, Ordering::Relaxed);
    world.packets.clear();
    let next = world.sip.next_due().unwrap();
    assert!(next > world.now, "it would spin");
    // The phone is still there, and the line is tried again.
    assert_eq!(world.phones().len(), 1);
    let mut provider = Provider::new();
    provider.goes_on(&mut world, limits::LINE_ASKED_EVERY.as_secs_f64());
    assert_eq!(states(&world).last(), Some(&Ready));
}
