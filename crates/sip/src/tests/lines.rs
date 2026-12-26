//! Calls out on a phone line.

use link::{NumberFormat, ShownIn, Trunk, TrunkPassword, TrunkSignIn, check, sample};
use types::{
    CallId, Dialled, FullNumber, OfferId, Presence, Refusal, Side, ToSend, TrunkId, limits,
};

use super::*;
use crate::message::ALLOW;

const OFFICE_HOST: &str = "192.168.1.2";
const PUBLIC: &str = "198.51.100.7";
/// The other end of the first line, and of one that is inside.
pub const PROVIDER: &str = "1/203.0.113.10:5060";
const ADAPTER: &str = "2/192.168.1.12:5060";
const NAME: &str = "Anna O'Brien";
/// As long as a real one.
const OFFER_TO_A_LINE: &str = "v=0\r\n\
    o=- 1766640000 1 IN IP4 198.51.100.7\r\n\
    s=-\r\n\
    c=IN IP4 198.51.100.7\r\n\
    t=0 0\r\n\
    m=audio 10518 RTP/AVP 8 0 101\r\n\
    a=rtpmap:8 PCMA/8000\r\n\
    a=rtpmap:0 PCMU/8000\r\n\
    a=rtpmap:101 telephone-event/8000\r\n\
    a=fmtp:101 0-15\r\n\
    a=ptime:20\r\n\
    a=sendrecv\r\n";

/// The line of the small site, but one that needs no sign-in.
pub fn line() -> Trunk {
    let line = sample::small().trunks.remove(0);
    Trunk {
        sign_in: None,
        ..line
    }
}

fn adapter() -> Trunk {
    Trunk {
        id: TrunkId(2),
        server: "192.168.1.12".into(),
        networks: vec!["192.168.1.12".parse().unwrap()],
        our_port: 5063,
        inside: true,
        ..line()
    }
}

/// The site of all these tests, with these lines.
pub fn with(lines: Vec<Trunk>) -> Arc<Site> {
    let mut site = Site::clone(&site(&[(ANNA, "anna's"), (BEN, "ben's")]));
    site.trunks = lines;
    Arc::new(site)
}

pub fn world(lines: Vec<Trunk>) -> World {
    let mut world = World::with(with(lines));
    world.is_reached_at(Some(PUBLIC.parse().unwrap()));
    world
}

fn number(number: &str) -> ToSend {
    ToSend::Number(FullNumber::parse(number).unwrap())
}

pub fn help(dialled: &str) -> ToSend {
    let dialled = Dialled::parse(dialled).unwrap();
    ToSend::Emergency(dialled.emergency().unwrap())
}

pub fn mobile() -> ToSend {
    number("+61491570156")
}

/// The leg of a call for help.
pub fn urgent(n: u64) -> LegId {
    let lane = Lane::Emergency;
    LegId { lane, ..leg(n) }
}

fn offered(world: &mut World, leg: LegId, line: u32, number: ToSend, offer: &str) {
    let trunk = TrunkId(line);
    world.order(SignalOrder::Call {
        leg,
        record: record(),
        to: Destination::Trunk { trunk, number },
        shown: Shown {
            number: Some("+61733335555".into()),
            name: Some(NAME.into()),
        },
        call: Some(CallId::generate(&mut Repeatable::new(3))),
        may_be_help: false,
        sdp: sdp(offer),
    });
}

pub fn call_out(world: &mut World, leg: LegId, line: u32, number: ToSend) {
    offered(world, leg, line, number, OFFER);
}

#[track_caller]
pub fn is_refused_at_once(world: &mut World, leg: LegId) {
    let (code, why) = (0, Refusal::Unavailable);
    assert_eq!(world.event(), SignalEvent::Refused { leg, code, why });
    world.nothing_went_out();
    world.no_leg_is_left();
}

/// The whole message, with a word in place of each part that is random.
fn whole(message: &Got) -> String {
    let (_, branch) = message.header("Via").split_once("branch=").unwrap();
    let (call, _) = message.header("Call-ID").split_once('@').unwrap();
    let text = message.text.replace(branch, "BRANCH");
    let text = text.replace(message.tag("From"), "TAG");
    text.replace(call, "CALL")
}

/// Why a provider must not read this. `World` asks for every message that goes out on a line.
///
/// `Supported` and `Require` are not among the headers. A provider that reads `timer`, `100rel` or
/// `replaces` there could rely on it, and we have none of them. Whoever adds a header here knows
/// that all providers will read it.
pub fn unfit(site: &Site, message: &Got) -> Option<String> {
    const HEADERS: [&str; 24] = [
        "Accept",
        "Allow",
        "Authorization",
        "CSeq",
        "Call-ID",
        "Contact",
        "Content-Length",
        "Content-Type",
        "Expires",
        "From",
        "Max-Forwards",
        "P-Asserted-Identity",
        "Privacy",
        "Proxy-Authorization",
        "Reason",
        "Record-Route",
        "Remote-Party-ID",
        "Retry-After",
        "Route",
        "Timestamp",
        "To",
        "Unsupported",
        "User-Agent",
        "Via",
    ];
    const METHODS: [&str; 6] = ["INVITE", "ACK", "CANCEL", "BYE", "OPTIONS", "REGISTER"];
    let text = &message.text;
    if message.what().starts_with(['5', '6']) {
        return Some(format!("the code {}", message.what()));
    }
    let (head, _) = text.split_once("\r\n\r\n").unwrap();
    let mut names = head.split("\r\n").skip(1).map(|line| {
        let (name, _) = line.split_once(": ").unwrap();
        name
    });
    if let Some(name) = names.find(|name| !HEADERS.contains(name)) {
        return Some(format!("the header {name}"));
    }
    let mut allowed = message
        .all("Allow")
        .into_iter()
        .flat_map(|all| all.split(", "));
    if let Some(method) = allowed.find(|method| !METHODS.contains(method)) {
        return Some(format!("that we take {method}"));
    }
    // Who calls is said once. After that, these are for phones, which show who has answered.
    let begins = message.what() == "INVITE" && !message.header("To").contains(";tag=");
    let shown = ["P-Asserted-Identity", "Remote-Party-ID", "Privacy"];
    if !begins && shown.iter().any(|name| !message.all(name).is_empty()) {
        return Some("who is at our end".into());
    }
    if text.contains(&record().to_string()) {
        return Some("the name of the call".into());
    }
    let is_told = |line: &&Trunk| {
        let password = match line.sign_in.as_ref().map(|it| &it.password) {
            Some(TrunkPassword::This(password)) => Some(password.expose()),
            Some(TrunkPassword::Kept) | None => None,
        };
        text.contains(line.name.as_str()) || password.is_some_and(|it| text.contains(it))
    };
    let line = site.trunks.iter().find(is_told)?;
    Some(format!("the name or the password of line {}", line.id))
}

#[test]
fn what_no_line_may_read() {
    let mut other = Trunk {
        name: DisplayName::parse("Old exchange").unwrap(),
        ..adapter()
    };
    other.sign_in = Some(TrunkSignIn {
        user: "office".into(),
        password: TrunkPassword::This(Secret::parse("a word of ours").unwrap()),
        register: true,
    });
    let site = with(vec![line(), other]);
    let mut world = world(vec![line()]);
    call_out(&mut world, leg(1), 1, mobile());
    let invite = world.got_one(PROVIDER, "INVITE");
    assert_eq!(unfit(&site, &invite), None);
    assert!(!invite.header("P-Asserted-Identity").is_empty());
    let user = "User-Agent: Rusterisk\r\n";
    for (old, new, why) in [
        (user, "Supported: timer\r\n", "the header Supported"),
        (
            user,
            "Supported: 100rel, replaces\r\n",
            "the header Supported",
        ),
        (user, "Require: 100rel\r\n", "the header Require"),
        (
            user,
            "Session-Expires: 1800\r\n",
            "the header Session-Expires",
        ),
        (
            user,
            "X-Rusterisk-Call: 1\r\n",
            "the header X-Rusterisk-Call",
        ),
        (
            user,
            "WWW-Authenticate: a\r\n",
            "the header WWW-Authenticate",
        ),
        ("Allow: ", "Allow: UPDATE, ", "that we take UPDATE"),
        ("REGISTER\r\n", "PRACK\r\n", "that we take PRACK"),
        ("INVITE sip", "BYE sip", "who is at our end"),
        (
            "INVITE sip:0491570156@203.0.113.10",
            "SIP/2.0 200",
            "who is at our end",
        ),
        (
            "INVITE sip:0491570156@203.0.113.10 SIP/2.0",
            "SIP/2.0 503 No",
            "the code 503",
        ),
        (">\r\nCall-ID", ">;tag=1\r\nCall-ID", "who is at our end"),
        (
            user,
            &*format!("User-Agent: {}\r\n", record()),
            "the name of the call",
        ),
        (
            user,
            "User-Agent: Old exchange\r\n",
            "the name or the password of line 2",
        ),
        (
            user,
            "User-Agent: a word of ours\r\n",
            "the name or the password of line 2",
        ),
    ] {
        let text = invite.text.replacen(old, new, 1);
        assert_ne!(text, invite.text, "{old}");
        assert_eq!(unfit(&site, &Got { text }).as_deref(), Some(why), "{new}");
    }
}

