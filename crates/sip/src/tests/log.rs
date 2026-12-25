//! What the log says of a phone that is refused. The phone itself hears no more than that it is, or
//! anybody could find out which names there are.

use super::*;

const SERVER: &str = "sip:192.168.1.2";
const NOBODY: &str = "d00000000000000ff";

/// A request to sign in that answers a challenge. It has not been sent yet.
fn signed(world: &mut World, phone: &mut Phone) -> String {
    let to = format!("<sip:{}@192.168.1.2>", phone.id);
    let contact = format!("Contact: <sip:a@{}>\r\n", phone.at);
    let first = phone.request("REGISTER", SERVER, &to, &contact);
    world.send(&phone.at, &first);
    phone.take_challenge(&world.got_one(&phone.at, "401"));
    phone.request("REGISTER", SERVER, &to, &contact)
}

/// What the log says when this comes from there.
fn said(world: &mut World, from: &str, message: &str) -> Vec<String> {
    let lines = Lines::default();
    with_log(&lines, || world.send(from, message));
    world.packets.clear();
    std::mem::take(&mut *lines.lock().unwrap())
}

#[track_caller]
fn one_line(lines: &[String], parts: &[&str]) {
    let [line] = lines else {
        panic!("not one: {lines:?}");
    };
    for part in parts {
        assert!(line.contains(part), "no {part:?} in {line}");
    }
}

#[test]
fn it_says_why_a_phone_is_refused() {
    for (from, to, why) in [
        (
            "Digest ",
            "Basic ",
            "Authorization is not of the kind Digest",
        ),
        ("qop=auth, ", "", "Authorization has no qop=auth"),
        ("=MD5", "=SHA-256", "has another algorithm than MD5"),
        ("\"rusterisk\"", "\"other\"", "is for another realm"),
        (
            "cnonce=\"c0\", ",
            "",
            "Authorization does not have all parts",
        ),
        (
            "cnonce=\"c0\"",
            "cnonce=\"c0",
            "Authorization cannot be read",
        ),
        ("nc=0", "nc=", "Authorization cannot be read"),
        (
            "REGISTER sip:192.168.1.2 ",
            "REGISTER sip:192.168.1.3 ",
            "the uri that it signed is not the one of its request",
        ),
        (
            "REGISTER sip:",
            "REGISTER name:",
            "an address of an unknown kind",
        ),
        (
            "REGISTER sip:",
            "REGISTER sip:@",
            "address in its first line",
        ),
        ("SIP/2.0\r\nVia", "SIP/3.0\r\nVia", "it is not SIP/2.0"),
        (
            "From: \"A phone\"",
            "From: \"A phone",
            "a mistake in its From",
        ),
        ("To: ", "To: \"", "a mistake in its To"),
        ("Call-ID: ", "Call-ID: a ", "a mistake in its Call-ID"),
        ("2 REGISTER", "2 INVITE", "its CSeq has another method"),
        ("Length: 0", "Length: 9", "a mistake in its Content-Length"),
        ("Via: ", "Via ", "a line of it is not a header"),
        (
            "Max-Forwards: 70",
            "Require: 100rel, a\u{1b}b",
            "it requires 100rel,?a?b",
        ),
    ] {
        let mut world = World::new();
        let request = signed(&mut world, &mut Phone::ben());
        assert!(request.contains(from), "{from}");
        let request = request.replace(from, to);
        let lines = said(&mut world, BEN_AT, &request);
        one_line(&lines, &[why, "address=192.168.1.12", "unsaid=0"]);
        world.no_event();
    }
}

/// Anna's phone calls this number, with something else in place of a part of its message.
pub fn broken_call(number: &str, from: &str, to: &str) -> String {
    let uri = format!("sip:{number}@192.168.1.2");
    let more = format!("Contact: <sip:a@{ANNA_AT}>\r\nUser-Agent: A phone\r\n");
    let invite = Phone::anna().request("INVITE", &uri, &format!("<{uri}>"), &more);
    assert!(invite.contains(from), "{from:?}");
    invite.replacen(from, to, 1)
}

