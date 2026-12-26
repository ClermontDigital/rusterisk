//! Messages that are odd but right, and messages that are wrong: one of our own for each case of
//! RFC 4475 that concerns us. The names in brackets are the ones that the RFC uses.

use std::net::IpAddr;

use super::*;

const TO: &str = "To: <sip:102@192.168.1.2>\r\n";
const FROM: &str = "From: \"A phone\" <sip:d00000000000000a1@192.168.1.2>;tag=from3\r\n";
const START: &str = "INVITE sip:102@192.168.1.2 SIP/2.0\r\n";

/// Sends a call that has all it needs, after `change` was made to it, and gives the replies.
#[track_caller]
fn invite_with(change: impl Fn(&str) -> String) -> (World, Vec<Got>) {
    let mut world = World::new();
    let mut anna = Phone::anna();
    anna.invite(&mut world, "102");
    world.got_one(ANNA_AT, "100");
    world.event();
    let more = format!("Contact: <sip:{ANNA}@{ANNA_AT}>\r\n{}", with_body(OFFER));
    let uri = "sip:102@192.168.1.2";
    let invite = anna.request("INVITE", uri, "<sip:102@192.168.1.2>", &more);
    let changed = change(&invite);
    assert_ne!(changed, invite, "nothing was changed");
    world.send(ANNA_AT, &changed);
    let got = world.got(ANNA_AT);
    (world, got)
}

fn replaced(from: &'static str, to: &'static str) -> impl Fn(&str) -> String {
    move |invite| {
        assert!(invite.contains(from), "{from} is not in {invite}");
        invite.replacen(from, to, 1)
    }
}

/// A call with this change comes through. Gives the 180, which has everything that a reply repeats.
#[track_caller]
fn is_a_call(change: impl Fn(&str) -> String) -> Got {
    let (mut world, got) = invite_with(change);
    let codes: Vec<&str> = got.iter().map(Got::what).collect();
    assert_eq!(codes, ["100"], "{got:?}");
    let SignalEvent::Called { leg, dialled, .. } = world.event() else {
        panic!("no call");
    };
    assert_eq!(dialled.as_str(), "102");
    world.order(SignalOrder::Progress { leg, early: None });
    world.got_one(ANNA_AT, "180")
}

/// A call with this change gets this reply, or none.
#[track_caller]
fn is_refused(change: impl Fn(&str) -> String, code: Option<&str>) {
    let (mut world, got) = invite_with(change);
    let codes: Vec<&str> = got.iter().map(Got::what).collect();
    assert_eq!(codes, Vec::from_iter(code), "{got:?}");
    world.no_event();
}

// Odd but right.