#[test]
fn what_a_line_gets() {
    // As each kind of line wants them: the number that is called, and the one that is shown.
    let numbers = [
        (
            mobile(),
            ["0491570156", "491570156", "61491570156", "+61491570156"],
            0,
        ),
        (
            number("+6421234567"),
            [
                "00116421234567",
                "00116421234567",
                "6421234567",
                "+6421234567",
            ],
            0,
        ),
        (help("000"), ["000"; 4], 1),
        (help("112"), ["000"; 4], 1),
        (help("106"), ["106"; 4], 1),
    ];
    let shown = [
        ["0733335555", "733335555", "61733335555", "+61733335555"],
        // Whoever calls for help shows the main number.
        ["0733334444", "733334444", "61733334444", "+61733334444"],
    ];
    let formats = [
        NumberFormat::National,
        NumberFormat::NationalWithoutZero,
        NumberFormat::International,
        NumberFormat::InternationalWithPlus,
    ];
    for shown_in in [
        ShownIn::Nowhere,
        ShownIn::From,
        ShownIn::AssertedIdentity,
        ShownIn::RemotePartyId,
    ] {
        for (n, sends) in formats.into_iter().enumerate() {
            for (called, written, main) in numbers.clone() {
                let mut world = world(vec![Trunk {
                    shown_in,
                    sends,
                    ..line()
                }]);
                let leg = match main {
                    0 => leg(1),
                    _ => urgent(1),
                };
                call_out(&mut world, leg, 1, called);
                let (called, shown) = (written[n], shown[main][n]);
                let shown = format!("<sip:{shown}@{PUBLIC}>");
                let more = match shown_in {
                    ShownIn::Nowhere | ShownIn::From => String::new(),
                    ShownIn::AssertedIdentity => format!("P-Asserted-Identity: {shown}\r\n"),
                    ShownIn::RemotePartyId => {
                        format!("Remote-Party-ID: {shown};party=calling;screen=yes;privacy=off\r\n")
                    }
                };
                let expected = format!(
                    "INVITE sip:{called}@203.0.113.10 SIP/2.0\r\n\
                     Via: SIP/2.0/UDP {PUBLIC}:5062;rport;branch=BRANCH\r\n\
                     Max-Forwards: 70\r\n\
                     From: \"{NAME}\" {shown};tag=TAG\r\n\
                     To: <sip:{called}@203.0.113.10>\r\n\
                     Call-ID: CALL@{PUBLIC}\r\n\
                     CSeq: 1 INVITE\r\n\
                     User-Agent: Rusterisk\r\n\
                     Contact: <sip:rusterisk@{PUBLIC}:5062>\r\n\
                     Allow: {ALLOW}\r\n\
                     {more}{}",
                    with_body(OFFER)
                );
                assert_eq!(whole(&world.got_one(PROVIDER, "INVITE")), expected);
            }
        }
    }
}

#[test]
fn a_line_can_have_a_domain_a_port_and_a_name() {
    let mut other = line();
    other.port = Some(5080);
    let (at, to) = ("1/203.0.113.10:5080", "<sip:000@203.0.113.10>");
    let calls = |line: &Trunk| {
        let mut world = world(vec![line.clone()]);
        call_out(&mut world, urgent(1), 1, help("000"));
        world.got_one(at, "INVITE")
    };
    let start = |invite: &Got| invite.start().to_owned();
    let from = |invite: &Got| {
        let (from, _) = invite.header("From").split_once(";tag=").unwrap();
        from.to_owned()
    };

    let invite = calls(&other);
    assert_eq!(start(&invite), "INVITE sip:000@203.0.113.10:5080 SIP/2.0");
    assert_eq!(invite.header("To"), to);

    other.domain = Some("voice.example.com".into());
    let invite = calls(&other);
    assert_eq!(start(&invite), "INVITE sip:000@voice.example.com SIP/2.0");
    assert_eq!(invite.header("To"), "<sip:000@voice.example.com>");
    let shown = format!("<sip:0733334444@{PUBLIC}>");
    assert_eq!(from(&invite), format!("\"{NAME}\" {shown}"));

    // The number stands elsewhere then.
    other.from_user = Some("line@7".into());
    let invite = calls(&other);
    assert_eq!(from(&invite), format!("\"{NAME}\" <sip:line%407@{PUBLIC}>"));
    assert_eq!(invite.header("P-Asserted-Identity"), shown);
    other.shown_in = ShownIn::From;
    assert_eq!(from(&calls(&other)), format!("\"{NAME}\" {shown}"));
}

/// Many providers know a line by its name in `From`, as they do when it signs in, and refuse every
/// call that has another one there.
#[test]
fn a_line_that_signs_in_has_its_name_at_the_provider() {
    let place = |domain: Option<&str>| domain.unwrap_or("203.0.113.10").to_owned();
    for (domain, from_user, shown_in, name) in [
        (None, None, ShownIn::AssertedIdentity, "line-7"),
        (None, None, ShownIn::RemotePartyId, "line-7"),
        (None, None, ShownIn::Nowhere, "line-7"),
        (None, None, ShownIn::From, "0733334444"),
        (Some("voice.example.com"), None, ShownIn::Nowhere, "line-7"),
        (Some("voice.example.com"), None, ShownIn::From, "0733334444"),
        (None, Some("office"), ShownIn::AssertedIdentity, "office"),
        (None, Some("office"), ShownIn::From, "0733334444"),
    ] {
        for register in [true, false] {
            let mut world = world(vec![Trunk {
                sign_in: Some(TrunkSignIn {
                    user: "line-7".into(),
                    password: TrunkPassword::Kept,
                    register,
                }),
                domain: domain.map(Into::into),
                from_user: from_user.map(Into::into),
                shown_in,
                ..line()
            }]);
            call_out(&mut world, urgent(1), 1, help("000"));
            let invite = world.got_one(PROVIDER, "INVITE");
            let (from, _) = invite.header("From").split_once(";tag=").unwrap();
            let host = place(domain);
            assert_eq!(from, format!("\"{NAME}\" <sip:{name}@{host}>"));
            let number = format!("<sip:0733334444@{host}>");
            let elsewhere = match shown_in {
                ShownIn::AssertedIdentity => invite.header("P-Asserted-Identity"),
                ShownIn::RemotePartyId => invite.header("Remote-Party-ID"),
                ShownIn::From | ShownIn::Nowhere => continue,
            };
            assert!(elsewhere.starts_with(&number), "{elsewhere}");
        }
    }
}

#[test]
fn a_hidden_caller_is_hidden_from_a_line_but_not_from_help() {
    let named = format!("\"{NAME}\" ");
    for (leg, called, name, before) in [
        (leg(1), mobile(), None, ""),
        (leg(1), mobile(), Some(NAME), ""),
        (urgent(1), help("000"), None, ""),
        (urgent(1), help("000"), Some(NAME), &*named),
    ] {
        let mut world = world(vec![line()]);
        let trunk = TrunkId(1);
        world.order(SignalOrder::Call {
            leg,
            record: record(),
            to: Destination::Trunk {
                trunk,
                number: called,
            },
            shown: Shown {
                number: None,
                name: name.map(Into::into),
            },
            call: None,
            may_be_help: false,
            sdp: sdp(OFFER),
        });
        let invite = world.got_one(PROVIDER, "INVITE");
        let (from, _) = invite.header("From").split_once(";tag=").unwrap();
        let main = format!("<sip:0733334444@{PUBLIC}>");
        if leg.lane == Lane::Emergency {
            assert_eq!(from, format!("{before}{main}"));
            assert_eq!(invite.header("P-Asserted-Identity"), main);
            assert_eq!(invite.all("Privacy"), [""; 0]);
        } else {
            assert_eq!(from, "\"Anonymous\" <sip:anonymous@anonymous.invalid>");
            assert_eq!(invite.header("Privacy"), "id");
            assert!(!invite.text.contains("0733334444"));
            assert!(!invite.text.contains(NAME));
        }
    }
}

// How often it goes out.

#[test]
fn a_silent_line_hears_a_call_for_help_more_often() {
    for (leg, called, times) in [
        (urgent(1), help("000"), &OFTEN[..]),
        (leg(1), mobile(), &SELDOM[..]),
    ] {
        let mut world = world(vec![line()]);
        call_out(&mut world, leg, 1, called);
        let first = world.got_one(PROVIDER, "INVITE");
        assert_eq!(world.repeats(1.0, PROVIDER), each(&times[..1], "INVITE"));
        world.wait(0.5);
        assert_eq!(world.got_one(PROVIDER, "INVITE"), first);
        let rest: Vec<f64> = times[2..].iter().map(|time| time - 1.5).collect();
        assert_eq!(world.repeats(70.0, PROVIDER), each(&rest, "INVITE"));
        let (code, why) = (0, Refusal::NoReply);
        assert_eq!(world.event(), SignalEvent::Refused { leg, code, why });
        world.no_leg_is_left();
    }
}