/// A call for help that cannot be read.
pub struct Unread {
    pub call: String,
    pub why: &'static str,
    /// Whether it says who has sent it.
    pub can_be_told: bool,
}

pub fn unread_calls_for_help() -> Vec<Unread> {
    let too_long = "x".repeat(types::limits::SIP_BYTES_UDP);
    let too_long = format!("\r\nX: {too_long}\r\n\r\n");
    let long_body = format!("\r\n{too_long}");
    let too_many = "X: y\r\n".repeat(types::limits::SIP_HEADERS);
    let too_many_first = format!("{too_many}Via: ");
    let too_many_last = format!("{too_many}Contact: ");
    let uri = "sip:000@192.168.1.2 ";
    let calls = [
        ("Call-ID: ", "Call-ID: a ", "a mistake in its Call-ID", true),
        ("Via: ", "Via ", "a line of it is not a header", false),
        ("Via: ", "Via: a", "nobody can answer it", false),
        ("From: ", "X: ", "nobody can answer it", false),
        ("To: ", "To ", "a line of it is not a header", false),
        ("CSeq: ", "X: ", "nobody can answer it", false),
        (
            "Contact: ",
            "Contact ",
            "a line of it is not a header",
            true,
        ),
        ("\r\nVia", "\nVia", "ends in an unusual way", true),
        ("\r\n\r\n", "", "its headers do not end", true),
        ("\r\n\r\n", too_long.as_str(), "it is too long", true),
        ("\r\n\r\n", long_body.as_str(), "it is too long", true),
        ("Via: ", too_many_first.as_str(), "too many headers", false),
        (
            "Contact: ",
            too_many_last.as_str(),
            "too many headers",
            true,
        ),
        ("INVITE", "\r\n\r\nINVITE", "a mistake in its Call-ID", true),
        ("SIP/2.0", "SIP/3.0", "it is not SIP/2.0", true),
        ("INVITE ", "INVITE  ", "a mistake in its first line", true),
        (
            uri,
            "<sip:000@192.168.1.2> ",
            "address in its first line",
            true,
        ),
        (
            uri,
            "sip:+61000@a;b=\"c\" ",
            "address in its first line",
            true,
        ),
        (uri, "000@192.168.1.2 ", "address in its first line", true),
        (
            uri,
            "000@192.168.1.2:5060 ",
            "address in its first line",
            true,
        ),
        (uri, "<000@192.168.1.2> ", "address in its first line", true),
        (uri, "tel:000 ", "a mistake in its Call-ID", true),
        (uri, "urn:service:sos ", "a mistake in its Call-ID", true),
    ];
    let calls = calls.map(|(from, to, why, can_be_told)| {
        let call = broken_call("000", from, to);
        // This is wrong as well, for those that have no mistake yet.
        let call = match why.ends_with("Call-ID") {
            true => call.replace("Call-ID: 1@", "Call-ID: a 1@"),
            false => call,
        };
        Unread {
            call,
            why,
            can_be_told,
        }
    });
    calls.into()
}

#[test]
fn a_call_for_help_that_cannot_be_read_has_a_line_of_its_own() {
    for Unread { call, why, .. } in unread_calls_for_help() {
        let mut world = World::new();
        let lines = said(&mut world, ANNA_AT, &call);
        one_line(&lines, &["call to emergency services cannot be read", why]);
        one_line(&lines, &["ERROR ", "unsaid=0 ", "address=192.168.1.11 "]);
        world.no_event();
    }
    for (from, to) in [
        ("000", "102"),
        ("sip:000@", "102@"),
        ("000", "0001"),
        ("000@192.168.1.2 ", "a@000 "),
        ("INVITE ", "OPTIONS "),
        ("INVITE ", "a INVITE "),
    ] {
        let call = broken_call("000", from, to).replace("CSeq: ", "CSeq: a ");
        let lines = said(&mut World::new(), ANNA_AT, &call);
        one_line(&lines, &["a message that cannot be used"]);
    }
}

