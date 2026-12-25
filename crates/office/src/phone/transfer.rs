//! A phone gives its call to somebody else (`REFER`, RFC 3515), or joins two of its calls
//! (`Replaces`, RFC 3891 and RFC 5589). What it hears of that comes in one `NOTIFY`.

use std::time::Duration;

use super::{Phone, State};
use crate::message::{Message, Start, address, tag};

/// What a phone does once it has given a call away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GivenAway {
    /// It waits until the other side hangs up.
    Waits,
    /// It hangs up as soon as the other side has agreed.
    HangsUp,
    /// It hangs up when it has heard what became of it.
    HangsUpAfterNews,
}

/// What came of one attempt to give a call away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transfer {
    /// The last reply. 0 is nothing at all.
    pub code: Option<u16>,
    pub has_news: bool,
    /// Of the `REFER` that this is about.
    number: u64,
}

impl Phone {
    /// To whoever has this number, without asking there.
    pub fn transfer(&mut self, now: Duration, call: usize, number: &str) {
        let to = format!("<sip:{number}@{}>", self.office.ip());
        self.refer(now, call, to);
    }

    /// Whoever talks in this call shall talk to whoever is in the other one.
    pub fn join(&mut self, now: Duration, call: usize, other: usize) {
        let Some(it) = self.calls.get(other) else {
            return;
        };
        let [theirs, ours] = [&it.there, &it.here].map(|end| tag(end).unwrap_or_default());
        // Seen from the other side (RFC 3891, 3). Some phones write it as they see it themselves.
        let (to, from) = match self.habits.swaps_tags {
            true => (ours, theirs),
            false => (theirs, ours),
        };
        let replaces = format!("{};to-tag={to};from-tag={from}", it.id);
        let to = format!("<{}?Replaces={}>", address(&it.there), escaped(&replaces));
        self.refer(now, call, to);
    }

    fn refer(&mut self, now: Duration, call: usize, to: String) {
        let is_up = self.calls.get(call).map(|it| it.state) == Some(State::Talking);
        if !is_up {
            return;
        }
        let Some(refer) = self.request_in_call("REFER", call) else {
            return;
        };
        let mut refer = refer
            .with("Contact", format!("<{}>", self.contact()))
            .with("Refer-To", to)
            .with(
                "Referred-By",
                format!("<sip:{}@{}>", self.user, self.office.ip()),
            );
        if self.habits.wants_no_news {
            refer = refer.with("Refer-Sub", "false");
        }
        if let (Some(it), Some((number, _))) = (self.calls.get_mut(call), refer.cseq()) {
            it.transfers.push(Transfer {
                code: None,
                has_news: false,
                number,
            });
        }
        self.send(now, refer, Some(call));
    }

    pub(super) fn refer_replied(
        &mut self,
        now: Duration,
        (message, code): (&Message, u16),
        call: usize,
        refer: Message,
    ) -> Result<(), String> {
        if code < 200 {
            return Err(format!("{code} for a request that is no INVITE"));
        }
        let has_ended = self.has_ended(call);
        if code == 401 && self.take_challenge(message)? && !has_ended {
            self.refer_again(now, call, refer);
            return Ok(());
        }
        self.has_come_of_it(call, code);
        if has_ended {
            return Ok(());
        }
        match code {
            202 => {
                if self.habits.given_away == GivenAway::HangsUp {
                    self.bye(now, call);
                }
                let is_quiet = message.get("Refer-Sub") == Some("false");
                if is_quiet != self.habits.wants_no_news {
                    return Err("it does not say what we asked for about news".into());
                }
                Ok(())
            }
            200..300 => Err(format!("{code} for a REFER")),
            // The other side does not know the call any more (RFC 5057, 5.1).
            408 | 481 => {
                self.give_up(now, call);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Signed this time.
    fn refer_again(&mut self, now: Duration, call: usize, mut refer: Message) {
        let via = self.via();
        let Some(it) = self.calls.get_mut(call) else {
            return;
        };
        it.number += 1;
        super::set(&mut refer, "CSeq", format!("{} REFER", it.number));
        super::set(&mut refer, "Via", via);
        if let Some(last) = it.transfers.last_mut() {
            last.number = it.number;
        }
        self.sign(&mut refer);
        self.send(now, refer, Some(call));
    }

    pub(super) fn has_come_of_it(&mut self, call: usize, code: u16) {
        let last = self.calls.get_mut(call);
        if let Some(last) = last.and_then(|it| it.transfers.last_mut()) {
            last.code = Some(code);
        }
    }

    /// The other side says what became of a call that we gave away.
    pub(super) fn notified(&mut self, now: Duration, message: &Message) -> Result<(), String> {
        if self.is_repeated(message) {
            return Ok(());
        }
        let gone = "Call/Transaction Does Not Exist";
        let Some(call) = self.call_of(message) else {
            return self.answer_once(now, message, 481, gone, None);
        };
        let has_ended = self.has_ended(call);
        let contact = self.contact();
        let forgets_at_once = self.habits.forgets_at_once;
        let wants_no_news = self.habits.wants_no_news;
        let it = self.calls.get_mut(call).ok_or("no call")?;
        if tag(message.need("From")) != tag(&it.there) {
            return Err("news from someone else than the one we talk to".into());
        }
        let number = message.cseq().map(|(number, _)| number);
        let is_next = number > it.their_number;
        // Its BYE can have overtaken it.
        if has_ended && (forgets_at_once || !is_next) {
            return self.answer_once(now, message, 481, gone, Some(call));
        }
        if is_next {
            it.their_number = number;
        }
        let what = message.get("Event").and_then(|it| it.split_once(";id="));
        let about = what.filter(|(event, _)| *event == "refer");
        let about = about.and_then(|(_, id)| id.parse().ok());
        let mut transfers = it.transfers.iter_mut();
        let about = transfers.find(|transfer| Some(transfer.number) == about);
        let says = match about {
            None => Err("news of nothing that we asked for"),
            Some(_) if wants_no_news => Err("news that we did not want"),
            Some(transfer) if transfer.has_news => Err("the same news twice"),
            Some(Transfer {
                code: Some(code), ..
            }) if *code != 202 => Err("news of a transfer that was refused"),
            Some(transfer) => {
                transfer.has_news = true;
                Ok(())
            }
        };
        self.answer_once(now, message, 200, "OK", Some(call))?;
        if !has_ended && self.habits.given_away == GivenAway::HangsUpAfterNews {
            self.bye(now, call);
        }
        says?;
        let is_last = message.get("Subscription-State") == Some("terminated;reason=noresource");
        let is_ours = matches!(&message.start, Start::Request { uri, .. } if *uri == contact);
        match (is_next, is_ours, is_last, message.body.as_str()) {
            (false, ..) => Err("news whose CSeq is not higher than the last one".into()),
            (_, false, ..) => Err(format!("news that are not to our contact, {contact}")),
            (_, _, false, _) => Err("news, and more to come".into()),
            (.., "SIP/2.0 200 OK\r\n") => Ok(()),
            (.., body) => Err(format!("the news are {body:?}")),
        }
    }
}

/// As it may stand in an address (RFC 3261, 25.1).
fn escaped(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' | b'-' | b'.' | b'_' => {
                out.push(byte.into());
            }
            _ => out += &format!("%{byte:02X}"),
        }
    }
    out
}