/// Rings for help on the line, and gives that up before anything has come back.
fn given_up() -> (World, Got) {
    let mut world = world(vec![line()]);
    call_out(&mut world, urgent(1), 1, help("000"));
    let invite = world.got_one(PROVIDER, "INVITE");
    world.wait(5.0);
    world.packets.clear();
    world.end(urgent(1), Cause::HungUp);
    world.nothing_went_out();
    (world, invite)
}

#[test]
fn a_call_for_help_that_is_given_up_does_not_go_out_again() {
    let (mut world, _) = given_up();
    assert_eq!(world.repeats(100.0, PROVIDER), []);
    world.no_event();
    world.no_leg_is_left();
    // An ordinary one does, so that it can be taken back.
    call_out(&mut world, leg(2), 1, mobile());
    let invite = world.got_one(PROVIDER, "INVITE");
    world.end(leg(2), Cause::HungUp);
    assert_eq!(world.repeats(1.0, PROVIDER), each(&SELDOM[..1], "INVITE"));
    world.send(PROVIDER, &invite.reply("180 Ringing", "p", ""));
    world.got_one(PROVIDER, "CANCEL");
}

/// Calls somebody on the line, who says nothing for so long that the call ends by itself.
fn run_out(leg: LegId, called: ToSend) -> (World, Got) {
    let mut world = world(vec![line()]);
    call_out(&mut world, leg, 1, called);
    let invite = world.got_one(PROVIDER, "INVITE");
    world.wait(32.0);
    world.packets.clear();
    let (code, why) = (0, Refusal::NoReply);
    assert_eq!(world.event(), SignalEvent::Refused { leg, code, why });
    (world, invite)
}

/// A call on a line that is over, and its `INVITE`.
type Ended = fn() -> (World, Got);

/// Whether we have ended it, or it has ended by itself.
#[test]
fn a_line_that_replies_late_is_told_that_the_call_is_over() {
    let ends: [(Ended, f64); 3] = [
        (given_up, 20.0),
        // The last copy has gone out half a second before the end.
        (|| run_out(urgent(1), help("000")), 0.4),
        (|| run_out(leg(1), mobile()), 0.4),
    ];
    for (ended, wait) in ends {
        for status in [
            "100 Trying",
            "180 Ringing",
            "183 Session Progress",
            "200 OK",
            "486 Busy Here",
        ] {
            let (mut world, invite) = ended();
            world.wait(wait);
            let body = if status == "200 OK" { ANSWER } else { "" };
            world.send(PROVIDER, &invite.reply(status, "p", body));
            match status {
                "200 OK" => {
                    let bye = world.got_all(PROVIDER, &["ACK", "BYE"]).remove(1);
                    world.send(PROVIDER, &bye.reply("200 OK", "p", ""));
                }
                "486 Busy Here" => {
                    world.got_one(PROVIDER, "ACK");
                }
                _ => {
                    let cancel = world.got_one(PROVIDER, "CANCEL");
                    assert_eq!(cancel.header("Via"), invite.header("Via"));
                    world.send(PROVIDER, &cancel.reply("200 OK", "p", ""));
                    let ended = invite.reply("487 Request Terminated", "p", "");
                    world.send(PROVIDER, &ended);
                    world.got_one(PROVIDER, "ACK");
                }
            }
            world.wait(60.0);
            world.nothing_went_out();
            world.no_event();
            world.no_leg_is_left();
        }
    }
}

/// Whoever refuses call after call pushes out none that still waits for something, its own or that
/// of a phone.
#[test]
fn of_what_is_left_of_calls_those_go_first_in_which_everything_is_said() {
    let mut world = world(vec![line()]);
    let hung_up = urgent(1);
    call_out(&mut world, hung_up, 1, help("000"));
    let invite = world.got_one(PROVIDER, "INVITE");
    world.send(PROVIDER, &invite.reply("200 OK", "p", ANSWER));
    world.got_one(PROVIDER, "ACK");
    assert!(matches!(world.event(), SignalEvent::Answered { .. }));
    world.end(hung_up, Cause::HungUp);
    let bye = world.got_one(PROVIDER, "BYE");

    let given_up = urgent(2);
    call_out(&mut world, given_up, 1, help("000"));
    let unanswered = world.got_one(PROVIDER, "INVITE");
    world.end(given_up, Cause::HungUp);

    let phone = Caller::calls(&mut world, "000");
    world.end(phone.leg, Cause::NoTrunk);
    let refused = world.got_one(ANNA_AT, "503");

    for n in 0..600 {
        call_out(&mut world, urgent(1000 + n), 1, help("000"));
        let invite = world.got_one(PROVIDER, "INVITE");
        world.send(PROVIDER, &invite.reply("486 Busy Here", "p", ""));
        world.got_one(PROVIDER, "ACK");
        assert!(matches!(world.event(), SignalEvent::Refused { .. }));
    }
    assert_eq!(world.sip.legs.iter().count(), limits::ENDED_CALLS);
    world.no_event();

    // Each of the three gets what it still needs.
    world.wait(0.5);
    let sent = Vec::from_iter(world.packets.drain(..));
    assert_eq!(sent.len(), 2, "{sent:?}");
    for again in [(path(PROVIDER), bye), (path(ANNA_AT), refused)] {
        assert!(sent.contains(&again), "{again:?}");
    }
    world.send(PROVIDER, &unanswered.reply("180 Ringing", "p", ""));
    world.got_one(PROVIDER, "CANCEL");
}

/// Everybody can say that it rings as often as they like. It counts once, and again with another
/// sound.
#[test]
fn the_exchange_hears_only_what_is_new_about_the_ringing() {
    let mut calls = Vec::new();
    for (leg, called) in [(urgent(1), help("000")), (leg(1), mobile())] {
        let mut world = world(vec![line()]);
        call_out(&mut world, leg, 1, called);
        let invite = world.got_one(PROVIDER, "INVITE");
        calls.push((world, leg, PROVIDER, invite));
    }
    let mut phones = World::new();
    let (leg, invite) = ring_ben(&mut phones, 1);
    calls.push((phones, leg, BEN_AT, invite));
    for (mut world, leg, at, invite) in calls {
        for (status, body, is_told) in [
            ("100 Trying", "", false),
            ("180 Ringing", "", true),
            ("180 Ringing", "", false),
            ("183 Session Progress", "", false),
            ("183 Session Progress", ANSWER, true),
            ("183 Session Progress", ANSWER, false),
            ("180 Ringing", ANSWER, false),
            ("183 Session Progress", "", false),
            ("180 Ringing", "", true),
            ("180 Ringing", "", false),
            ("183 Session Progress", ANSWER, true),
            ("183 Session Progress", ANSWER, false),
            ("183 Session Progress", OFFER, true),
            ("183 Session Progress", ANSWER, true),
        ] {
            world.send(at, &invite.reply(status, "p", body));
            let early = (!body.is_empty()).then(|| sdp(body));
            let told = is_told.then_some(SignalEvent::Rings { leg, early });
            world.events(&Vec::from_iter(told));
        }
        world.send(at, &invite.reply("200 OK", "p", ""));
        assert_eq!(world.event(), SignalEvent::Answered { leg, sdp: None });
    }
}

/// Each one is work for the exchange and for the sound. Whatever was said before, the one of the
/// answer counts.
#[test]
fn only_so_many_sounds_are_told_before_the_answer() {
    for rings_first in [false, true] {
        let (mut world, leg) = (world(vec![line()]), urgent(1));
        call_out(&mut world, leg, 1, help("000"));
        let invite = world.got_one(PROVIDER, "INVITE");
        if rings_first {
            world.send(PROVIDER, &invite.reply("180 Ringing", "p", ""));
            assert_eq!(world.event(), SignalEvent::Rings { leg, early: None });
        }
        let mut plays = false;
        for n in 0..1000 {
            let body = if n % 2 == 0 { OFFER } else { ANSWER };
            world.send(PROVIDER, &invite.reply("183 Progress", "p", body));
            let rings = SignalEvent::Rings {
                leg,
                early: Some(sdp(body)),
            };
            let is_told = n < limits::SOUNDS_BEFORE_ANSWER;
            world.events(&Vec::from_iter(is_told.then_some(rings)));
            plays |= is_told;
            // With one that only rings in between, they do not begin anew.
            if n % 3 == 0 {
                world.send(PROVIDER, &invite.reply("180 Ringing", "p", ""));
                let rings = SignalEvent::Rings { leg, early: None };
                world.events(&Vec::from_iter(plays.then_some(rings)));
                plays = false;
            }
        }
        world.send(PROVIDER, &invite.reply("200 OK", "p", OFFER));
        let sdp = Some(sdp(OFFER));
        assert_eq!(world.event(), SignalEvent::Answered { leg, sdp });
    }
}