#[test]
fn other_messages_do_not_hide_a_call_for_help_that_cannot_be_read() {
    let call = |number| broken_call(number, "Call-ID: ", "Call-ID: a ");
    let mut world = World::new();
    for n in 0..1000 {
        let lines = said(&mut world, BEN_AT, &call("102"));
        assert_eq!(lines.len(), usize::from(n == 0));
    }
    let lines = said(&mut world, ANNA_AT, &call("000"));
    one_line(&lines, &["emergency services", "address=192.168.1.11 "]);
    // It can have a line every minute.
    for _ in 0..3 {
        world.wait(19.9);
        assert_eq!(said(&mut world, ANNA_AT, &call("000")), [""; 0]);
    }
    world.wait(0.3);
    let lines = said(&mut world, ANNA_AT, &call("000"));
    one_line(&lines, &["emergency services", "unsaid=3 "]);
}

#[test]
fn it_says_which_name_or_password_is_wrong() {
    for (id, why) in [
        (BEN, "its password is wrong"),
        (NOBODY, "no phone has this username"),
    ] {
        let mut world = World::new();
        let request = signed(&mut world, &mut Phone::new(id, "wrong", BEN_AT));
        let lines = said(&mut world, BEN_AT, &request);
        one_line(&lines, &[why, "username=d000... ", "address=192.168.1.12"]);
    }
}

/// Every other test looks for whole names as well, in all lines that come up in it.
#[test]
fn a_line_has_only_the_beginning_of_the_name_of_a_phone() {
    // Also while there is no list of phones.
    let mut world = World::with(site(&[]));
    let request = signed(&mut world, &mut Phone::new(BEN, "ben's", BEN_AT));
    let lines = said(&mut world, BEN_AT, &request);
    one_line(&lines, &["username=d000... "]);

    let mut world = World::new();
    let mut ben = Phone::ben();
    let request = signed(&mut world, &mut ben);
    let other = request.replacen(SERVER, "sip:192.168.1.3", 1);
    let lines = said(&mut world, BEN_AT, &other);
    one_line(&lines, &["the uri that it signed", "device=d000... "]);
    let to = format!("<sip:{ANNA}@192.168.1.2>");
    let request = ben.request("REGISTER", SERVER, &to, "");
    let lines = said(&mut world, BEN_AT, &request);
    let parts = [
        "could not register",
        "device=d000... ",
        "address=192.168.1.12 ",
    ];
    one_line(&lines, &parts);

    let line = |text: &str| Line(text.into()).has_the_name_of_a_phone();
    assert!(line(&format!("username={NOBODY}")));
    assert!(line(&format!("a{BEN}0")));
    assert!(!line("username=d000... (17 characters, an ID has 17)"));
}

/// People put the password into the field for the name.
#[test]
fn a_password_in_the_wrong_field_stays_out_of_the_log() {
    let password = "a-password-that-someone-has-typed";
    for (user, shown) in [
        (password, "username=a-pa... (33 characters, an ID has 17)"),
        ("ben", "username=ben... (3 characters, an ID has 17)"),
        // The letter O in place of a zero.
        ("d0000000000000Ob2", "username=d000... (17 characters,"),
        ("a\u{1b}[2J", "username=a?[2... (5 characters,"),
    ] {
        let mut world = World::new();
        let request = signed(&mut world, &mut Phone::ben());
        let theirs = format!("username=\"{user}\"");
        let request = request.replace(&format!("username=\"{BEN}\""), &theirs);
        let lines = said(&mut world, BEN_AT, &request);
        one_line(&lines, &["no phone has this username", shown]);
        assert!(!lines[0].contains(password), "{lines:?}");
    }
}