#[test]
fn everything_that_is_allowed_at_once() {
    // [wsinv] Lines that go on, short names, upper and lower case, spaces everywhere, several
    // values in a line, and quotes with everything in them.
    let ringing = is_a_call(|invite| {
        let (_, signed) = invite.split_once("Authorization: Digest ").unwrap();
        let (signed, _) = signed.split_once("\r\n").unwrap();
        let signed = signed.replace(", ", "\r\n\t , ");
        format!(
            "INVITE sip:102@192.168.1.2;unknown-param SIP/2.0\r\n\
             TO :\r\n sip:102@192.168.1.2 ;  other = \"a;tag=no\"\r\n\
             fRoM   : \"Anna; \\\\ \\\"A\\\", <sip:nobody@nowhere>;tag=no\"\r\n\
             \t<sip:anna@192.168.1.2>\r\n ;\r\n   tAG    = a1b2\r\n\
             MaX-fOrWaRdS: 0068\r\n\
             i: some.id@192.168.1.11\r\n\
             cseq: 0009\r\n  INVITE\r\n\
             v:  SIP  / 2.0  / UDP     192.168.1.11 : 5060  ;\r\n  branch  =   z9hG4bKx1 ; RPORT ,\
             \r\n SIP  /    2.0   / TCP  spindle.example.com   ; branch=\r\n z9hG4bKx2\r\n\
             VIA: SIP/2.0/TLS [2001:db8::1]:5061;received=2001:db8::9;branch=z9hG4bKx3\r\n\
             s:\r\n\
             NewFangledHeader:   newfangled value\r\n continued newfangled value\r\n\
             UnknownHeaderWithUnusualValue: ;;,,;;,;\r\n\
             Content-Type: application/SDP ; charset=utf-8\r\n\
             AUTHORIZATION:   dIGEST {signed}\r\n\
             m:\"Quoted, string \\\"\\\"\" <sip:anna@192.168.1.11> ; newparam =\r\n newvalue ;\r\n  \
             secondparam ; q = 0.33\r\n\
             Record-Route:\r\n <sip:p1.example.com;lr;a=b,c>, <sip:p2.example.com;lr>\r\n\
             L: 5\r\n\r\nv=0\r\nwhat comes after the end"
        )
    });
    assert_eq!(
        ringing.all("Via"),
        [
            "SIP/2.0/UDP 192.168.1.11:5060;branch=z9hG4bKx1;received=192.168.1.11;rport=5060",
            "SIP  /    2.0   / TCP  spindle.example.com   ; branch= z9hG4bKx2",
            "SIP/2.0/TLS [2001:db8::1]:5061;received=2001:db8::9;branch=z9hG4bKx3",
        ]
    );
    assert_eq!(
        ringing.header("From"),
        "\"Anna; \\\\ \\\"A\\\", <sip:nobody@nowhere>;tag=no\" <sip:anna@192.168.1.2> ; tAG    = a1b2"
    );
    let to = "sip:102@192.168.1.2 ;  other = \"a;tag=no\";tag=";
    assert!(ringing.header("To").starts_with(to));
    assert_eq!(ringing.header("Call-ID"), "some.id@192.168.1.11");
    assert_eq!(ringing.header("CSeq"), "0009 INVITE");
    let routes = "<sip:p1.example.com;lr;a=b,c>, <sip:p2.example.com;lr>";
    assert_eq!(ringing.header("Record-Route"), routes);
}

#[test]
fn small_oddities() {
    for (from, to) in [
        // [lwsdisp] No space between the name and the address.
        ("From: \"A phone\" <", "From: caller<"),
        // A name that would need quotes, in an older character set or not at all.
        (FROM, "From: Bell, Alexander <sip:a@b>;tag=1\r\n"),
        (FROM, "From: Zoë <sip:a@b>;tag=1\r\n"),
        (FROM, "From: <sip:a@b;tag=no>;tag=1\r\n"),
        // [intmeth] Escaped signs that nobody can print.
        (
            FROM,
            "From: \"BEL:\\\u{7} NUL:\\\0 DEL:\\\u{7f}\" <sip:a@b>;tag=a-.!%*_+`'~\r\n",
        ),
        // [esc01, escnull, semiuri]
        (
            FROM,
            "From: <sip:sips%3Auser%40example.com;x=%00@example.net>;tag=1\r\n",
        ),
        // The address of the caller does not matter, because the password says who it is.
        (FROM, "From: <isbn:2983792873>;tag=1\r\n"),
        (FROM, "From: <tel:+61733334444;ext=5>;tag=1\r\n"),
        // [inv2543] Phones that follow the RFC before this one have no tag and no branch.
        (FROM, "From: <sip:a@b>\r\n"),
        (";branch=z9hG4bKd00000000000000a1.3", ""),
        // [badbranch]
        ("branch=z9hG4bKd00000000000000a1.3", "branch=z9hG4bK"),
        // [transports]
        ("SIP/2.0/UDP", "SIP/2.0/UNKNOWN"),
        (
            "Via: SIP/2.0/UDP 192.168.1.11:5060;",
            "Via: SIP/2.0/UDP a_b.example.com;ttl=1;x;y=\"z;,\";",
        ),
        // [zeromf]
        ("Max-Forwards: 70", "Max-Forwards: 0"),
        ("Max-Forwards: 70\r\n", ""),
        // [baddate] What nobody needs is not read.
        ("Max-Forwards: 70", "Date: Fri, 01 Jan 2010 16:00:00 EST"),
        (
            "Max-Forwards: 70",
            "Proxy-Require: nothing\r\nSupported: a, b\r\nUnknown:",
        ),
        ("Content-Type: application/sdp", "c: Application/SDP;a=b"),
        (
            "Contact: <sip:d00000000000000a1@192.168.1.11:5060>",
            "Contact: sip:a@b;x=y",
        ),
        (
            "Contact: <sip:d00000000000000a1@192.168.1.11:5060>",
            "Contact: <sips:a@[::1]:1;x>;y",
        ),
        // [badinv01] Semicolons with nothing between them.
        (";tag=from3", ";;tag=from3"),
        (";tag=from3", ";tag=from3;"),
        (TO, "To: <sip:102@192.168.1.2>;\r\n"),
        (TO, "To: <sip:102@192.168.1.2>;a=b; ;\r\n"),
        (";branch=", ";;branch="),
        (";branch=z9hG4bK", "; ;branch=z9hG4bKx;x="),
        ("a1@192.168.1.11:5060>", "a1@192.168.1.11:5060>;"),
        // Without a length, everything is the body.
        ("Content-Length: ", "Unknown: "),
    ] {
        let ringing = is_a_call(replaced(from, to));
        assert_eq!(ringing.all("From").len(), 1);
        assert!(!ringing.header("To").contains(";;"));
        assert!(!ringing.header("Via").contains(";;"));
    }
    // [longreq] Very long values.
    let long = "x".repeat(3000);
    let name = format!("From: \"{long}\" <sip:a@b>;tag={long}\r\n");
    let ringing = is_a_call(|invite| invite.replace(FROM, &name));
    assert_eq!(ringing.tag("From"), long);
    // Empty lines in front, which phones send to keep a way open.
    is_a_call(|invite| format!("\r\n\r\n{invite}"));
    // [dblreq] Something after the end.
    is_a_call(|invite| format!("{invite}INVITE sip:103@192.168.1.2 SIP/2.0\r\n\r\n"));
}