// Which address of ours somebody is told.

/// A call to somebody with everything that can happen in it, and all that we have written.
fn whole_call(world: &mut World, at: &str, leg: LegId, call: impl FnOnce(&mut World)) -> Vec<Got> {
    let mut all = Vec::new();
    let mut take = |world: &mut World, what: &[&str]| {
        let got = world.got_all(at, what);
        all.extend(got.iter().cloned());
        got
    };
    call(world);
    let invite = take(world, &["INVITE"]).remove(0);
    let ok = invite.reply("200 OK", "p", ANSWER);
    world.send(at, &ok);
    let ack = take(world, &["ACK"]).remove(0);
    // It has not heard us.
    world.send(at, &ok);
    take(world, &["ACK"]);

    // We ask for something, and hear a yes and a no.
    for (n, status) in [(1, "200 OK"), (2, "488 Not Acceptable Here")] {
        let id = OfferId { by: Side::Us, n };
        let sdp = sdp(OFFER);
        world.order(SignalOrder::Offer { leg, id, sdp });
        let invite = take(world, &["INVITE"]).remove(0);
        world.send(at, &invite.reply(status, "", ANSWER));
        take(world, &["ACK"]);
    }
    world.order(SignalOrder::Ask { leg });
    let question = take(world, &["OPTIONS"]).remove(0);
    world.send(at, &question.reply("200 OK", "", ""));

    // Now they do.
    let (from, to, call_id) = (ack.header("To"), ack.header("From"), ack.header("Call-ID"));
    let (_, there) = at.split_once('/').unwrap_or(("", at));
    let says = |n: u32, method: &str, branch: &str, body: &str| {
        format!(
            "{method} sip:rusterisk@us SIP/2.0\r\n\
             Via: SIP/2.0/UDP {there};rport;branch=z9hG4bK{branch}{n}\r\n\
             From: {from}\r\nTo: {to}\r\nCall-ID: {call_id}\r\nCSeq: {n} {method}\r\n\
             Contact: <sip:p@{there}>\r\n{}",
            with_body(body)
        )
    };
    let id = |n| OfferId { by: Side::Them, n };
    world.send(at, &says(1, "INVITE", "a", OFFER));
    take(world, &["100"]);
    let answer = sdp(ANSWER);
    world.order(SignalOrder::Accept {
        leg,
        id: id(0),
        sdp: answer,
    });
    take(world, &["200"]);
    world.send(at, &says(1, "ACK", "b", ""));
    world.send(at, &says(2, "INVITE", "a", OFFER));
    take(world, &["100"]);
    world.order(SignalOrder::Reject {
        leg,
        id: id(1),
        why: types::Rejection::NotAcceptable,
    });
    take(world, &["488"]);
    world.send(at, &says(2, "ACK", "a", ""));
    world.send(at, &says(3, "OPTIONS", "a", ""));
    take(world, &["200"]);
    // Only phones can transfer a call, and they have to sign that.
    let is_line = [PROVIDER, ADAPTER].contains(&at);
    let refer = if is_line { "405" } else { "401" };
    for (n, method, reply) in [
        (4, "INFO", "405"),
        (5, "REFER", refer),
        (6, "NOTIFY", "405"),
    ] {
        world.send(at, &says(n, method, "a", ""));
        take(world, &[reply]);
    }
    world.end(leg, Cause::HungUp);
    let bye = take(world, &["BYE"]).remove(0);
    world.send(at, &bye.reply("200 OK", "", ""));
    world.wait(60.0);
    world.no_leg_is_left();
    world.events.clear();
    all
}

/// Everything that we write to somebody whom we call, and take back.
fn taken_back(world: &mut World, at: &str, leg: LegId, call: impl FnOnce(&mut World)) -> Vec<Got> {
    call(world);
    let mut all = world.got_all(at, &["INVITE"]);
    world.send(at, &all[0].reply("180 Ringing", "p", ""));
    world.end(leg, Cause::AnsweredElsewhere);
    all.extend(world.got_all(at, &["CANCEL"]));
    world.send(at, &all[1].reply("200 OK", "p", ""));
    let ended = all[0].reply("487 Request Terminated", "p", "");
    world.send(at, &ended);
    all.extend(world.got_all(at, &["ACK"]));
    world.wait(60.0);
    world.no_leg_is_left();
    world.events.clear();
    all
}

/// Each message has the right address wherever ours stands, and never the other one.
#[track_caller]
fn all_have(messages: &[Got], us: &str, other: &str) {
    for message in messages {
        let text = &message.text;
        assert!(!text.contains(other), "{other} in {text}");
        let is_request = !message.start().starts_with("SIP/2.0");
        if is_request {
            let via = message.header("Via");
            let expected = format!("SIP/2.0/UDP {us};rport;branch=");
            assert!(via.starts_with(&expected), "{text}");
        }
        let has_contact = match message.what() {
            "INVITE" => true,
            "180" | "200" => message.header("CSeq").ends_with("INVITE"),
            _ => false,
        };
        if has_contact {
            let expected = format!("<sip:rusterisk@{us}>");
            assert_eq!(message.header("Contact"), expected, "{text}");
        }
    }
}

#[test]
fn everybody_is_told_the_right_one_of_our_addresses() {
    let mut world = world(vec![line(), adapter()]);
    for (n, called) in [(1, mobile()), (2, help("000"))] {
        let leg = |n: u64| match &called {
            ToSend::Number(_) => leg(n),
            ToSend::Emergency(_) => urgent(n),
        };
        for (line, at, us, other) in [
            (1, PROVIDER, "198.51.100.7:5062", OFFICE_HOST),
            (2, ADAPTER, "192.168.1.2:5063", PUBLIC),
        ] {
            let (first, second) = (leg(10 * n), leg(10 * n + 1));
            let call = |leg: LegId, called: ToSend| {
                move |world: &mut World| call_out(world, leg, line, called)
            };
            let talk = whole_call(&mut world, at, first, call(first, called.clone()));
            all_have(&talk, us, other);
            let short = taken_back(&mut world, at, second, call(second, called.clone()));
            all_have(&short, us, other);
        }
    }
}

#[test]
fn a_phone_beside_a_line_is_told_what_phones_are_told() {
    let mut world = world(vec![line(), adapter()]);
    let contact = Phone::ben().register(&mut world);
    let rings = |leg: LegId| move |world: &mut World| call(world, leg, contact);
    let talk = whole_call(&mut world, BEN_AT, leg(1), rings(leg(1)));
    all_have(&talk, OFFICE, PUBLIC);
    let short = taken_back(&mut world, BEN_AT, leg(2), rings(leg(2)));
    all_have(&short, OFFICE, PUBLIC);
    for invite in [&talk[0], &short[0]] {
        assert_eq!(invite.header("Expires"), "140");
        assert_eq!(invite.header("X-Rusterisk-Call"), record().to_string());
    }
    // One that calls.
    let caller = Caller::calls(&mut world, "102");
    let (leg, early) = (caller.leg, None);
    world.order(SignalOrder::Progress { leg, early });
    answer(&mut world, leg);
    let replies = world.got_all(ANNA_AT, &["180", "200"]);
    all_have(&replies, OFFICE, PUBLIC);
}

#[test]
fn a_line_hears_of_a_new_address_with_the_next_message() {
    let mut world = world(vec![line()]);
    call_out(&mut world, leg(1), 1, mobile());
    let invite = world.got_one(PROVIDER, "INVITE");
    world.is_reached_at(Some("198.51.100.8".parse().unwrap()));
    world.send(PROVIDER, &invite.reply("200 OK", "p", ANSWER));
    let ack = world.got_one(PROVIDER, "ACK");
    assert!(ack.header("Via").contains(" 198.51.100.8:5062;"));
    // The name of the call stays.
    for name in ["From", "Call-ID"] {
        assert_eq!(ack.header(name), invite.header(name));
    }
    // Without a public address there is only one that we can tell.
    world.is_reached_at(None);
    call_out(&mut world, leg(2), 1, mobile());
    let invite = world.got_one(PROVIDER, "INVITE");
    all_have(&[invite], "192.168.1.2:5062", "198.51.100.");
}