/// To write a line takes time, and somebody could measure that.
#[test]
fn whether_there_is_a_line_does_not_say_whether_there_is_a_name() {
    for (first, second) in [(BEN, NOBODY), (NOBODY, BEN), (BEN, ANNA)] {
        let mut world = World::new();
        for (id, count) in [(first, 1), (second, 0)] {
            let request = signed(&mut world, &mut Phone::new(id, "wrong", BEN_AT));
            let lines = said(&mut world, BEN_AT, &request);
            assert_eq!(lines.len(), count, "{first}, then {second}: {lines:?}");
        }
    }
}

#[test]
fn it_says_that_a_phone_is_in_another_network() {
    let mut world = World::new();
    let request = signed(&mut world, &mut Phone::ben());
    let lines = said(&mut world, "203.0.113.9:5060", &request);
    let parts = ["a network where no phone", "address=203.0.113.9"];
    one_line(&lines, &parts);
    one_line(&lines, &["packets=1 ", "addresses=1 "]);
    // It may never stop, so an hour of it is one line.
    for from in ["203.0.113.9:5060", "203.0.113.10:5060", "203.0.113.9:1"] {
        world.wait(1000.0);
        assert_eq!(said(&mut world, from, &request), [""; 0]);
    }
    world.wait(600.0);
    let lines = said(&mut world, "203.0.113.11:5060", &request);
    one_line(&lines, &["packets=4 ", "addresses=3 "]);
}

/// After a power cut that may be all of them.
#[test]
fn phones_that_do_not_come_back_have_one_line_in_ten_seconds() {
    let lines = Lines::default();
    with_log(&lines, || {
        let mut world = World::new();
        world.phones_say_yes = false;
        for (id, password, at) in [(ANNA, "anna's", ANNA_AT), (BEN, "ben's", BEN_AT)] {
            Phone::new(id, password, at).register(&mut world);
        }
        world.wait(332.0);
        assert_eq!(world.events.len(), 2);
    });
    let lines = lines.lock().unwrap();
    let is_about = |line: &&String| line.contains("did not sign in again in time");
    let about: Vec<String> = lines.iter().filter(is_about).cloned().collect();
    one_line(&about, &["unsaid=0 ", SHORT, "address=192.168.1.11:5060"]);
}

#[test]
fn a_phone_that_works_is_not_mentioned() {
    let lines = Lines::default();
    with_log(&lines, || {
        let mut world = World::new();
        let mut ben = Phone::ben();
        ben.register(&mut world);
        world.send(BEN_AT, "\r\n\r\n");
        ben.invite(&mut world, "101");
        world.got_one(BEN_AT, "100");
        world.event();
        world.wait(301.0);
        world.packets.clear();
        // The challenge is too old.
        ben.invite(&mut world, "101");
        world.got_one(BEN_AT, "401");
    });
    assert_eq!(*lines.lock().unwrap(), [""; 0]);
}

#[test]
fn every_reason_is_said_once_in_ten_seconds() {
    let lines = Lines::default();
    with_log(&lines, || {
        let mut world = World::new();
        let request = signed(&mut world, &mut Phone::ben());
        let send_all = |world: &mut World| {
            for (from, to) in [
                (BEN, "nonsense"),
                ("qop=auth, ", ""),
                ("REGISTER sip:192", "REGISTER sip:193"),
                ("Call-ID: ", "Call-ID: a "),
            ] {
                world.send(BEN_AT, &request.replace(from, to));
            }
        };
        for _ in 0..50 {
            send_all(&mut world);
        }
        assert_eq!(lines.lock().unwrap().len(), 4);
        world.wait(9.9);
        send_all(&mut world);
        assert_eq!(lines.lock().unwrap().len(), 4);
        world.wait(0.1);
        send_all(&mut world);
    });
    let lines = lines.lock().unwrap();
    assert_eq!(lines.len(), 8);
    assert!(lines[..4].iter().all(|line| line.contains("unsaid=0")));
    assert!(lines[4..].iter().all(|line| line.contains("unsaid=50")));
}