/// Only we know that, and a second word about it would confuse whoever reads the reply.
#[test]
fn a_phone_cannot_say_where_we_see_it() {
    for word in ["received=10.0.0.1;rport;", "Received=10.0.0.1;rport=1;"] {
        let ringing = is_a_call(replaced("rport;", word));
        let via = ringing.header("Via");
        assert!(via.ends_with(";received=192.168.1.11;rport=5060"), "{via}");
        assert_eq!(via.to_lowercase().matches("received").count(), 1, "{via}");
        assert_eq!(via.matches("rport").count(), 1, "{via}");
    }
}

#[test]
fn a_name_in_an_older_character_set() {
    let mut world = World::new();
    let mut anna = Phone::anna();
    let request = anna.request("OPTIONS", "sip:192.168.1.2", "<sip:a@b>", "");
    let mut bytes = request.into_bytes();
    let place = bytes
        .windows(7)
        .position(|part| part == b"A phone")
        .unwrap();
    bytes[place] = 0xeb;
    world.act(|sip, now, out| sip.received(now, path(ANNA_AT), &bytes, out));
    assert!(
        world
            .got_one(ANNA_AT, "200")
            .header("From")
            .contains("\"? phone\"")
    );
}

#[test]
fn requests_for_numbers_that_are_none() {
    for number in ["anna", "a%zz", "%C3%A9", "102%00"] {
        let mut world = World::new();
        Phone::anna().invite(&mut world, number);
        world.got_one(ANNA_AT, "404");
        world.no_event();
    }
    // [semiuri] What belongs to the number and what does not.
    for number in [
        "102;par=u%40example.net",
        "102:password",
        "%31%302",
        "1-0-2",
    ] {
        let mut world = World::new();
        Phone::anna().invite(&mut world, number);
        world.got_one(ANNA_AT, "100");
        let SignalEvent::Called { dialled, .. } = world.event() else {
            panic!("no call");
        };
        assert_eq!(dialled.as_str(), "102");
    }
}