/// Or the provider does not know what they are about.
#[test]
fn what_is_about_an_invite_names_the_address_that_it_has_named() {
    let moves = |world: &mut World, last: u8| {
        let address = [198, 51, 100, last].into();
        world.is_reached_at(Some(address));
    };
    for (leg, called) in [(leg(1), mobile()), (urgent(1), help("000"))] {
        let mut world = world(vec![line()]);
        call_out(&mut world, leg, 1, called);
        let invite = world.got_one(PROVIDER, "INVITE");
        let is_about = |what: &Got| assert_eq!(what.header("Via"), invite.header("Via"));
        world.send(PROVIDER, &invite.reply("180 Ringing", "p", ""));
        moves(&mut world, 8);
        world.end(leg, Cause::HungUp);
        let cancel = world.got_one(PROVIDER, "CANCEL");
        is_about(&cancel);
        world.send(PROVIDER, &cancel.reply("200 OK", "p", ""));
        let ended = invite.reply("487 Request Terminated", "p", "");
        for _ in 0..2 {
            world.send(PROVIDER, &ended);
            is_about(&world.got_one(PROVIDER, "ACK"));
            // It has not heard us, and we have moved once more.
            moves(&mut world, 9);
        }
    }

    // An offer in a call.
    let mut world = world(vec![line()]);
    talks(&mut world);
    let leg = leg(1);
    for (n, last) in [(1, 8), (2, 9)] {
        let id = OfferId { by: Side::Us, n };
        let sdp = sdp(OFFER);
        world.order(SignalOrder::Offer { leg, id, sdp });
        let invite = world.got_one(PROVIDER, "INVITE");
        moves(&mut world, last);
        let no = invite.reply("488 Not Acceptable Here", "", "");
        world.send(PROVIDER, &no);
        let ack = world.got_one(PROVIDER, "ACK");
        assert_eq!(ack.header("Via"), invite.header("Via"));
    }
    world.end(leg, Cause::HungUp);
    let bye = world.got_one(PROVIDER, "BYE");
    assert!(bye.header("Via").contains(" 198.51.100.9:5062;"));
}

// How long it may be.

/// A name with this many letters and dots.
fn domain(length: usize) -> Box<str> {
    let is_dot = |n: usize| n % 32 == 31 && n + 1 < length;
    let letter = |n| if is_dot(n) { '.' } else { 'a' };
    (0..length).map(letter).collect::<String>().into()
}

#[test]
fn what_does_not_fit_loses_the_name_of_the_caller_first() {
    let most = limits::OWN_REQUEST_BYTES - limits::SIGNATURE_BYTES;
    let name = format!("\"{NAME}\" ");
    let mut seen = [0; 2];
    for length in 1..=253 {
        let mut world = world(vec![Trunk {
            domain: Some(domain(length)),
            ..line()
        }]);
        offered(&mut world, leg(1), 1, mobile(), OFFER_TO_A_LINE);
        let invite = world.got_one(PROVIDER, "INVITE");
        let has_name = invite.header("From").starts_with(&name);
        let bytes = invite.text.len();
        match has_name {
            true => assert!(bytes <= most, "{bytes}"),
            false => assert!(bytes + name.len() > most, "{bytes}"),
        }
        assert!(bytes <= limits::OWN_REQUEST_BYTES, "{bytes}");
        assert_eq!(invite.body(), OFFER_TO_A_LINE);
        seen[usize::from(has_name)] += 1;
    }
    assert!(seen.iter().all(|times| *times > 0), "{seen:?}");
}

#[test]
fn a_call_for_help_goes_out_however_long_it_is() {
    // Every rule of a site lets this one through.
    let mut site = sample::small();
    let longest = Trunk {
        domain: Some(domain(253)),
        from_user: Some("#".repeat(128).into()),
        shown_in: ShownIn::RemotePartyId,
        sends: NumberFormat::InternationalWithPlus,
        ..line()
    };
    site.trunks = vec![longest];
    assert_eq!(check(&site), Ok(()));
    let mut world = World::with(Arc::new(site));
    world.is_reached_at(Some("198.51.100.107".parse().unwrap()));
    offered(&mut world, urgent(1), 1, help("000"), OFFER_TO_A_LINE);
    let invite = world.got_one(PROVIDER, "INVITE");
    assert!(invite.text.len() > limits::OWN_REQUEST_BYTES);
    assert!(!invite.text.contains(NAME));
    assert_eq!(invite.body(), OFFER_TO_A_LINE);
    world.end(urgent(1), Cause::HungUp);
    world.wait(60.0);
    // Another call would get lost on some networks, so the next line has its turn.
    let lines = Lines::default();
    with_log(&lines, || {
        offered(&mut world, leg(2), 1, mobile(), OFFER_TO_A_LINE);
    });
    is_refused_at_once(&mut world, leg(2));
    let said = lines.lock().unwrap().join("");
    assert!(
        said.contains("line=1") && said.contains("too long"),
        "{said}"
    );
}

// Lines that cannot be called.

#[test]
fn a_line_that_cannot_be_called_yet_refuses_at_once() {
    let by_name = Trunk {
        server: "sip.example.invalid".into(),
        ..line()
    };
    let mut without_password = Trunk {
        id: TrunkId(2),
        our_port: 5063,
        ..sample::small().trunks.remove(0)
    };
    without_password.sign_in.as_mut().unwrap().password = TrunkPassword::Kept;
    let good = Trunk {
        id: TrunkId(3),
        our_port: 5064,
        ..line()
    };
    let site = with(vec![by_name, without_password, good]);
    let lines = Lines::default();
    let said = |lines: &Lines| std::mem::take(&mut *lines.lock().unwrap());
    let is_said_once = |said: &[String]| {
        let [line] = said else {
            panic!("not one: {said:?}");
        };
        let expected = "lines=1 (it is not known where its server is), 2 (its password is missing)";
        assert!(line.contains(expected), "{line}");
    };
    let mut world = with_log(&lines, || World::with(Arc::clone(&site)));
    is_said_once(&said(&lines));
    with_log(&lines, || {
        for (n, leg, called) in [
            (1, leg(1), mobile()),
            (1, urgent(1), help("000")),
            (2, leg(1), mobile()),
        ] {
            call_out(&mut world, leg, n, called);
            is_refused_at_once(&mut world, leg);
        }
    });
    assert_eq!(said(&lines), [""; 0]);
    call_out(&mut world, urgent(1), 3, help("000"));
    world.got_one("3/203.0.113.10:5060", "INVITE");
    world.no_event();
    // Once for each site, and never for one whose lines are all good.
    with_log(&lines, || {
        world.act(|sip, now, out| sip.site(now, site, out))
    });
    is_said_once(&said(&lines));
    let good = with(vec![line(), adapter()]);
    with_log(&lines, || {
        world.act(|sip, now, out| sip.site(now, good, out))
    });
    assert_eq!(said(&lines), [""; 0]);
}

/// A call can overtake the site that brings its line.
#[test]
fn a_line_that_is_not_in_the_site_refuses_at_once() {
    let mut world = world(vec![line()]);
    let lines = Lines::default();
    with_log(&lines, || {
        call_out(&mut world, urgent(1), 2, help("000"));
    });
    is_refused_at_once(&mut world, urgent(1));
    let said = lines.lock().unwrap().join("");
    assert!(
        said.contains("line=2") && said.contains("not in the site"),
        "{said}"
    );
    let site = with(vec![line(), adapter()]);
    world.act(|sip, now, out| sip.site(now, site, out));
    call_out(&mut world, urgent(2), 2, help("000"));
    world.got_one(ADAPTER, "INVITE");
    // And one that has gone cannot be called any more.
    let site = with(vec![line()]);
    world.act(|sip, now, out| sip.site(now, site, out));
    world.end(urgent(2), Cause::HungUp);
    world.wait(60.0);
    call_out(&mut world, urgent(3), 2, help("000"));
    is_refused_at_once(&mut world, urgent(3));
}

#[test]
fn each_port_for_lines_has_a_socket_of_its_own() {
    let lines = limits::TRUNK_PORTS.zip(1..).map(|(our_port, n)| Trunk {
        id: TrunkId(n),
        our_port,
        ..line()
    });
    let mut world = world(lines.collect());
    for (port, n) in limits::TRUNK_PORTS.zip(1..) {
        let leg = leg(u64::from(n));
        call_out(&mut world, leg, n, mobile());
        let invite = world.got_one(&format!("{n}/203.0.113.10:5060"), "INVITE");
        all_have(&[invite], &format!("{PUBLIC}:{port}"), OFFICE_HOST);
    }
}

#[test]
fn a_leg_on_a_line_cannot_be_called_twice() {
    let mut world = world(vec![line(), adapter()]);
    call_out(&mut world, leg(1), 1, mobile());
    world.got_one(PROVIDER, "INVITE");
    call_out(&mut world, leg(1), 2, mobile());
    world.nothing_went_out();
    world.no_event();
}

// Who is heard on the port of a line.

/// Another line of the same provider.
pub fn second() -> Trunk {
    Trunk {
        id: TrunkId(3),
        our_port: 5064,
        ..line()
    }
}

/// How often the one at this address was turned away.
pub fn dropped(world: &World, at: &str) -> u32 {
    let who = path(at).remote().unwrap().ip();
    let dropped = world.sip.dropped();
    let found = dropped.iter().find(|(address, _)| *address == who);
    found.map_or(0, |(_, count)| *count)
}

