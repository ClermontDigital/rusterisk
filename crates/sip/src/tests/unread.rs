//! Calls for help that cannot be read. Nobody can take one, and a phone that hears so at once can
//! try something else.

use types::limits;

use super::{
    log::{Unread, broken_call, unread_calls_for_help},
    *,
};

#[test]
fn whoever_can_be_told_hears_that_nobody_takes_the_call() {
    for unread in unread_calls_for_help() {
        let Unread { call, why, .. } = &unread;
        let mut world = World::new();
        world.send(ANNA_AT, call);
        if unread.can_be_told {
            let reply = world.got_one(ANNA_AT, "503");
            assert_eq!(reply.all("Retry-After"), [""; 0], "{why}");
            assert!(reply.text.len() <= call.len(), "{why}");
            let call = Got { text: call.clone() };
            for name in ["From", "Call-ID", "CSeq"] {
                let line = format!("\r\n{name}: {}\r\n", reply.header(name));
                assert!(call.text.contains(&line), "{why}: {line}");
            }
            let to = format!("\r\nTo: {}", reply.header("To"));
            let (to, tag) = to.split_once(";tag=").expect("a tag");
            assert!(call.text.contains(&format!("{to}\r\n")), "{why}: {to}");
            assert_eq!(tag.len(), 16, "{why}");
            let branch = "branch=z9hG4bKd00000000000000a1.1";
            assert!(reply.header("Via").contains(branch), "{why}");
            // The phone sends it again if the reply is lost.
            world.wait(0.5);
            world.send(ANNA_AT, &call.text);
            assert_eq!(world.got_one(ANNA_AT, "503"), reply, "{why}");
        } else {
            world.nothing_went_out();
        }
        world.no_event();
        world.no_leg_is_left();
        assert_eq!(world.sip.next_due(), None, "{why}");
    }
}

#[test]
fn from_another_network_there_is_no_reply() {
    for Unread { call, .. } in unread_calls_for_help() {
        let mut world = World::new();
        world.send("203.0.113.9:5060", &call);
        world.receive(
            Path::Udp {
                socket: 1,
                remote: ANNA_AT.parse().unwrap(),
            },
            &call,
        );
        world.nothing_went_out();
        world.no_event();
    }
}

#[test]
fn any_other_call_is_refused_for_what_is_wrong_with_it() {
    let too_long = format!("X: {}\r\nContact: ", "x".repeat(limits::SIP_BYTES_UDP));
    let too_many = "X: y\r\n".repeat(limits::SIP_HEADERS) + "Contact: ";
    for (from, to, code) in [
        ("Call-ID: ", "Call-ID: a ", Some("400")),
        ("INVITE ", "INVITE  ", Some("400")),
        ("SIP/2.0", "SIP/3.0", Some("505")),
        ("INVITE sip:", "INVITE name:", Some("416")),
        ("Contact: ", "Contact ", None),
        ("\r\nVia", "\nVia", None),
        ("\r\n\r\n", "", None),
        ("Contact: ", too_long.as_str(), None),
        ("Contact: ", too_many.as_str(), None),
    ] {
        let mut world = World::new();
        world.send(ANNA_AT, &broken_call("102", from, to));
        let got = world.got(ANNA_AT);
        let codes: Vec<&str> = got.iter().map(Got::what).collect();
        assert_eq!(codes, Vec::from_iter(code), "{to}");
    }
    // Only a call is one for help.
    let mut world = World::new();
    world.send(ANNA_AT, &broken_call("000", "INVITE ", "OPTIONS "));
    world.got_one(ANNA_AT, "400");
}

#[test]
fn the_reply_goes_where_the_phone_listens() {
    let mut world = World::new();
    let call = broken_call("000", "11:5060;rport", "11:5062");
    world.send(ANNA_AT, &call.replacen("Call-ID: ", "Call-ID: a ", 1));
    world.got_one("192.168.1.11:5062", "503");
}

/// Anyone can write the address of someone else on a call.
#[test]
fn a_reply_is_never_longer_than_the_call() {
    let call = |more: usize| {
        let more = "y".repeat(more);
        format!(
            "INVITE sip:000@a SIP/3.0\r\nv:SIP/2.0/UDP a\r\nf:<sip:a>\r\nt:<sip:a>\r\ni:1\r\n\
             CSeq:1 INVITE\r\nx:{more}\r\n\r\n"
        )
    };
    let mut world = World::new();
    world.send(ANNA_AT, &call(500));
    let length = world.got_one(ANNA_AT, "503").text.len();
    let more = length - call(0).len();
    world.send(ANNA_AT, &call(more));
    world.got_one(ANNA_AT, "503");
    world.send(ANNA_AT, &call(more - 1));
    world.nothing_went_out();
}