#[test]
fn replies_of_phones_that_are_odd_but_right() {
    // [unreason, noreason]
    for status in ["180 = 2**3 * 5**2 \u{43d}\u{43e} ", "180 ", "180"] {
        let mut world = World::new();
        let (leg, invite) = ring_ben(&mut world, 1);
        let reply = invite.reply(status, "", "");
        let reply = reply
            .replace("Via: ", "v:\r\n ")
            .replace("CSeq: 1 INVITE", "cseq: 1   INVITE");
        world.send(BEN_AT, &reply);
        assert_eq!(world.event(), SignalEvent::Rings { leg, early: None });
    }
    let mut world = World::new();
    let (leg, invite) = ring_ben(&mut world, 1);
    let ok = invite.reply("200 OK", "ben", ANSWER);
    world.send(BEN_AT, &ok.replace(";tag=ben", ";;tag=ben; ;"));
    let answered = SignalEvent::Answered {
        leg,
        sdp: Some(sdp(ANSWER)),
    };
    assert_eq!(world.event(), answered);
    assert_eq!(world.got_one(BEN_AT, "ACK").tag("To"), "ben");
    // Sound before the answer, and an answer without it and without a place.
    let mut world = World::new();
    let (leg, invite) = ring_ben(&mut world, 1);
    world.send(BEN_AT, &invite.reply("183 Progress", "ben", ANSWER));
    let early = Some(sdp(ANSWER));
    assert_eq!(world.event(), SignalEvent::Rings { leg, early });
    let ok = invite.reply("200 OK", "ben", "");
    world.send(BEN_AT, &ok.replace("Contact:", "Unknown:"));
    assert_eq!(world.event(), SignalEvent::Answered { leg, sdp: None });
    let ack = world.got_one(BEN_AT, "ACK");
    assert_eq!(ack.start(), format!("ACK sip:{BEN}@{BEN_AT};x=y SIP/2.0"));
}

#[test]
fn an_older_phone_answers_without_a_tag() {
    let mut world = World::new();
    let (leg, invite) = ring_ben(&mut world, 1);
    let ok = invite.reply("200 OK", "", ANSWER);
    world.send(BEN_AT, &ok);
    world.event();
    let ack = world.got_one(BEN_AT, "ACK");
    assert_eq!(ack.header("To"), invite.header("To"));
    world.send(BEN_AT, &ok);
    assert_eq!(world.got_one(BEN_AT, "ACK"), ack);
    world.end(leg, Cause::HungUp);
    world.got_one(BEN_AT, "BYE");
}

#[test]
fn questions_outside_of_a_call() {
    let mut world = World::new();
    let mut anna = Phone::anna();
    for (method, code) in [
        ("OPTIONS", "200"),
        ("BYE", "481"),
        ("SUBSCRIBE", "405"),
        ("NOTIFY", "405"),
        ("REFER", "403"),
        // [intmeth, esc02] Any sign that a method can have, and one that only looks like another.
        ("!interesting-Method0123456789_*+`.%indeed'~", "405"),
        ("RE%47IST%45R", "405"),
        ("invite", "405"),
    ] {
        let request = anna.request(method, "sip:192.168.1.2", "<sip:a@b>", "");
        world.send(ANNA_AT, &request);
        let reply = world.got_one(ANNA_AT, code);
        let has_all = matches!(code, "200" | "405");
        assert_eq!(reply.all("Allow").len(), usize::from(has_all));
        world.send(ANNA_AT, &request);
        assert_eq!(world.got_one(ANNA_AT, code), reply);
        // The same in a call that does not exist.
        let request = anna.request(method, "sip:192.168.1.2", "<sip:a@b>;tag=none", "");
        world.send(ANNA_AT, &request);
        let reply = world.got_one(ANNA_AT, "481");
        assert_eq!(reply.header("To"), "<sip:a@b>;tag=none");
    }
    world.no_event();
    assert_eq!(world.sip.next_due(), None);
}

#[test]
fn a_question_that_needs_something_unknown() {
    let mut world = World::new();
    let mut anna = Phone::anna();
    for (more, code, unsupported) in [
        ("Require: 100rel,  x\r\n", "420", &["100rel, x"][..]),
        ("Require: a\r\nRequire: b\r\n", "420", &["a, b"]),
        ("Require: a,,b\r\n", "400", &[]),
        // It would only like to have this one.
        ("Supported: 100rel\r\n", "200", &[]),
    ] {
        let request = anna.request("OPTIONS", "sip:192.168.1.2", "<sip:a@b>", more);
        world.send(ANNA_AT, &request);
        let reply = world.got_one(ANNA_AT, code);
        assert_eq!(reply.all("Unsupported"), unsupported, "{more}");
    }
    world.no_event();
    assert_eq!(world.sip.next_due(), None);
}

#[test]
fn who_is_turned_away_is_counted() {
    let mut world = World::new();
    let mut anna = Phone::anna();
    let request = anna.request("OPTIONS", "sip:192.168.1.2", "<sip:a@b>", "");
    world.send(ANNA_AT, &request);
    world.got_one(ANNA_AT, "200");
    assert_eq!(world.sip.dropped(), []);
    for from in ["203.0.113.9:5060", "203.0.113.7:5060", "203.0.113.9:1"] {
        world.send(from, &request);
    }
    world.nothing_went_out();
    let told = [("203.0.113.9", 2), ("203.0.113.7", 1)];
    let told = told.map(|(who, count)| (who.parse::<IpAddr>().unwrap(), count));
    assert_eq!(world.sip.dropped(), told);
}