/// What anybody can send who begins something.
pub fn beginnings() -> [String; 5] {
    let contact = format!("Contact: <sip:a@{ANNA_AT}>\r\n");
    let call = format!("{contact}{}", with_body(OFFER));
    let mut phone = Phone::anna();
    let mut begins = |method: &str, number: &str, more: &str| {
        let uri = format!("sip:{number}@192.168.1.2");
        phone.request(method, &uri, &format!("<{uri}>"), more)
    };
    [
        begins("INVITE", "000", &call),
        begins("INVITE", "0733334444", &call),
        begins("REGISTER", ANNA, &contact),
        begins("OPTIONS", "a", ""),
        begins("BYE", "a", ""),
    ]
}

#[test]
fn only_the_provider_of_a_line_is_heard_on_its_port() {
    for (from, port) in [
        // Somebody else, a phone, and an adapter in the office, on the port of the first line.
        ("1/198.51.100.9:5060", Some(5062)),
        ("1/192.168.1.11:5060", Some(5062)),
        ("1/192.168.1.12:5060", Some(5062)),
        // The provider of the first line on the port of the second, on one that no line has, and
        // where phones are heard.
        ("2/203.0.113.10:5060", Some(5063)),
        ("4/203.0.113.10:5060", Some(5065)),
        ("0/203.0.113.10:5060", None),
    ] {
        let mut world = world(vec![line(), adapter()]);
        let lines = Lines::default();
        let all = beginnings();
        with_log(&lines, || {
            for message in &all {
                world.send(from, message);
            }
        });
        world.nothing_went_out();
        world.no_event();
        world.no_leg_is_left();
        assert_eq!(world.phones(), [], "{from}");
        assert_eq!(dropped(&world, from), 5, "{from}");
        let lines = lines.lock().unwrap();
        let [said] = &lines[..] else {
            panic!("not one: {lines:?}");
        };
        let words = match port {
            None => "a network where no phone may be".to_owned(),
            Some(port) => format!("port={port} "),
        };
        assert!(said.contains(&words), "no {words:?} in {said}");
        assert_eq!(said.contains("the port of a phone line"), port.is_some());
    }
}

/// Whoever sets up a line sees here that its networks are wrong, whatever else is going on.
#[test]
fn strangers_on_the_port_of_a_line_have_their_own_place_in_the_log() {
    let mut world = world(vec![line()]);
    let lines = Lines::default();
    with_log(&lines, || {
        for from in ["0/203.0.113.10:5060", "1/198.51.100.9:5060"] {
            for _ in 0..3 {
                world.send(from, "BYE");
            }
        }
    });
    let lines = lines.lock().unwrap();
    let [phones, line] = &lines[..] else {
        panic!("not two: {lines:?}");
    };
    assert!(phones.contains("where no phone may be"), "{phones}");
    assert!(line.contains("port=5062 "), "{line}");
}

#[test]
fn nobody_calls_for_help_on_a_line_and_nobody_signs_in_there() {
    let codes = [Some("100"), Some("100"), None, Some("200"), Some("481")];
    let mut world = world(vec![line(), adapter()]);
    let mut phone = Phone::anna();
    phone.register(&mut world);
    // An ordinary call from whoever is at the other end of this line, whatever is written in it.
    let comes_in = |world: &mut World, line: u32| {
        let SignalEvent::Called { leg, from, .. } = world.event() else {
            panic!("no call");
        };
        assert_eq!(from, types::Caller::Trunk(TrunkId(line)));
        assert_eq!(leg.lane, Lane::Ordinary);
    };
    for (at, id) in [(PROVIDER, 1), (ADAPTER, 2)] {
        let lines = Lines::default();
        with_log(&lines, || {
            for (message, code) in beginnings().iter().zip(codes) {
                world.send(at, message);
                let Some(code) = code else {
                    world.nothing_went_out();
                    continue;
                };
                let reply = world.got_one(at, code);
                assert!(reply.all("WWW-Authenticate").is_empty(), "{}", reply.text);
                if code == "100" {
                    comes_in(&mut world, id);
                }
            }
            // Not with the right password either.
            let uri = "sip:000@192.168.1.2";
            let more = format!("Contact: <sip:a@{ANNA_AT}>\r\n{}", with_body(OFFER));
            let signed = phone.request("INVITE", uri, "<sip:000@a>", &more);
            assert!(signed.contains("Authorization: "));
            world.send(at, &signed);
            world.got_one(at, "100");
            comes_in(&mut world, id);
            // And nobody calls for help here, whatever becomes of the message.
            for (from, to) in [("SIP/2.0", "SIP/3.0"), ("INVITE ", "INVITE  ")] {
                world.send(at, &signed.replacen(from, to, 1));
                world.got_one(at, "400");
            }
            let too_long = "x".repeat(limits::SIP_BYTES_UDP);
            world.send(at, &signed.replace("<sip:000@a>", &too_long));
            world.nothing_went_out();
        });
        world.no_event();
        let said = lines.lock().unwrap().join("");
        assert!(!said.contains("emergency"), "{said}");
    }
    assert_eq!(world.sip.legs(Lane::Emergency), 0);
    assert_eq!(world.phones().len(), 1);
}

/// The provider asks whether we are there, as fast as it can. That holds up no call, and no other
/// line.
#[test]
fn what_belongs_to_no_call_gets_only_so_many_replies_on_a_line() {
    let most = limits::LINE_REPLIES_PER_SECOND;
    let mut world = world(vec![line(), adapter()]);
    let ack = talks(&mut world);
    let [.., question, _] = beginnings();
    let unreadable = question.replacen("SIP/2.0", "SIP/3.0", 1);
    let lines = Lines::default();
    let ask = |world: &mut World, at: &str, message: &str, times: usize| {
        with_log(&lines, || (0..times).for_each(|_| world.send(at, message)));
        let packets = std::mem::take(&mut world.packets);
        assert!(packets.iter().all(|(to, _)| *to == path(at)));
        packets.len()
    };
    // Nobody replies to these, so they take no room.
    let stray = question.replace("OPTIONS", "ACK");
    assert_eq!(ask(&mut world, PROVIDER, &stray, most), 0);
    // Another machine of it has no more room of its own.
    let other = "1/203.0.113.77:6000";
    assert_eq!(ask(&mut world, PROVIDER, &question, 10), 10);
    assert_eq!(ask(&mut world, other, &unreadable, 10), 10);
    assert_eq!(ask(&mut world, PROVIDER, &question, 980), most - 20);
    for message in [&question, &unreadable] {
        assert_eq!(ask(&mut world, other, message, 1), 0);
    }
    assert_eq!(ask(&mut world, ADAPTER, &question, 1), 1);

    // The call goes on, and what comes in it is not counted.
    world.send(PROVIDER, &says(&ack, 1, "OPTIONS", ""));
    world.got_one(PROVIDER, "200");
    world.send(PROVIDER, &says(&ack, 2, "INVITE", OFFER));
    world.got_one(PROVIDER, "100");
    assert!(matches!(world.event(), SignalEvent::Offered { .. }));
    world.send(PROVIDER, &cancel_without_a_tag(&ack, 2));
    world.got_all(PROVIDER, &["200", "487"]);
    assert!(matches!(world.event(), SignalEvent::Rejected { .. }));
    world.send(PROVIDER, &says(&ack, 2, "ACK", ""));
    world.send(PROVIDER, &says(&ack, 3, "BYE", ""));
    world.got_one(PROVIDER, "200");
    assert_eq!(world.event(), gone(leg(1), Gone::HungUp));

    world.wait(0.999);
    assert_eq!(ask(&mut world, PROVIDER, &question, 1), 0);
    world.wait(0.001);
    assert_eq!(ask(&mut world, PROVIDER, &question, most + 1), most);
    world.wait(58.999);
    assert_eq!(ask(&mut world, PROVIDER, &question, most + 1), most);
    let said = lines.lock().unwrap().join("\n");
    assert_eq!(said.matches("gets no reply").count(), 1, "{said}");
    world.wait(0.001);
    assert_eq!(ask(&mut world, PROVIDER, &question, 1), 0);
    let lines = lines.lock().unwrap();
    let said = lines.iter().filter(|line| line.contains("gets no reply"));
    let said: Vec<&String> = said.collect();
    let [first, second] = said[..] else {
        panic!("not two: {said:?}");
    };
    assert!(first.contains("unsaid=0 ") && first.contains("port=5062 "));
    // 900 at first, 2 of the other machine, and each time one more.
    assert!(second.contains("unsaid=904 "), "{second}");
}

/// No provider signs in with us, also not with something that looks like a part of a call.
#[test]
fn nobody_who_wants_to_sign_in_on_a_line_gets_a_reply() {
    let mut world = world(vec![line()]);
    let ack = talks(&mut world);
    let mut phone = Phone::anna();
    let contact = format!("Contact: <sip:a@{ANNA_AT}>\r\n");
    let uri = format!("sip:{ANNA}@192.168.1.2");
    let plain = phone.request("REGISTER", &uri, &format!("<{uri}>"), &contact);
    phone.register(&mut world);
    let signed = phone.request("REGISTER", &uri, &format!("<{uri}>"), &contact);
    assert!(signed.contains("Authorization: "));
    let lines = Lines::default();
    with_log(&lines, || {
        for message in [
            plain.replacen("SIP/2.0", "SIP/3.0", 1),
            plain,
            signed,
            says(&ack, 1, "REGISTER", ""),
        ] {
            world.send(PROVIDER, &message);
            world.nothing_went_out();
        }
    });
    world.no_event();
    let phones = world.phones();
    let [phone] = &phones[..] else {
        panic!("not one: {phones:?}");
    };
    assert_eq!(phone.address, direct(ANNA_AT));
    let said = lines.lock().unwrap().join("\n");
    assert_eq!(said.matches("gets no reply").count(), 1, "{said}");
}

