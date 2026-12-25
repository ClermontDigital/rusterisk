//! Calls out on a phone line.

use link::{NumberFormat, ShownIn, Trunk, check, sample};
use types::{CallId, Dialled, FullNumber, OfferId, Refusal, Side, ToSend, TrunkId, limits};

use super::*;
use crate::message::{ALLOW, Parsed, parse};

const OFFICE_HOST: &str = "192.168.1.2";
const PUBLIC: &str = "198.51.100.7";
/// The other end of the first line, and of one that is inside.
const PROVIDER: &str = "1/203.0.113.10:5060";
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
fn line() -> Trunk {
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
        our_port: 5063,
        inside: true,
        ..line()
    }
}

/// The site of all these tests, with these lines.
fn with(lines: Vec<Trunk>) -> Arc<Site> {
    let mut site = Site::clone(&site(&[(ANNA, "anna's"), (BEN, "ben's")]));
    site.trunks = lines;
    Arc::new(site)
}

fn world(lines: Vec<Trunk>) -> World {
    let mut world = World::with(with(lines));
    world.sip.public(Some(PUBLIC.parse().unwrap()));
    world
}

fn number(number: &str) -> ToSend {
    ToSend::Number(FullNumber::parse(number).unwrap())
}

fn help(dialled: &str) -> ToSend {
    let dialled = Dialled::parse(dialled).unwrap();
    ToSend::Emergency(dialled.emergency().unwrap())
}

fn mobile() -> ToSend {
    number("+61491570156")
}

/// The leg of a call for help.
fn urgent(n: u64) -> LegId {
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
        sdp: sdp(offer),
    });
}

fn call_out(world: &mut World, leg: LegId, line: u32, number: ToSend) {
    offered(world, leg, line, number, OFFER);
}

/// Something comes from the other end of a line. The gate lets nothing in there yet.
fn comes(world: &mut World, from: &str, message: &str) {
    let from = path(from);
    let message = parse(message.as_bytes(), from.remote());
    world.act(|sip, now, out| match message {
        Ok(Parsed::Request(request)) => sip.request(now.since_start, from, &request, out),
        Ok(Parsed::Response(response)) => sip.response(now.since_start, from, &response, out),
        other => panic!("{other:?}"),
    });
}