#[test]
fn a_message_can_pass_ten_machines() {
    let with = |name: &'static str, values: usize| {
        let value = match name {
            "Via" => "SIP/2.0/UDP a",
            _ => "<sip:a;lr>",
        };
        let line = format!("{name}: {}\r\nMax-Forwards", vec![value; values].join(","));
        move |message: &str| message.replacen("Max-Forwards", &line, 1)
    };
    // The phone is the first in `Via`.
    assert_eq!(is_a_call(with("Via", 9)).all("Via").len(), 10);
    is_refused(with("Via", 10), None);
    is_a_call(with("Record-Route", 10));
    is_refused(with("Record-Route", 11), Some("400"));
    // The same for the answer to a call of ours.
    for (values, is_good) in [(10, true), (11, false)] {
        let mut world = World::new();
        let (_, invite) = ring_ben(&mut world, 1);
        let ok = invite.reply("200 OK", "ben", ANSWER);
        let routes = vec!["<sip:a;lr>"; values].join(",");
        let ok = ok.replacen("Contact", &format!("Record-Route: {routes}\r\nContact"), 1);
        world.send(BEN_AT, &ok);
        assert_eq!(world.events.len(), usize::from(is_good));
    }
}

// Wrong.

#[test]
fn mistakes_that_get_a_reply() {
    for (from, to, code) in [
        (FROM, "From: <sip:a@b>;tag=\r\n", "400"),
        (FROM, "From: <sip:a@b>;tag=a b\r\n", "400"),
        // [clerr, ncl, mcl01]
        ("Content-Length: ", "Content-Length: 9", "400"),
        ("Content-Length: ", "Content-Length: -", "400"),
        ("Content-Length: ", "Content-Length: +", "400"),
        ("Content-Length: ", "Content-Length: a", "400"),
        (
            "Content-Length: ",
            "Content-Length: 99999999999999999999999",
            "400",
        ),
        (
            "Content-Length: ",
            "Content-Length: 5\r\nContent-Length: ",
            "400",
        ),
        // [scalar02]
        ("CSeq: 3 ", "CSeq: 36893488147419103232 ", "400"),
        ("CSeq: 3 ", "CSeq: 2147483648 ", "400"),
        ("CSeq: 3 ", "CSeq: -3 ", "400"),
        ("CSeq: 3 ", "CSeq: ", "400"),
        // [quotbal]
        (TO, "To: \"Mr. J. User <sip:102@192.168.1.2>\r\n", "400"),
        (TO, "To: <sip:102@192.168.1.2\r\n", "400"),
        (TO, "To: sip:102@192.168.1.2>\r\n", "400"),
        (TO, "To: \"Anna\" sip:102@192.168.1.2\r\n", "400"),
        // [ltgtruri, lwsruri, lwsstart, trws, escruri]
        (START, "INVITE <sip:102@192.168.1.2> SIP/2.0\r\n", "400"),
        (
            START,
            "INVITE sip:102@192.168.1.2; user=phone SIP/2.0\r\n",
            "400",
        ),
        (START, "INVITE  sip:102@192.168.1.2 SIP/2.0\r\n", "400"),
        (START, "INVITE sip:102@192.168.1.2  SIP/2.0\r\n", "400"),
        (START, "INVITE sip:102@192.168.1.2 SIP/2.0 \r\n", "400"),
        (
            START,
            "INVITE sip:102@192.168.1.2?Route=%3Csip:a%3E SIP/2.0\r\n",
            "400",
        ),
        (START, "INVITE sip:102@192.168.1.2\r\n", "400"),
        (START, "INVITE sip: SIP/2.0\r\n", "400"),
        (START, "INVITE sip:102@ SIP/2.0\r\n", "400"),
        (START, "INVITE sip:@192.168.1.2 SIP/2.0\r\n", "400"),
        (START, "INVITE sip:102@a@b SIP/2.0\r\n", "400"),
        (START, "INVITE sip:102@a:99999 SIP/2.0\r\n", "400"),
        (START, "INVITE sip:102@a:0 SIP/2.0\r\n", "400"),
        (START, "INVITE sip:102@[::1 SIP/2.0\r\n", "400"),
        (START, "INVITE sip:102@[::1]5060 SIP/2.0\r\n", "400"),
        (START, "INVITE sip:102@[a] SIP/2.0\r\n", "400"),
        (START, "INVITE sip:102@a/b SIP/2.0\r\n", "400"),
        (START, "INVITE 102 SIP/2.0\r\n", "400"),
        // [badaspec]
        (TO, "To: <sip:102@192.168.1.2 >\r\n", "400"),
        // [badvers]
        ("SIP/2.0\r\n", "SIP/7.0\r\n", "505"),
        ("SIP/2.0\r\n", "HTTP/1.1\r\n", "400"),
        // [mismatch01, mismatch02]
        ("3 INVITE\r\n", "3 OPTIONS\r\n", "400"),
        ("INVITE ", "NEWMETHOD ", "400"),
        // [unkscm, novelsc]
        (
            START,
            "INVITE nobodyKnowsThisScheme:totallyopaquecontent SIP/2.0\r\n",
            "416",
        ),
        (
            START,
            "INVITE soap.beep://192.0.2.103:3002 SIP/2.0\r\n",
            "416",
        ),
        // [bext01]
        (
            "Max-Forwards: 70",
            "Require: nothingSupportsThis, \r\n 100rel",
            "420",
        ),
        ("Max-Forwards: 70", "Require: ,", "400"),
        // [invut, mpart01]
        ("application/sdp", "application/unknownformat", "415"),
        (
            "application/sdp",
            "multipart/mixed;boundary=7a9cbec02ceef655",
            "415",
        ),
        ("Content-Type: ", "Unknown: ", "415"),
        // [multi01]
        (
            FROM,
            "From: <sip:a@b>;tag=1\r\nFrom: <sip:c@d>;tag=2\r\n",
            "400",
        ),
        (TO, "To: <sip:a@b>\r\nt: <sip:c@d>\r\n", "400"),
        ("Call-ID: ", "Call-ID: a\r\ni: ", "400"),
        ("Call-ID: ", "Call-ID: a b", "400"),
        ("CSeq: ", "CSeq: 5 INVITE\r\nCSeq: ", "400"),
        // [regbadct, insuf] A call has to say where later requests go.
        ("Contact: <", "Contact: sip:a@b?c, <", "400"),
        ("Contact: ", "Contact: <sip:a@b>, ", "400"),
        ("Contact: ", "Unknown: ", "400"),
        ("Contact: <sip:", "Contact: <tel:", "400"),
    ] {
        is_refused(replaced(from, to), Some(code));
    }
}