#[test]
fn a_reply_counts_only_from_the_provider_and_only_on_the_port_that_has_asked() {
    let mut world = world(vec![line(), adapter(), second()]);
    call_out(&mut world, urgent(1), 1, help("000"));
    let invite = world.got_one(PROVIDER, "INVITE");
    let ok = invite.reply("200 OK", "p", ANSWER);
    for from in [
        "0/203.0.113.10:5060",
        "2/203.0.113.10:5060",
        // This port lets the same provider in, but for another line.
        "3/203.0.113.10:5060",
        "1/198.51.100.9:5060",
        "1/192.168.1.11:5060",
        "2/192.168.1.12:5060",
        "0/192.168.1.12:5060",
    ] {
        world.send(from, &ok);
        world.nothing_went_out();
        world.no_event();
        assert_eq!(world.tried, [], "{from}");
    }
    // Another machine of the provider, and another port of it.
    world.send("1/203.0.113.77:6000", &ok);
    world.got_one(PROVIDER, "ACK");
    let (leg, sdp) = (urgent(1), Some(sdp(ANSWER)));
    assert_eq!(world.event(), SignalEvent::Answered { leg, sdp });
}

/// What the other end of a line says in the call that this `ACK` was for.
fn in_call(ack: &Got, method: &str) -> String {
    says(ack, 1, method, "")
}

pub fn says(ack: &Got, n: u32, method: &str, body: &str) -> String {
    let (from, to, call_id) = (ack.header("To"), ack.header("From"), ack.header("Call-ID"));
    format!(
        "{method} sip:rusterisk@us SIP/2.0\r\n\
         Via: SIP/2.0/UDP a;rport;branch=z9hG4bK{method}{n}\r\n\
         From: {from}\r\nTo: {to}\r\nCall-ID: {call_id}\r\nCSeq: {n} {method}\r\n{}",
        with_body(body)
    )
}

/// Takes back the offer with this number. Some leave our tag out here. The branch says as well which
/// one it is about.
fn cancel_without_a_tag(ack: &Got, n: u32) -> String {
    let cancel = says(ack, n, "CANCEL", "").replace("z9hG4bKCANCEL", "z9hG4bKINVITE");
    cancel.replace(&format!(";tag={}", ack.tag("From")), "")
}

/// Calls somebody on the first line, who answers.
pub fn talks(world: &mut World) -> Got {
    call_out(world, leg(1), 1, mobile());
    let invite = world.got_one(PROVIDER, "INVITE");
    world.send(PROVIDER, &invite.reply("200 OK", "p", ANSWER));
    world.events.clear();
    world.got_one(PROVIDER, "ACK")
}

#[test]
fn only_the_provider_of_a_line_can_hang_up_on_it() {
    let mut world = world(vec![line(), adapter(), second()]);
    let bye = in_call(&talks(&mut world), "BYE");
    for (from, code) in [
        ("0/192.168.1.11:5060", Some("481")),
        ("2/192.168.1.12:5060", Some("481")),
        ("3/203.0.113.10:5060", Some("481")),
        ("0/203.0.113.10:5060", None),
        ("1/198.51.100.9:5060", None),
    ] {
        world.send(from, &bye);
        let got = world.got(from);
        let codes: Vec<&str> = got.iter().map(Got::what).collect();
        assert_eq!(codes, Vec::from_iter(code), "{from}");
        world.no_event();
    }
    // Another machine of the provider.
    let other = "1/203.0.113.77:6000";
    world.send(other, &bye);
    world.got_one(other, "200");
    assert_eq!(world.event(), gone(leg(1), Gone::HungUp));
}

#[test]
fn a_call_does_not_go_with_the_port_of_its_line() {
    let mut world = world(vec![line()]);
    let ack = talks(&mut world);
    // The next line has the port now, and another provider.
    let next = Trunk {
        id: TrunkId(2),
        networks: vec!["198.51.100.0/28".parse().unwrap()],
        ..line()
    };
    let site = with(vec![next]);
    world.act(|sip, now, out| sip.site(now, site, out));
    world.nothing_went_out();
    let at = "1/198.51.100.9:5060";
    world.send(at, &in_call(&ack, "BYE"));
    world.got_one(at, "481");
    world.no_event();
    // Whoever has the call is still heard, and only in the call.
    world.send(PROVIDER, &beginnings()[3]);
    world.nothing_went_out();
    world.send(PROVIDER, &in_call(&ack, "BYE"));
    world.got_one(PROVIDER, "200");
    assert_eq!(world.event(), gone(leg(1), Gone::HungUp));
    assert_eq!(dropped(&world, PROVIDER), 0);
}

#[test]
fn a_new_site_says_who_is_heard() {
    let mut world = World::with(with(Vec::new()));
    let question = &beginnings()[3];
    world.send(PROVIDER, question);
    world.nothing_went_out();
    let site = with(vec![line()]);
    world.act(|sip, now, out| sip.site(now, site, out));
    world.send(PROVIDER, question);
    world.got_one(PROVIDER, "200");
    let site = with(vec![adapter()]);
    world.act(|sip, now, out| sip.site(now, site, out));
    world.send(PROVIDER, question);
    world.nothing_went_out();
    assert_eq!(dropped(&world, PROVIDER), 2);
}

/// Nobody knows what a provider makes of the same call again.
#[test]
fn after_a_100_only_a_call_for_help_goes_out_again_on_a_line() {
    for (leg, called, times) in [(urgent(1), help("000"), 4), (leg(1), mobile(), 0)] {
        let mut world = world(vec![line()]);
        call_out(&mut world, leg, 1, called);
        let invite = world.got_one(PROVIDER, "INVITE");
        world.send(PROVIDER, &invite.reply("100 Trying", "", ""));
        assert_eq!(world.tried, [leg]);
        let expected = each(&TRYING[..times], "INVITE");
        assert_eq!(world.repeats(100.0, PROVIDER), expected);
        world.no_event();
        world.send(PROVIDER, &invite.reply("180 Ringing", "p", ""));
        assert!(matches!(world.event(), SignalEvent::Rings { .. }));
        assert_eq!(world.repeats(30.0, PROVIDER), []);
    }
}

/// It may still send the sound of whoever has answered.
#[test]
fn a_provider_that_has_forgotten_a_call_for_help_does_not_end_it() {
    for (leg, called) in [(urgent(1), help("000")), (leg(1), mobile())] {
        let mut world = world(vec![line()]);
        call_out(&mut world, leg, 1, called);
        let invite = world.got_one(PROVIDER, "INVITE");
        world.send(PROVIDER, &invite.reply("200 OK", "p", ANSWER));
        world.got_one(PROVIDER, "ACK");
        world.events.clear();
        let id = OfferId { by: Side::Us, n: 1 };
        let sdp = sdp(OFFER);
        world.order(SignalOrder::Offer { leg, id, sdp });
        let invite = world.got_one(PROVIDER, "INVITE");
        world.send(PROVIDER, &invite.reply("481 Gone", "", ""));
        if leg.lane == Lane::Ordinary {
            world.got_all(PROVIDER, &["ACK", "BYE"]);
            assert_eq!(world.event(), gone(leg, Gone::Lost));
            continue;
        }
        world.got_one(PROVIDER, "ACK");
        let why = types::Rejection::NoReply;
        assert_eq!(world.event(), SignalEvent::Rejected { leg, id, why });
        world.wait(300.0);
        world.nothing_went_out();
        world.no_event();
        assert_eq!(world.sip.open(), [leg]);
    }
}