#[track_caller]
fn is_refused_at_once(world: &mut World, leg: LegId) {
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

#[test]
fn what_a_line_gets() {
    // As each kind of line wants them: the number that is called, and the one that is shown.
    let numbers = [
        (mobile(), ["0491570156", "61491570156", "+61491570156"], 0),
        (
            number("+6421234567"),
            ["00116421234567", "6421234567", "+6421234567"],
            0,
        ),
        (help("000"), ["000"; 3], 1),
        (help("112"), ["000"; 3], 1),
        (help("106"), ["106"; 3], 1),
    ];
    let shown = [
        ["0733335555", "61733335555", "+61733335555"],
        // Whoever calls for help shows the main number.
        ["0733334444", "61733334444", "+61733334444"],
    ];
    let formats = [
        NumberFormat::National,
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

#[test]
fn a_hidden_caller_is_hidden_from_a_line_but_not_from_help() {
    for (leg, called) in [(leg(1), mobile()), (urgent(1), help("000"))] {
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
                name: None,
            },
            call: None,
            sdp: sdp(OFFER),
        });
        let invite = world.got_one(PROVIDER, "INVITE");
        let (from, _) = invite.header("From").split_once(";tag=").unwrap();
        let main = format!("<sip:0733334444@{PUBLIC}>");
        if leg.lane == Lane::Emergency {
            assert_eq!(from, main);
            assert_eq!(invite.header("P-Asserted-Identity"), main);
            assert_eq!(invite.all("Privacy"), [""; 0]);
        } else {
            assert_eq!(from, "\"Anonymous\" <sip:anonymous@anonymous.invalid>");
            assert_eq!(invite.header("Privacy"), "id");
            assert!(!invite.text.contains("0733334444"));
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
    comes(&mut world, PROVIDER, &invite.reply("180 Ringing", "p", ""));
    world.got_one(PROVIDER, "CANCEL");
}

#[test]
fn a_line_that_replies_late_is_told_that_the_call_is_over() {
    for status in ["100 Trying", "180 Ringing", "183 Session Progress"] {
        let (mut world, invite) = given_up();
        world.wait(20.0);
        comes(&mut world, PROVIDER, &invite.reply(status, "p", ""));
        let cancel = world.got_one(PROVIDER, "CANCEL");
        assert_eq!(cancel.header("Via"), invite.header("Via"));
        comes(&mut world, PROVIDER, &cancel.reply("200 OK", "p", ""));
        let ended = invite.reply("487 Request Terminated", "p", "");
        comes(&mut world, PROVIDER, &ended);
        world.got_one(PROVIDER, "ACK");
        world.wait(60.0);
        world.nothing_went_out();
        world.no_event();
        world.no_leg_is_left();
    }
    let (mut world, invite) = given_up();
    world.wait(20.0);
    comes(&mut world, PROVIDER, &invite.reply("200 OK", "p", ANSWER));
    let [_, bye] = &world.got_all(PROVIDER, &["ACK", "BYE"])[..] else {
        panic!("not two");
    };
    comes(&mut world, PROVIDER, &bye.reply("200 OK", "p", ""));
    world.wait(60.0);
    world.nothing_went_out();
    world.no_event();
    world.no_leg_is_left();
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
    comes(world, at, &ok);
    let ack = take(world, &["ACK"]).remove(0);
    // It has not heard us.
    comes(world, at, &ok);
    take(world, &["ACK"]);

    // We ask for something, and hear a yes and a no.
    for (n, status) in [(1, "200 OK"), (2, "488 Not Acceptable Here")] {
        let id = OfferId { by: Side::Us, n };
        let sdp = sdp(OFFER);
        world.order(SignalOrder::Offer { leg, id, sdp });
        let invite = take(world, &["INVITE"]).remove(0);
        comes(world, at, &invite.reply(status, "", ANSWER));
        take(world, &["ACK"]);
    }
    world.order(SignalOrder::Ask { leg });
    let question = take(world, &["OPTIONS"]).remove(0);
    comes(world, at, &question.reply("200 OK", "", ""));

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
    comes(world, at, &says(1, "INVITE", "a", OFFER));
    take(world, &["100"]);
    let answer = sdp(ANSWER);
    world.order(SignalOrder::Accept {
        leg,
        id: id(0),
        sdp: answer,
    });
    take(world, &["200"]);
    comes(world, at, &says(1, "ACK", "b", ""));
    comes(world, at, &says(2, "INVITE", "a", OFFER));
    take(world, &["100"]);
    world.order(SignalOrder::Reject {
        leg,
        id: id(1),
        why: types::Rejection::NotAcceptable,
    });
    take(world, &["488"]);
    comes(world, at, &says(2, "ACK", "a", ""));
    comes(world, at, &says(3, "OPTIONS", "a", ""));
    take(world, &["200"]);
    comes(world, at, &says(4, "INFO", "a", ""));
    take(world, &["405"]);
    world.end(leg, Cause::HungUp);
    let bye = take(world, &["BYE"]).remove(0);
    comes(world, at, &bye.reply("200 OK", "", ""));
    world.wait(60.0);
    world.no_leg_is_left();
    world.events.clear();
    all
}

/// Everything that we write to somebody whom we call, and take back.
fn taken_back(world: &mut World, at: &str, leg: LegId, call: impl FnOnce(&mut World)) -> Vec<Got> {
    call(world);
    let mut all = world.got_all(at, &["INVITE"]);
    comes(world, at, &all[0].reply("180 Ringing", "p", ""));
    world.end(leg, Cause::AnsweredElsewhere);
    all.extend(world.got_all(at, &["CANCEL"]));
    comes(world, at, &all[1].reply("200 OK", "p", ""));
    let ended = all[0].reply("487 Request Terminated", "p", "");
    comes(world, at, &ended);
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
    world.sip.public(Some("198.51.100.8".parse().unwrap()));
    comes(&mut world, PROVIDER, &invite.reply("200 OK", "p", ANSWER));
    let ack = world.got_one(PROVIDER, "ACK");
    assert!(ack.header("Via").contains(" 198.51.100.8:5062;"));
    // The name of the call stays.
    for name in ["From", "Call-ID"] {
        assert_eq!(ack.header(name), invite.header(name));
    }
    // Without a public address there is only one that we can tell.
    world.sip.public(None);
    call_out(&mut world, leg(2), 1, mobile());
    let invite = world.got_one(PROVIDER, "INVITE");
    all_have(&[invite], "192.168.1.2:5062", "198.51.100.");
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
    let most = limits::LINE_REQUEST_BYTES - limits::SIGNATURE_BYTES;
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
        assert!(bytes <= limits::LINE_REQUEST_BYTES, "{bytes}");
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
    world.sip.public(Some("198.51.100.107".parse().unwrap()));
    offered(&mut world, urgent(1), 1, help("000"), OFFER_TO_A_LINE);
    let invite = world.got_one(PROVIDER, "INVITE");
    assert!(invite.text.len() > limits::LINE_REQUEST_BYTES);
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
    let with_password = Trunk {
        id: TrunkId(2),
        our_port: 5063,
        ..sample::small().trunks.remove(0)
    };
    let good = Trunk {
        id: TrunkId(3),
        our_port: 5064,
        ..line()
    };
    let site = with(vec![by_name, with_password, good]);
    let lines = Lines::default();
    let said = |lines: &Lines| std::mem::take(&mut *lines.lock().unwrap());
    let is_said_once = |said: &[String]| {
        let [line] = said else {
            panic!("not one: {said:?}");
        };
        let expected = "lines=1 (its server is a name), 2 (it needs a sign-in)";
        assert!(line.contains(expected), "{line}");
    };
    let mut world = with_log(&lines, || World::with(Arc::clone(&site)));
    is_said_once(&said(&lines));
    with_log(&lines, || {
        for n in [1, 2] {
            for (leg, called) in [(leg(1), mobile()), (urgent(1), help("000"))] {
                call_out(&mut world, leg, n, called);
                is_refused_at_once(&mut world, leg);
            }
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