#[test]
fn a_call_without_an_offer() {
    // [sdp01] The phone wants ours first.
    let without = |invite: &str| {
        let (head, _) = invite.split_once("Content-Type").unwrap();
        format!("{head}\r\n")
    };
    let (mut world, got) = invite_with(without);
    assert_eq!(got[0].what(), "100");
    assert!(matches!(
        world.event(),
        SignalEvent::Called { sdp: None, .. }
    ));
}

#[test]
fn what_a_refused_extension_is_told() {
    let (_, got) = invite_with(replaced("Max-Forwards: 70", "Require: a, b"));
    assert_eq!(got[0].header("Unsupported"), "a, b");
    let (_, got) = invite_with(replaced("application/sdp", "text/plain"));
    assert_eq!(got[0].header("Accept"), "application/sdp");
}

#[test]
fn mistakes_that_get_none() {
    for (from, to) in [
        // [insuf] Nobody can say whom the reply is for.
        ("From: ", "Unknown: "),
        ("To: ", "Unknown: "),
        ("Call-ID: ", "Unknown: "),
        ("CSeq: ", "Unknown: "),
        ("Via: ", "Unknown: "),
        ("Via: ", "Via: ;;,;,,"),
        ("Via: SIP/2.0/UDP ", "Via: SIP/3.0/UDP "),
        ("Via: SIP/2.0/UDP ", "Via: HTTP/2.0/UDP "),
        ("Via: SIP/2.0/UDP ", "Via: SIP/2.0/UDP"),
        ("Via: SIP/2.0/UDP ", "Via: SIP/2.0/UDP a b"),
        (";branch=", ";branch=a b"),
        // Lines that are none.
        ("Max-Forwards: 70", "Max-Forwards 70"),
        ("Max-Forwards: 70", ": 70"),
        ("Max-Forwards: 70", "Max Forwards: 70"),
        ("Max-Forwards: 70\r\n", "Max-Forwards: 70\n"),
        ("Max-Forwards: 70\r\n", "Max-Forwards: 70\r"),
        ("Max-Forwards: 70", "Max-Forwards: 7\n0"),
        ("Max-Forwards: 70", "Max-Forwards: 7\r0"),
        (
            START,
            "INVITE sip:102@192.168.1.2 SIP/2.0\r\n Evil: yes\r\n",
        ),
        ("INVITE sip:", "IN/VITE sip:"),
        ("INVITE sip:", " INVITE sip:"),
        // An ACK never gets a reply, whatever is wrong with it.
        (
            "INVITE sip:102@192.168.1.2 SIP/2.0",
            "ACK sip:102@192.168.1.2 SIP/7.0",
        ),
    ] {
        is_refused(replaced(from, to), None);
    }
    is_refused(|invite| invite.replace("\r\n\r\n", "\r\n"), None);
    is_refused(|invite| invite.replace("\r\n", "\n"), None);
    is_refused(|invite| invite[..200].to_owned(), None);
}