/// A machine in front of the others can say no for ever, and know nothing of the call.
#[test]
fn of_a_line_only_a_yes_to_our_question_counts() {
    for (leg, called) in [(urgent(1), help("000")), (leg(1), mobile())] {
        let mut world = world(vec![line()]);
        call_out(&mut world, leg, 1, called);
        let invite = world.got_one(PROVIDER, "INVITE");
        world.send(PROVIDER, &invite.reply("200 OK", "p", ANSWER));
        world.got_one(PROVIDER, "ACK");
        world.events.clear();
        // Without a status, it says nothing.
        let asks = |world: &mut World, status: Option<&str>, phone: Presence| {
            world.order(SignalOrder::Ask { leg });
            let question = world.got_one(PROVIDER, "OPTIONS");
            match status {
                Some(status) => world.send(PROVIDER, &question.reply(status, "", "")),
                None => world.wait(33.0),
            }
            let asked = SignalEvent::Asked { leg, phone };
            assert_eq!(world.event(), asked, "{leg:?}: {status:?}");
            world.packets.clear();
        };
        let forgotten = match leg.lane {
            Lane::Emergency => Presence::Gone,
            Lane::Ordinary => Presence::Mute,
        };
        for silent in [Presence::Mute, Presence::Gone] {
            for status in [
                "302 Moved Temporarily",
                "401 Unauthorized",
                "404 Not Found",
                "405 Method Not Allowed",
                "407 Proxy Authentication Required",
                "501 Not Implemented",
                "503 Service Unavailable",
                "603 Decline",
            ] {
                asks(&mut world, Some(status), Presence::Mute);
            }
            asks(&mut world, Some("481 Unknown"), forgotten);
            asks(&mut world, None, silent);
            asks(&mut world, Some("202 Accepted"), Presence::Replied);
        }
        // None of it ends a call.
        world.wait(300.0);
        world.nothing_went_out();
        world.no_event();
        assert_eq!(world.sip.open(), [leg]);
    }
}

/// Or it reaches a machine that does not have the call.
#[test]
fn our_question_goes_the_way_that_the_provider_has_named() {
    for (leg, called) in [(urgent(1), help("000")), (leg(1), mobile())] {
        let mut world = world(vec![line()]);
        call_out(&mut world, leg, 1, called);
        let invite = world.got_one(PROVIDER, "INVITE");
        let ok = invite.reply("200 OK", "p", ANSWER).replace(
            &format!("Contact: <sip:ben@{BEN_AT}>"),
            "Record-Route: <sip:203.0.113.10;lr;to=b>, <sip:203.0.113.20:5070;lr>\r\n\
             Contact: <sip:call-7@203.0.113.30:5080;node=3>",
        );
        world.send(PROVIDER, &ok);
        world.got_one(PROVIDER, "ACK");
        world.events.clear();
        for _ in 0..2 {
            world.order(SignalOrder::Ask { leg });
            let question = world.got_one(PROVIDER, "OPTIONS");
            let start = "OPTIONS sip:call-7@203.0.113.30:5080;node=3 SIP/2.0";
            assert_eq!(question.start(), start);
            let routes = ["<sip:203.0.113.20:5070;lr>", "<sip:203.0.113.10;lr;to=b>"];
            assert_eq!(question.all("Route"), routes);
            assert_eq!(question.tag("To"), "p");
            world.send(PROVIDER, &question.reply("200 OK", "", ""));
            world.event();
        }
    }
}

/// A provider can have several machines. Each gets the replies to what it asks, and all that we ask
/// goes to the one that we have called.
#[test]
fn whatever_begins_with_us_goes_to_where_the_call_went() {
    let mut world = world(vec![line()]);
    let ack = talks(&mut world);
    let leg = leg(1);
    let we_ask = |world: &mut World| {
        world.order(SignalOrder::Ask { leg });
        let question = world.got_one(PROVIDER, "OPTIONS");
        world.send(PROVIDER, &question.reply("200 OK", "", ""));
        world.event();
    };
    let other = "1/203.0.113.77:6000";
    world.send(other, &says(&ack, 1, "OPTIONS", ""));
    world.got_one(other, "200");
    we_ask(&mut world);

    world.send(other, &says(&ack, 2, "INVITE", OFFER));
    world.got_one(other, "100");
    let SignalEvent::Offered { id, .. } = world.event() else {
        panic!("no offer");
    };
    let yes = sdp(ANSWER);
    world.order(SignalOrder::Accept { leg, id, sdp: yes });
    world.got_one(other, "200");
    // It has not heard us, and asks again from another port.
    world.wait(0.5);
    world.got_one(other, "200");
    let moved = "1/203.0.113.77:6001";
    world.send(moved, &says(&ack, 2, "INVITE", OFFER));
    world.got_one(moved, "200");
    world.wait(1.0);
    world.got_one(moved, "200");
    world.send(moved, &says(&ack, 2, "ACK", ""));
    we_ask(&mut world);

    world.send(other, &says(&ack, 3, "INVITE", OFFER));
    world.got_one(other, "100");
    let SignalEvent::Offered { id, .. } = world.event() else {
        panic!("no offer");
    };
    let why = types::Rejection::NotAcceptable;
    world.order(SignalOrder::Reject { leg, id, why });
    world.got_one(other, "488");
    world.send(other, &says(&ack, 3, "ACK", ""));

    let id = OfferId { by: Side::Us, n: 1 };
    let sdp = sdp(OFFER);
    world.order(SignalOrder::Offer { leg, id, sdp });
    let invite = world.got_one(PROVIDER, "INVITE");
    world.send(other, &invite.reply("200 OK", "", ANSWER));
    world.got_one(PROVIDER, "ACK");
    world.end(leg, Cause::HungUp);
    world.got_one(PROVIDER, "BYE");
}

// A line that goes from the site.

/// What takes the place of the first line: nothing, another one on the same port, and the same one
/// with another port, server and networks.
fn new_sites() -> [Vec<Trunk>; 3] {
    let elsewhere = Trunk {
        server: "198.51.100.9".into(),
        networks: vec!["198.51.100.0/28".parse().unwrap()],
        ..line()
    };
    let next = Trunk {
        id: TrunkId(2),
        ..elsewhere.clone()
    };
    let changed = Trunk {
        our_port: 5064,
        ..elsewhere
    };
    [Vec::new(), vec![next], vec![changed]]
}

pub fn changes(world: &mut World, lines: Vec<Trunk>) {
    let site = with(lines);
    world.act(|sip, now, out| sip.site(now, site, out));
}

/// The exchange ends an ordinary one then, and that takes a few messages.
#[test]
fn a_call_goes_on_when_its_line_is_gone() {
    let help = new_sites().map(|lines| (urgent(1), help("000"), lines));
    let others = new_sites().map(|lines| (leg(1), mobile(), lines));
    for (leg, called, lines) in help.into_iter().chain(others) {
        let mut world = world(vec![line()]);
        call_out(&mut world, leg, 1, called);
        let invite = world.got_one(PROVIDER, "INVITE");
        // It rings when the site changes, and the answer comes after that.
        world.send(PROVIDER, &invite.reply("180 Ringing", "p", ""));
        changes(&mut world, lines);
        world.events.clear();
        world.send(PROVIDER, &invite.reply("200 OK", "p", ANSWER));
        let ack = world.got_one(PROVIDER, "ACK");
        assert!(matches!(world.event(), SignalEvent::Answered { .. }));

        // A new offer of the provider. Our address is the one that it knows.
        world.send(PROVIDER, &says(&ack, 1, "INVITE", OFFER));
        world.got_one(PROVIDER, "100");
        let SignalEvent::Offered { id, .. } = world.event() else {
            panic!("no offer");
        };
        let sdp = sdp(ANSWER);
        world.order(SignalOrder::Accept { leg, id, sdp });
        let ok = world.got_one(PROVIDER, "200");
        let us = format!("<sip:rusterisk@{PUBLIC}:5062>");
        assert_eq!(ok.header("Contact"), us);
        world.send(PROVIDER, &says(&ack, 1, "ACK", ""));
        // And one that it takes back.
        world.send(PROVIDER, &says(&ack, 2, "INVITE", OFFER));
        world.got_one(PROVIDER, "100");
        assert!(matches!(world.event(), SignalEvent::Offered { .. }));
        world.send(PROVIDER, &cancel_without_a_tag(&ack, 2));
        world.got_all(PROVIDER, &["200", "487"]);
        assert!(matches!(world.event(), SignalEvent::Rejected { .. }));
        world.send(PROVIDER, &says(&ack, 2, "ACK", ""));

        // Nothing else is heard there: not what begins something, not what names another call, not
        // what nobody can read, and nothing from anybody else.
        let other = says(&ack, 3, "BYE", "").replace(ack.header("Call-ID"), "another");
        let unreadable = says(&ack, 3, "BYE", "").replace("SIP/2.0\r\n", "SIP/3.0\r\n");
        for message in beginnings().iter().chain([&other, &unreadable]) {
            world.send(PROVIDER, message);
            world.nothing_went_out();
        }
        let stranger = "1/192.168.1.11:5060";
        world.send(stranger, &says(&ack, 3, "BYE", ""));
        world.nothing_went_out();
        assert_eq!(dropped(&world, stranger), 1);
        world.no_event();

        world.send(PROVIDER, &says(&ack, 3, "BYE", ""));
        world.got_one(PROVIDER, "200");
        assert_eq!(world.event(), gone(leg, Gone::HungUp));
        // Once nothing is left of the call, the port is closed.
        world.wait(100.0);
        world.no_leg_is_left();
        assert_eq!(dropped(&world, PROVIDER), 0);
        world.send(PROVIDER, &says(&ack, 3, "BYE", ""));
        world.nothing_went_out();
        assert_eq!(dropped(&world, PROVIDER), 1);
    }
}
