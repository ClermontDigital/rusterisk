//! The parser gets any bytes. Whoever can be answered gets a reply that is a whole message. What a
//! provider says beyond that is read as well.

#![no_main]

use libfuzzer_sys::fuzz_target;

use crate::{
    message::{Content, Echo, Name, Parsed, Uri, parse, whom_to_tell},
    provider::{callers, challenges, is_hidden, min_expires, retry_after, seen_at, signed_in},
};

/// Nobody outside of `sip` can reach it, so it is taken from its file.
#[allow(dead_code)]
#[path = "../../src/message.rs"]
mod message;
#[allow(dead_code)]
#[path = "../../src/provider.rs"]
mod provider;

fuzz_target!(|bytes: &[u8]| {
    let source = "192.168.1.5:5060".parse().ok();
    if let Some(echo) = whom_to_tell(bytes, source) {
        check(&echo);
    }
    let echo = match parse(bytes, source) {
        Ok(Parsed::Request(request)) => {
            let _ = (request.contact(), request.any_contact(), request.refer());
            let _ = (callers(&request), is_hidden(&request));
            let plain = request.plain();
            assert!(!matches!(plain.content, Content::Other(_)), "{plain:?}");
            request.echo
        }
        Ok(Parsed::Refused { echo, .. }) => echo,
        Ok(Parsed::Response(response)) => {
            let headers = &response.headers;
            for name in [Name::WwwAuthenticate, Name::ProxyAuthenticate] {
                challenges(headers, name).for_each(drop);
            }
            let ours = Uri::read("sip:rusterisk@198.51.100.7:5062").expect("an address");
            let _ = (signed_in(headers, &ours), seen_at(headers));
            let _ = (min_expires(headers), retry_after(headers));
            return;
        }
        Err(_) => return,
    };
    check(&echo);
});

/// Whether a reply is a whole message.
fn check(echo: &Echo) {
    let reply = echo.reply(400, "ours").finish(None);
    let reply = String::from_utf8(reply).expect("a reply is text");
    let (head, body) = reply.split_once("\r\n\r\n").expect("the headers end");
    assert_eq!(body, "", "the headers end too early");
    let mut lines = head.split("\r\n");
    assert_eq!(lines.next(), Some("SIP/2.0 400 Bad Request"));
    for line in lines {
        assert!(!line.contains(['\r', '\n']), "half of a line end: {line:?}");
        assert!(line.contains(": "), "not a header: {line:?}");
    }
}