#[test]
fn replies_with_mistakes_are_dropped() {
    for (from, to) in [
        // [scalarlg, bigcode]
        ("CSeq: 1 ", "CSeq: 9292394834772304023312 "),
        ("SIP/2.0 200", "SIP/2.0 4294967301"),
        ("SIP/2.0 200", "SIP/2.0 65736"),
        ("SIP/2.0 200", "SIP/2.0 099"),
        ("SIP/2.0 200", "SIP/2.0 700"),
        ("SIP/2.0 200", "SIP/2.0 +20"),
        ("SIP/2.0 200", "SIP/2.0 +200"),
        ("SIP/2.0 200", "SIP/2.0 0200"),
        ("SIP/2.0 200", "SIP/2.0  200"),
        ("SIP/2.0 200", "SIP/7.0 200"),
        ("SIP/2.0 200", "sip/2.0 200"),
        // [bcast] It is for someone else.
        (
            "Via: ",
            "Via: SIP/2.0/UDP 255.255.255.255;branch=z9hG4bK1\r\nVia: ",
        ),
        // It is for someone behind us, and nobody is.
        (
            "From: ",
            "Via: SIP/2.0/UDP 192.0.2.198;branch=z9hG4bK1\r\nFrom: ",
        ),
        (
            "Via: ",
            "Via: SIP/2.0/UDP 192.0.2.198;branch=z9hG4bK1saber23\r\nUnknown: ",
        ),
        ("Via: ", "Unknown: "),
        ("Content-Length: ", "Content-Length: 9"),
        ("Call-ID: ", "Call-ID: a\r\nCall-ID: "),
    ] {
        let mut world = World::new();
        let (_, invite) = ring_ben(&mut world, 1);
        let ok = invite.reply("200 OK", "ben", ANSWER);
        assert!(ok.contains(from), "{from}");
        world.send(BEN_AT, &ok.replacen(from, to, 1));
        world.nothing_went_out();
        world.no_event();
    }
}

#[test]
fn a_reply_with_two_places_or_a_wrong_one_is_still_an_answer() {
    for (contact, target) in [
        ("<sip:x@y>, <sip:z@y>", "sip:x@y".to_owned()),
        ("<tel:101>", format!("sip:{BEN}@{BEN_AT};x=y")),
        ("<sip:x@y?Evil=yes>", format!("sip:{BEN}@{BEN_AT};x=y")),
        ("\"", format!("sip:{BEN}@{BEN_AT};x=y")),
    ] {
        let mut world = World::new();
        let (_, invite) = ring_ben(&mut world, 1);
        let ok = invite.reply("200 OK", "ben", ANSWER);
        let ok = ok.replace(&format!("<sip:ben@{BEN_AT}>"), contact);
        world.send(BEN_AT, &ok);
        world.event();
        let ack = world.got_one(BEN_AT, "ACK");
        assert_eq!(ack.start(), format!("ACK {target} SIP/2.0"));
    }
}
