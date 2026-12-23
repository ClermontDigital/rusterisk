//! A made-up desk phone, written from RFC 3261 and on its own. It knows nothing about the parts
//! under test, and complains about everything that a real phone could trip over.

use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use md5::{Digest, Md5};
use types::{Random, Repeatable};

use crate::{
    message::{COOKIE, Message, Start, address, in_challenge, parameter, tag},
    talk::{self, ALAW, Ear, ULAW, Voice, Wanted},
};

/// The timers of RFC 3261, table 4.
const T1: Duration = Duration::from_millis(500);
const T2: Duration = Duration::from_secs(4);
const GIVE_UP: Duration = Duration::from_secs(32);
/// Phones stop by themselves when a caller has gone and nobody could tell them.
const RINGS_AT_MOST: Duration = Duration::from_secs(60);
/// Packets that were on their way when a call ended.
const AFTER_THE_END: Duration = Duration::from_secs(1);

/// What phones do differently.
#[derive(Debug, Clone)]
pub struct Habits {
    pub takes_calls: TakesCalls,
    /// Says 180 when it rings. Some phones say nothing until they are answered.
    pub says_it_rings: bool,
    /// Signs the next request with the last challenge instead of waiting for a new one.
    pub keeps_challenge: bool,
    /// Has forgotten a call as soon as it has hung up, so a BYE from the other side gets 481.
    pub forgets_at_once: bool,
    pub codecs: Vec<u8>,
    /// What stands behind its address in `Contact`.
    pub contact: String,
}

impl Default for Habits {
    fn default() -> Self {
        Self {
            takes_calls: TakesCalls::WhenTold,
            says_it_rings: true,
            keeps_challenge: false,
            forgets_at_once: false,
            codecs: vec![ALAW, ULAW],
            contact: String::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TakesCalls {
    WhenTold,
    After(Duration),
    /// Answers with this at once, such as 486 or 603.
    Never(u16),
    /// Does not reply to an INVITE at all.
    Silent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// We have dialled.
    Calling,
    /// Here or there.
    Ringing,
    /// The last message that makes it a call is still missing.
    Answered,
    Talking,
    Ended(End),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    HungUpHere,
    HungUpThere,
    /// By the one who called.
    Cancelled,
    /// With this code, by the one who was called.
    Refused(u16),
    NoReply,
}

#[derive(Debug, Clone)]
pub struct Call {
    pub is_outgoing: bool,
    pub state: State,
    /// Every reply that the caller got.
    pub codes: Vec<u16>,
    /// Who is calling, as this phone shows it.
    pub shown: String,
    /// What each offer got that this phone made during the call. 0 is nothing at all.
    pub later_offers: Vec<u16>,
    /// What the other side gave as `Reason` when it ended the call.
    pub reason: Option<String>,
    pub changed: Duration,
    /// When the other side cannot send sound any more. After we have hung up, it may still do so
    /// until our BYE is there.
    both_know_the_end: Option<Duration>,
    pub ear: Ear,
    pub voice: Option<Voice>,
    id: String,
    /// `From` and `To` of our own requests.
    here: String,
    there: String,
    target: String,
    number: u64,
    their_number: Option<u64>,
    invite: Message,
    /// Hang up as soon as it is allowed.
    must_end: bool,
    answer_at: Option<Duration>,
    rings_until: Option<Duration>,
    codec: u8,
}

/// A request of ours, until its reply is here (17.1).
struct Sent {
    message: Message,
    call: Option<usize>,
    next: Option<Duration>,
    wait: Duration,
    until: Duration,
    has_reply: bool,
    /// Sent again when the last reply to an INVITE comes again.
    ack: Option<Vec<u8>>,
    is_done: bool,
}

/// A request of theirs, with our last reply (17.2).
struct Got {
    branch: String,
    method: String,
    call: Option<usize>,
    reply: Option<Vec<u8>>,
    code: u16,
    /// A final reply to an INVITE is repeated until the ACK is here.
    next: Option<Duration>,
    wait: Duration,
    until: Duration,
}

struct Challenge {
    realm: String,
    nonce: String,
    opaque: Option<String>,
    count: u32,
}

pub enum Port {
    Sip,
    Sound,
    Reports,
}

pub struct Phone {
    pub user: String,
    pub password: String,
    who: u16,
    /// Where its packets come from.
    pub address: SocketAddr,
    /// What it believes and writes. Different behind NAT.
    says: SocketAddr,
    pub sound_port: u16,
    office: SocketAddr,
    pub habits: Habits,
    random: Repeatable,
    challenge: Option<Challenge>,
    register: (String, String, u64),
    register_for: u32,
    pub registered_until: Option<Duration>,
    renew_at: Option<Duration>,
    pub refused_to_register: Option<u16>,
    pub calls: Vec<Call>,
    sent: Vec<Sent>,
    /// Requests that got no reply in time. One that comes too late means nothing.
    given_up: Vec<String>,
    got: Vec<Got>,
    pub out: Vec<(Port, SocketAddr, Vec<u8>)>,
    pub complaints: Vec<String>,
}

pub struct Login {
    pub user: String,
    pub password: String,
}

impl Phone {
    pub fn new(who: u16, login: Login, address: SocketAddr, office: SocketAddr, seed: u64) -> Self {
        let mut random = Repeatable::new(seed);
        let register = (word(&mut random), word(&mut random), 1);
        Self {
            user: login.user,
            password: login.password,
            who,
            address,
            says: address,
            sound_port: 20000 + 2 * who,
            office,
            habits: Habits::default(),
            random,
            challenge: None,
            register,
            register_for: 0,
            registered_until: None,
            renew_at: None,
            refused_to_register: None,
            calls: Vec::new(),
            sent: Vec::new(),
            given_up: Vec::new(),
            got: Vec::new(),
            out: Vec::new(),
            complaints: Vec::new(),
        }
    }

    /// Behind a router that changes its address.
    pub fn believes(&mut self, says: SocketAddr) {
        self.says = says;
    }

    // --- What a person does ---

    pub fn register(&mut self, now: Duration) {
        self.send_register(now, 3600);
    }

    pub fn unregister(&mut self, now: Duration) {
        self.renew_at = None;
        self.send_register(now, 0);
    }

    pub fn dial(&mut self, now: Duration, number: &str) -> usize {
        self.dial_address(now, format!("sip:{number}@{}", self.office.ip()))
    }

    pub fn dial_address(&mut self, now: Duration, uri: String) -> usize {
        let mark = self.word();
        let here = format!("<sip:{}@{}>;tag={mark}", self.user, self.office.ip());
        let there = format!("<{uri}>");
        let id = self.word();
        let first = 1 + self.number() % 5000;
        let mut invite = self.new_request("INVITE", &uri, (&here, &there), &id, first);
        invite
            .headers
            .push(("Contact".into(), format!("<{}>", self.contact())));
        invite.body = talk::describe(self.says.ip(), self.sound_port, &self.habits.codecs, 1);
        self.calls.push(Call {
            is_outgoing: true,
            state: State::Calling,
            codes: Vec::new(),
            later_offers: Vec::new(),
            shown: String::new(),
            reason: None,
            changed: now,
            both_know_the_end: None,
            ear: Ear::default(),
            voice: None,
            id,
            here,
            there,
            target: uri,
            number: first,
            their_number: None,
            invite: invite.clone(),
            must_end: false,
            answer_at: None,
            rings_until: None,
            codec: 0,
        });
        let call = self.calls.len() - 1;
        self.send(now, invite, Some(call));
        call
    }

    pub fn answer(&mut self, now: Duration, call: usize) {
        let Some(it) = self.calls.get_mut(call) else {
            return;
        };
        it.answer_at = None;
        if it.is_outgoing || it.state != State::Ringing {
            return;
        }
        let Ok(wanted) = talk::read(&it.invite.body) else {
            return;
        };
        let codec = self
            .habits
            .codecs
            .iter()
            .find(|c| wanted.codecs.contains(c));
        let Some(codec) = codec.copied() else {
            self.refuse(now, call, 488, "Not Acceptable Here");
            return;
        };
        let mut reply = self.reply_to_invite(call, 200, "OK");
        reply
            .headers
            .push(("Contact".into(), format!("<{}>", self.contact())));
        reply.body = talk::describe(self.says.ip(), self.sound_port, &[codec], 1);
        self.final_reply(now, call, &reply, 200);
        self.change(now, call, State::Answered);
        self.talk(now, call, &wanted, codec);
    }

    pub fn refuse(&mut self, now: Duration, call: usize, code: u16, reason: &str) {
        let is_ringing = self
            .calls
            .get(call)
            .is_some_and(|it| !it.is_outgoing && it.state == State::Ringing);
        if is_ringing {
            let reply = self.reply_to_invite(call, code, reason);
            self.final_reply(now, call, &reply, code);
            self.change(now, call, State::Ended(End::Refused(code)));
        }
    }

    /// Ends a call, whatever state it is in.
    pub fn hang_up(&mut self, now: Duration, call: usize) {
        let Some(it) = self.calls.get_mut(call) else {
            return;
        };
        match (it.state, it.is_outgoing) {
            (State::Ended(_), _) => {}
            (State::Calling | State::Ringing, false) => self.refuse(now, call, 603, "Decline"),
            (State::Calling | State::Ringing, true) => {
                it.must_end = true;
                self.cancel(now, call);
            }
            // 15: not before the ACK.
            (State::Answered, _) => it.must_end = true,
            (State::Talking, _) => self.bye(now, call),
        }
    }

    /// Asks for something else during the call, such as to be put on hold.
    pub fn offer_again(&mut self, now: Duration, call: usize) {
        let Some(mut invite) = self.request_in_call("INVITE", call) else {
            return;
        };
        invite
            .headers
            .push(("Contact".into(), format!("<{}>", self.contact())));
        let body = talk::describe(self.says.ip(), self.sound_port, &self.habits.codecs, 2);
        invite.body = body.replace("a=sendrecv", "a=sendonly");
        self.send(now, invite, Some(call));
    }

    /// The next request of this call, without sending it.
    pub fn request_in_call(&mut self, method: &str, call: usize) -> Option<Message> {
        let it = self.calls.get_mut(call)?;
        it.number += 1;
        let Call {
            target,
            here,
            there,
            id,
            number,
            ..
        } = it.clone();
        Some(self.new_request(method, &target, (&here, &there), &id, number))
    }

    // --- What comes from the network ---

    pub fn received(&mut self, now: Duration, from: SocketAddr, bytes: &[u8]) {
        if from != self.office {
            self.complain(now, &format!("a message from {from}"), bytes);
        }
        let message = match Message::read(bytes) {
            Ok(message) => message,
            Err(why) => return self.complain(now, &why, bytes),
        };
        let done = match &message.start {
            Start::Request { method, .. } => match method.as_str() {
                "INVITE" => self.invited(now, &message),
                "ACK" => self.acknowledged(now, &message),
                "CANCEL" => self.cancelled(now, &message),
                "BYE" => self.other_side_hung_up(now, &message),
                "OPTIONS" => self.answer_once(now, &message, 200, "OK", None),
                _ => {
                    let _ = self.answer_once(now, &message, 405, "Method Not Allowed", None);
                    Err("a method that no phone has allowed".into())
                }
            },
            Start::Reply { code, .. } => self.replied(now, &message, *code),
        };
        if let Err(why) = done {
            self.complain(now, &why, bytes);
        }
    }

    pub fn heard(&mut self, now: Duration, from: SocketAddr, is_report: bool, packet: &[u8]) {
        let grace = |call: &Call| {
            let both_know = call.both_know_the_end;
            both_know.is_none_or(|at| now <= at + AFTER_THE_END)
        };
        // Sound can be faster than the message that explains it (RFC 3264, 5.1).
        let is_early = |call: &Call| call.is_outgoing && call.voice.is_none();
        let open = |call: &&mut Call| (call.voice.is_some() || is_early(call)) && grace(call);
        let result = match self.calls.iter_mut().rev().find(open) {
            None => Err("sound without a call".into()),
            Some(call) if is_early(call) => Ok(()),
            Some(call) => {
                let wanted = call.voice.as_ref().map(|voice| voice.to);
                let port = from.port() - u16::from(is_report);
                if wanted != Some(SocketAddr::new(from.ip(), port)) {
                    Err(format!("sound from {from}, but it was to go to {wanted:?}"))
                } else if is_report {
                    talk::check_report(packet)
                } else {
                    call.ear.packet(now, call.codec, packet)
                }
            }
        };
        if let Err(why) = result {
            self.complain(now, &why, packet.get(..16).unwrap_or(packet));
        }
    }

    // --- Time ---

    pub fn next_due(&self) -> Option<Duration> {
        let sent = self
            .sent
            .iter()
            .map(|s| s.next.unwrap_or(s.until).min(s.until));
        let got = self
            .got
            .iter()
            .map(|g| g.next.unwrap_or(g.until).min(g.until));
        let voices = self
            .calls
            .iter()
            .filter_map(|c| Some(c.voice.as_ref()?.next_due()));
        let answers = self.calls.iter().filter_map(|c| c.answer_at);
        let ringing = self.calls.iter().filter(|c| c.state == State::Ringing);
        let quiet = ringing.filter_map(|c| c.rings_until);
        let calls = voices.chain(answers).chain(quiet);
        let all = sent.chain(got).chain(calls).chain(self.renew_at);
        all.min().filter(|due| *due < Duration::MAX)
    }

    pub fn due(&mut self, now: Duration) {
        if self.renew_at.is_some_and(|at| at <= now) {
            self.renew_at = None;
            self.register(now);
        }
        for call in 0..self.calls.len() {
            self.call_due(now, call);
        }
        for place in (0..self.sent.len()).rev() {
            self.sent_due(now, place);
        }
        for place in (0..self.got.len()).rev() {
            self.got_due(now, place);
        }
    }

    fn call_due(&mut self, now: Duration, call: usize) {
        let Some(it) = self.calls.get_mut(call) else {
            return;
        };
        if let Some(voice) = &mut it.voice
            && let Some((packet, is_report)) = voice.due(now)
        {
            let mut to = voice.to;
            to.set_port(to.port() + u16::from(is_report));
            let port = if is_report {
                Port::Reports
            } else {
                Port::Sound
            };
            self.out.push((port, to, packet));
        }
        if it.answer_at.is_some_and(|at| at <= now) {
            self.answer(now, call);
        } else if it.state == State::Ringing && it.rings_until.is_some_and(|at| at <= now) {
            self.refuse(now, call, 480, "Temporarily Unavailable");
        }
    }

    /// Timers A, B, D, E, F and K.
    fn sent_due(&mut self, now: Duration, place: usize) {
        let Some(sent) = self.sent.get_mut(place) else {
            return;
        };
        if sent.until <= now {
            let sent = self.sent.remove(place);
            if !sent.is_done {
                self.given_up
                    .extend(sent.message.branch().map(str::to_owned));
                self.got_no_reply(now, &sent);
            }
        } else if sent.next.is_some_and(|next| next <= now) {
            sent.wait = match sent.message.method() {
                "INVITE" => sent.wait * 2,
                _ if sent.has_reply => T2,
                _ => (sent.wait * 2).min(T2),
            };
            sent.next = Some(now + sent.wait);
            self.out
                .push((Port::Sip, self.office, sent.message.write()));
        }
    }

    fn got_no_reply(&mut self, now: Duration, sent: &Sent) {
        let Some(call) = sent.call else {
            self.refused_to_register = Some(0);
            return;
        };
        match sent.message.method() {
            "INVITE" if is_later(&sent.message) => self.later_offer_got(call, 0),
            "INVITE" if !self.has_ended(call) => {
                self.change(now, call, State::Ended(End::NoReply));
            }
            // The INVITE is given up a while after its CANCEL (9.1).
            "CANCEL" if !self.has_ended(call) => {
                self.sent.retain(|other| other.call != Some(call));
                self.change(now, call, State::Ended(End::NoReply));
            }
            _ => {}
        }
    }

    /// Timers G, H, I and J.
    fn got_due(&mut self, now: Duration, place: usize) {
        let Some(got) = self.got.get_mut(place) else {
            return;
        };
        if got.until <= now {
            let got = self.got.remove(place);
            // 13.3.1.4: nobody has confirmed the call.
            if let (Some(call), true, 200) = (got.call, got.next.is_some(), got.code)
                && self
                    .calls
                    .get(call)
                    .is_some_and(|c| c.state == State::Answered)
            {
                self.bye(now, call);
                if let Some(it) = self.calls.get_mut(call) {
                    it.state = State::Ended(End::NoReply);
                }
            } else if let (Some(call), 0) = (got.call, got.code) {
                self.change(now, call, State::Ended(End::NoReply));
            }
        } else if got.next.is_some_and(|next| next <= now) {
            got.wait = (got.wait * 2).min(T2);
            got.next = Some(now + got.wait);
            let reply = got.reply.clone().unwrap_or_default();
            self.out.push((Port::Sip, self.office, reply));
        }
    }

    /// Whether the phone still has something to say, apart from signing in again.
    pub fn is_idle(&self) -> bool {
        let ended = |call: &Call| matches!(call.state, State::Ended(_));
        self.sent.is_empty() && self.got.is_empty() && self.calls.iter().all(ended)
    }

    // --- Requests of theirs ---

    fn invited(&mut self, now: Duration, message: &Message) -> Result<(), String> {
        if self.is_repeated(message) {
            return Ok(());
        }
        let uri = self.contact();
        match &message.start {
            Start::Request { uri: to, .. } if *to == uri => {}
            _ => return Err(format!("not to our contact, which is {uri}")),
        }
        let id = message.need("Call-ID");
        if self.calls.iter().any(|call| call.id == id) {
            return Err("a second INVITE for a call that we know".into());
        }
        let wanted = talk::read(&message.body)?;
        if wanted.to.ip() != self.office.ip() {
            return Err(format!("our sound is to go to {}", wanted.to));
        }
        let from = message.need("From");
        let here = format!("{};tag={}", message.need("To"), self.word());
        let number = 1 + self.number() % 5000;
        self.calls.push(Call {
            is_outgoing: false,
            state: State::Ringing,
            codes: Vec::new(),
            later_offers: Vec::new(),
            shown: from.split(";tag=").next().unwrap_or_default().into(),
            reason: None,
            changed: now,
            both_know_the_end: None,
            ear: Ear::default(),
            voice: None,
            id: id.into(),
            here,
            there: from.into(),
            target: address(message.need("Contact")).into(),
            number,
            their_number: message.cseq().map(|(number, _)| number),
            invite: message.clone(),
            must_end: false,
            answer_at: None,
            rings_until: None,
            codec: 0,
        });
        let call = self.calls.len() - 1;
        self.got.push(Got {
            branch: message.branch().unwrap_or_default().into(),
            method: "INVITE".into(),
            call: Some(call),
            reply: None,
            code: 0,
            next: None,
            wait: T1,
            until: match self.habits.takes_calls {
                TakesCalls::Silent => now + 2 * GIVE_UP,
                _ => Duration::MAX,
            },
        });
        match self.habits.takes_calls {
            TakesCalls::Silent => return Ok(()),
            TakesCalls::Never(code) => {
                self.refuse(now, call, code, "No");
                return Ok(());
            }
            TakesCalls::After(wait) => {
                if let Some(it) = self.calls.get_mut(call) {
                    it.answer_at = Some(now + wait);
                }
            }
            TakesCalls::WhenTold => {}
        }
        if let Some(it) = self.calls.get_mut(call) {
            it.rings_until = Some(now + RINGS_AT_MOST);
        }
        if self.habits.says_it_rings {
            let reply = self.reply_to_invite(call, 180, "Ringing");
            self.reply(&reply, 180, call);
        }
        Ok(())
    }

    fn acknowledged(&mut self, now: Duration, message: &Message) -> Result<(), String> {
        let call = self.call_of(message).ok_or("an ACK for no call")?;
        let number = message.cseq().map(|(number, _)| number);
        let branch = message.branch().unwrap_or_default();
        let mut invites = self
            .got
            .iter_mut()
            .filter(|got| got.call == Some(call) && got.method == "INVITE");
        // Again, because our reply was repeated before the ACK was here.
        let Some(got) = invites.next() else {
            return Ok(());
        };
        let it = self.calls.get_mut(call).ok_or("no call")?;
        if number != it.invite.cseq().map(|(number, _)| number) {
            return Err("an ACK with another CSeq than its INVITE".into());
        }
        if got.code < 200 {
            return Err("an ACK before there was an answer".into());
        }
        // For a refusal it belongs to the INVITE, for an answer it stands alone (17.1.1.3, 13.2.2.4).
        if (got.code < 300) == (got.branch == branch) {
            return Err(format!("the branch of an ACK for a {}", got.code));
        }
        if got.next.take().is_some() {
            got.until = now + GIVE_UP;
        }
        if it.state == State::Answered {
            let must_end = it.must_end;
            self.change(now, call, State::Talking);
            if must_end {
                self.bye(now, call);
            }
        }
        Ok(())
    }

    fn cancelled(&mut self, now: Duration, message: &Message) -> Result<(), String> {
        if self.is_repeated(message) {
            return Ok(());
        }
        let branch = message.branch().unwrap_or_default();
        let mut invites = self
            .got
            .iter()
            .filter(|got| got.branch == branch && got.method == "INVITE");
        let Some((Some(call), code)) = invites.next().map(|got| (got.call, got.code)) else {
            return self.answer_once(now, message, 481, "Call/Transaction Does Not Exist", None);
        };
        self.answer_once(now, message, 200, "OK", Some(call))?;
        let it = self.calls.get_mut(call).ok_or("no call")?;
        it.reason = message.get("Reason").map(str::to_owned);
        let same = ["Via", "From", "To", "Call-ID"];
        let (Start::Request { uri, .. }, Start::Request { uri: wanted, .. }) =
            (&message.start, &it.invite.start)
        else {
            return Err("no request".into());
        };
        let numbers = (message.cseq().map(|c| c.0), it.invite.cseq().map(|c| c.0));
        let is_same = |name: &&str| message.get(name) == it.invite.get(name);
        if uri != wanted || numbers.0 != numbers.1 || !same.iter().all(is_same) {
            return Err("a CANCEL that differs from its INVITE".into());
        }
        if it.state == State::Ringing {
            let reply = self.reply_to_invite(call, 487, "Request Terminated");
            self.final_reply(now, call, &reply, 487);
            self.change(now, call, State::Ended(End::Cancelled));
        }
        if code == 0 {
            return Err("a CANCEL before we had replied at all".into());
        }
        Ok(())
    }

    fn other_side_hung_up(&mut self, now: Duration, message: &Message) -> Result<(), String> {
        if self.is_repeated(message) {
            return Ok(());
        }
        let gone = (481, "Call/Transaction Does Not Exist");
        let Some(call) = self.call_of(message) else {
            return self.answer_once(now, message, gone.0, gone.1, None);
        };
        let forgets_at_once = self.habits.forgets_at_once;
        let contact = self.contact();
        let it = self.calls.get_mut(call).ok_or("no call")?;
        if it.state == State::Ended(End::HungUpHere) && forgets_at_once {
            return self.answer_once(now, message, gone.0, gone.1, Some(call));
        }
        it.reason = message.get("Reason").map(str::to_owned);
        if tag(message.need("From")) != tag(&it.there) {
            return Err("a BYE from someone else than the one we talk to".into());
        }
        let number = message.cseq().map(|(number, _)| number);
        let is_next = number > it.their_number;
        it.their_number = number;
        let was_open = matches!(it.state, State::Talking | State::Answered);
        let is_ours = matches!(&message.start, Start::Request { uri, .. } if *uri == contact);
        self.answer_once(now, message, 200, "OK", Some(call))?;
        if was_open {
            // It has our 200, so it does not have to come again.
            let invites = |got: &&mut Got| got.call == Some(call) && got.method == "INVITE";
            for got in self.got.iter_mut().filter(invites) {
                got.next = None;
                got.until = now + GIVE_UP;
            }
            self.change(now, call, State::Ended(End::HungUpThere));
        }
        match (is_next, is_ours) {
            (false, _) => Err("a BYE whose CSeq is not higher than the last one".into()),
            (_, false) => Err(format!("a BYE that is not to our contact, {contact}")),
            _ => Ok(()),
        }
    }

    /// Whether this request was here before. Then it gets the same reply again.
    fn is_repeated(&mut self, message: &Message) -> bool {
        let (branch, method) = (message.branch().unwrap_or_default(), message.method());
        let is_it = |got: &&Got| got.branch == branch && got.method == method;
        let Some(got) = self.got.iter().find(is_it) else {
            return false;
        };
        if let Some(reply) = got.reply.clone() {
            self.out.push((Port::Sip, self.office, reply));
        }
        true
    }

    fn answer_once(
        &mut self,
        now: Duration,
        message: &Message,
        code: u16,
        reason: &str,
        call: Option<usize>,
    ) -> Result<(), String> {
        if self.is_repeated(message) {
            return Ok(());
        }
        let mut reply = message.reply(code, reason);
        if tag(message.need("To")).is_none() {
            // The CANCEL gets the tag of its call (9.2).
            let here = call
                .and_then(|call| self.calls.get(call))
                .map(|it| it.here.clone());
            let to = here.unwrap_or(format!("{};tag={}", message.need("To"), self.word()));
            set(&mut reply, "To", to);
        }
        let bytes = reply.write();
        self.out.push((Port::Sip, self.office, bytes.clone()));
        self.got.push(Got {
            branch: message.branch().unwrap_or_default().into(),
            method: message.method().into(),
            call,
            reply: Some(bytes),
            code,
            next: None,
            wait: T1,
            until: now + GIVE_UP,
        });
        Ok(())
    }

    fn reply_to_invite(&self, call: usize, code: u16, reason: &str) -> Message {
        let Some(it) = self.calls.get(call) else {
            return Message::request("", "");
        };
        let mut reply = it.invite.reply(code, reason);
        set(&mut reply, "To", it.here.clone());
        reply
    }

    fn reply(&mut self, reply: &Message, code: u16, call: usize) {
        let bytes = reply.write();
        self.out.push((Port::Sip, self.office, bytes.clone()));
        let mut invites = self
            .got
            .iter_mut()
            .filter(|got| got.call == Some(call) && got.method == "INVITE");
        if let Some(got) = invites.next() {
            (got.reply, got.code) = (Some(bytes), code);
        }
    }

    /// Repeated until the ACK is here.
    fn final_reply(&mut self, now: Duration, call: usize, reply: &Message, code: u16) {
        self.reply(reply, code, call);
        let invites = |got: &&mut Got| got.call == Some(call) && got.method == "INVITE";
        for got in self.got.iter_mut().filter(invites) {
            got.next = Some(now + T1);
            got.wait = T1;
            got.until = now + GIVE_UP;
        }
    }

    // --- Requests of ours ---

    fn send_register(&mut self, now: Duration, seconds: u32) {
        // One at a time (10.2).
        self.sent
            .retain(|sent| sent.is_done || sent.message.method() != "REGISTER");
        self.register_for = seconds;
        let host = self.office.ip();
        let (id, tag, number) = self.register.clone();
        self.register.2 += 1;
        let from = format!("<sip:{}@{host}>;tag={tag}", self.user);
        let to = format!("<sip:{}@{host}>", self.user);
        let uri = format!("sip:{host}");
        let request = self
            .new_request("REGISTER", &uri, (&from, &to), &id, number)
            .with("Contact", format!("<{}>", self.contact()))
            .with("Expires", seconds.to_string());
        self.send(now, request, None);
    }

    fn new_request(
        &mut self,
        method: &str,
        uri: &str,
        (from, to): (&str, &str),
        id: &str,
        number: u64,
    ) -> Message {
        let branch = format!("{COOKIE}{}", self.word());
        let via = format!("SIP/2.0/UDP {};rport;branch={branch}", self.says);
        let mut request = Message::request(method, uri)
            .with("Via", via)
            .with("Max-Forwards", "70")
            .with("From", from)
            .with("To", to)
            .with("Call-ID", id)
            .with("CSeq", format!("{number} {method}"));
        if self.habits.keeps_challenge && ["REGISTER", "INVITE"].contains(&method) {
            self.sign(&mut request);
        }
        request
    }

    /// RFC 7616, 3.4, with MD5 and `qop=auth`.
    fn sign(&mut self, request: &mut Message) {
        let once = self.word();
        let (Some(challenge), Start::Request { method, uri }) =
            (&mut self.challenge, &request.start)
        else {
            return;
        };
        challenge.count += 1;
        let Challenge {
            realm,
            nonce,
            opaque,
            count,
        } = challenge;
        let secret = hash(&format!("{}:{realm}:{}", self.user, self.password));
        let asked = hash(&format!("{method}:{uri}"));
        let response = hash(&format!("{secret}:{nonce}:{count:08x}:{once}:auth:{asked}"));
        let mut value = format!(
            "Digest username=\"{}\", realm=\"{realm}\", nonce=\"{nonce}\", uri=\"{uri}\", \
             response=\"{response}\", algorithm=MD5, cnonce=\"{once}\", qop=auth, nc={count:08x}",
            self.user
        );
        if let Some(opaque) = opaque {
            value.push_str(&format!(", opaque=\"{opaque}\""));
        }
        set(request, "Authorization", value);
    }

    fn send(&mut self, now: Duration, message: Message, call: Option<usize>) {
        self.out.push((Port::Sip, self.office, message.write()));
        self.sent.push(Sent {
            message,
            call,
            next: Some(now + T1),
            wait: T1,
            until: now + GIVE_UP,
            has_reply: false,
            ack: None,
            is_done: false,
        });
    }

    /// Only after the first reply (9.1).
    fn cancel(&mut self, now: Duration, call: usize) {
        let is_invite = |sent: &&Sent| {
            sent.call == Some(call) && sent.message.method() == "INVITE" && !sent.is_done
        };
        let has_cancel = |sent: &Sent| sent.call == Some(call) && sent.message.method() == "CANCEL";
        if self.sent.iter().any(has_cancel) {
            return;
        }
        let Some(invite) = self.sent.iter().find(is_invite) else {
            return;
        };
        let Start::Request { uri, .. } = &invite.message.start else {
            return;
        };
        if !invite.has_reply {
            return;
        }
        let mut cancel = Message::request("CANCEL", uri).with("Max-Forwards", "70");
        for name in ["Via", "From", "To", "Call-ID"] {
            cancel = cancel.with(name, invite.message.need(name));
        }
        let number = invite.message.cseq().map_or(0, |(number, _)| number);
        let cancel = cancel.with("CSeq", format!("{number} CANCEL"));
        self.send(now, cancel, Some(call));
    }

    fn bye(&mut self, now: Duration, call: usize) {
        let Some(bye) = self.request_in_call("BYE", call) else {
            return;
        };
        self.send(now, bye, Some(call));
        self.change(now, call, State::Ended(End::HungUpHere));
    }

    // --- Replies ---

    fn replied(&mut self, now: Duration, message: &Message, code: u16) -> Result<(), String> {
        let (branch, method) = (message.branch(), message.method());
        let is_it =
            |sent: &Sent| sent.message.branch() == branch && sent.message.method() == method;
        let Some(place) = self.sent.iter().position(is_it) else {
            if self
                .given_up
                .iter()
                .any(|given_up| Some(given_up.as_str()) == branch)
            {
                return Ok(());
            }
            return Err(format!("a reply to nothing: {}", message.summary()));
        };
        let sent = self.sent.get_mut(place).ok_or("nothing sent")?;
        for name in ["Via", "From", "Call-ID", "CSeq"] {
            // Only `received` and `rport` may be added to Via, and only by the one who replies.
            let (ours, theirs) = (sent.message.need(name), message.need(name));
            let is_same = match name {
                "Via" => ours.split(';').next() == theirs.split(';').next(),
                _ => ours == theirs,
            };
            if !is_same {
                return Err(format!("{name} is not what we sent: {ours}"));
            }
        }
        if address(sent.message.need("To")) != address(message.need("To")) {
            return Err("To is not what we sent".into());
        }
        let from = parameter(message.need("Via"), "rport").map(str::parse);
        if from.is_some_and(|port| port != Ok(self.address.port())) {
            return Err("rport is not the port that we sent from".into());
        }
        if code < 200 && sent.is_done {
            // Overtaken by the last one.
            return Ok(());
        }
        if code < 200 {
            sent.has_reply = true;
            if method == "INVITE" {
                (sent.next, sent.until) = (None, Duration::MAX);
            }
        } else if !sent.is_done {
            sent.is_done = true;
            sent.next = None;
            // Long enough to see a repeated one (timers D, K and M).
            sent.until = now + GIVE_UP;
        } else {
            // A repeated one. Only an INVITE has to say that it is here.
            if let Some(ack) = sent.ack.clone() {
                self.out.push((Port::Sip, self.office, ack));
            }
            return Ok(());
        }
        let (call, request) = (sent.call, sent.message.clone());
        match (method, call) {
            ("REGISTER", _) => self.register_replied(now, message, code),
            ("INVITE", Some(call)) if is_later(&request) => {
                self.later_offer_replied(now, place, (message, code), call)
            }
            ("INVITE", Some(call)) => self.invite_replied(now, place, (message, code), call),
            ("CANCEL", Some(call)) => {
                // The INVITE has to end within this time as well.
                let of_call =
                    |sent: &&mut Sent| sent.call == Some(call) && sent.until == Duration::MAX;
                for sent in self.sent.iter_mut().filter(of_call) {
                    sent.until = now + GIVE_UP;
                }
                Ok(())
            }
            ("BYE", Some(call)) if code == 200 || code == 481 => {
                if let Some(it) = self.calls.get_mut(call) {
                    it.both_know_the_end = Some(now);
                }
                Ok(())
            }
            _ => Err(format!("{code} for {}", request.method())),
        }
    }

    fn register_replied(
        &mut self,
        now: Duration,
        message: &Message,
        code: u16,
    ) -> Result<(), String> {
        match code {
            100..200 => {}
            200 => {
                let contact = self.contact();
                self.refused_to_register = None;
                let mut ours = message.all("Contact").filter(|c| address(c) == contact);
                let Some(ours) = ours.next() else {
                    self.registered_until = None;
                    // This is also how a phone signs out.
                    return Ok(());
                };
                let seconds = parameter(ours, "expires").or(message.get("Expires"));
                let seconds: u64 = seconds
                    .and_then(|seconds| seconds.parse().ok())
                    .ok_or("it does not say for how long we are signed in")?;
                self.registered_until = Some(now + Duration::from_secs(seconds));
                self.renew_at = Some(now + Duration::from_secs(seconds / 2));
            }
            401 => {
                if self.take_challenge(message)? {
                    let kept = std::mem::replace(&mut self.habits.keeps_challenge, true);
                    self.send_register(now, self.register_for);
                    self.habits.keeps_challenge = kept;
                } else {
                    self.refused_to_register = Some(code);
                }
            }
            _ => self.refused_to_register = Some(code),
        }
        Ok(())
    }

    /// Returns whether it is worth another try.
    fn take_challenge(&mut self, message: &Message) -> Result<bool, String> {
        let value = message
            .get("WWW-Authenticate")
            .ok_or("401 without a challenge")?;
        let part = |name| in_challenge(value, name);
        let nonce = part("nonce").ok_or("a challenge without nonce")?;
        let realm = part("realm").ok_or("a challenge without realm")?;
        if part("qop").as_deref() != Some("auth") {
            return Err(format!("a challenge that is not about auth: {value}"));
        }
        if part("algorithm").is_some_and(|name| name != "MD5") {
            return Err(format!("a challenge that needs more than MD5: {value}"));
        }
        // Once, unless it says that only the challenge was too old.
        let is_new = self.challenge.as_ref().is_none_or(|old| old.nonce != nonce);
        let was_signed = self.sent.iter().any(|sent| {
            sent.message.branch() == message.branch() && sent.message.get("Authorization").is_some()
        });
        let is_stale = part("stale").is_some_and(|stale| stale.eq_ignore_ascii_case("true"));
        self.challenge = Some(Challenge {
            realm,
            nonce,
            opaque: part("opaque"),
            count: 0,
        });
        Ok(is_new && (!was_signed || is_stale))
    }

    fn invite_replied(
        &mut self,
        now: Duration,
        place: usize,
        (message, code): (&Message, u16),
        call: usize,
    ) -> Result<(), String> {
        let office = self.office;
        let it = self.calls.get_mut(call).ok_or("no call")?;
        it.codes.push(code);
        let must_end = it.must_end;
        match code {
            100..200 => {
                if code > 100 && it.state == State::Calling {
                    self.change(now, call, State::Ringing);
                }
                if must_end {
                    self.cancel(now, call);
                }
            }
            200..300 => {
                it.there = message.need("To").into();
                it.target = address(message.need("Contact")).into();
                let target = it.target.clone();
                let ack = self.ack_for_answer(call);
                self.out.push((Port::Sip, office, ack.clone()));
                if let Some(sent) = self.sent.get_mut(place) {
                    sent.ack = Some(ack);
                }
                self.change(now, call, State::Talking);
                if must_end {
                    self.bye(now, call);
                    return Ok(());
                }
                let wanted = talk::read(&message.body)?;
                if wanted.to.ip() != office.ip() || !target.contains(&office.to_string()) {
                    return Err("the call is not with the office".into());
                }
                let codec = wanted.codecs.first().copied().unwrap_or_default();
                if !self.habits.codecs.contains(&codec) {
                    return Err(format!("codec {codec}, which we did not offer"));
                }
                self.talk(now, call, &wanted, codec);
            }
            _ => {
                let invite = it.invite.clone();
                self.acknowledge_refusal(place, message);
                if code == 401 && self.take_challenge(message)? && !must_end {
                    self.dial_again(now, call, invite);
                    return Ok(());
                }
                let end = match code {
                    487 if must_end => End::Cancelled,
                    401 if must_end => End::Cancelled,
                    code => End::Refused(code),
                };
                self.change(now, call, State::Ended(end));
            }
        }
        Ok(())
    }

    fn later_offer_replied(
        &mut self,
        now: Duration,
        place: usize,
        (message, code): (&Message, u16),
        call: usize,
    ) -> Result<(), String> {
        match code {
            100..200 => {}
            200..300 => {
                talk::read(&message.body)?;
                let number = message.cseq().map_or(0, |(number, _)| number);
                let ack = self.ack_for(call, number, None);
                self.out.push((Port::Sip, self.office, ack.clone()));
                if let Some(sent) = self.sent.get_mut(place) {
                    sent.ack = Some(ack);
                }
                self.later_offer_got(call, code);
            }
            _ => {
                self.acknowledge_refusal(place, message);
                if code == 401 && self.take_challenge(message)? {
                    let kept = std::mem::replace(&mut self.habits.keeps_challenge, true);
                    self.offer_again(now, call);
                    self.habits.keeps_challenge = kept;
                } else {
                    self.later_offer_got(call, code);
                }
            }
        }
        Ok(())
    }

    fn later_offer_got(&mut self, call: usize, code: u16) {
        if let Some(it) = self.calls.get_mut(call) {
            it.later_offers.push(code);
        }
    }

    /// The same branch, and `To` as in the refusal (17.1.1.3).
    fn acknowledge_refusal(&mut self, place: usize, message: &Message) {
        let Some(sent) = self.sent.get_mut(place) else {
            return;
        };
        let Start::Request { uri, .. } = &sent.message.start else {
            return;
        };
        let number = sent.message.cseq().map_or(0, |(number, _)| number);
        let mut ack = Message::request("ACK", uri).with("Max-Forwards", "70");
        for name in ["Via", "From", "Call-ID"] {
            ack = ack.with(name, sent.message.need(name));
        }
        let ack = ack
            .with("To", message.need("To"))
            .with("CSeq", format!("{number} ACK"))
            .write();
        self.out.push((Port::Sip, self.office, ack.clone()));
        sent.ack = Some(ack);
    }

    /// The same call, signed this time (22.2).
    fn dial_again(&mut self, now: Duration, call: usize, mut invite: Message) {
        let branch = format!("{COOKIE}{}", self.word());
        let Some(it) = self.calls.get_mut(call) else {
            return;
        };
        it.number += 1;
        set(&mut invite, "CSeq", format!("{} INVITE", it.number));
        let via = format!("SIP/2.0/UDP {};rport;branch={branch}", self.says);
        set(&mut invite, "Via", via);
        self.sign(&mut invite);
        if let Some(it) = self.calls.get_mut(call) {
            it.invite = invite.clone();
        }
        self.send(now, invite, Some(call));
    }

    /// 13.2.2.4: a request of its own, with the number and the signature of its INVITE.
    fn ack_for_answer(&mut self, call: usize) -> Vec<u8> {
        let Some(it) = self.calls.get(call) else {
            return Vec::new();
        };
        let number = it.invite.cseq().map_or(0, |(number, _)| number);
        let signed = it.invite.get("Authorization").map(str::to_owned);
        self.ack_for(call, number, signed)
    }

    fn ack_for(&mut self, call: usize, number: u64, signed: Option<String>) -> Vec<u8> {
        let Some(it) = self.calls.get(call).cloned() else {
            return Vec::new();
        };
        let mut ack = self.new_request("ACK", &it.target, (&it.here, &it.there), &it.id, number);
        if let Some(signed) = signed {
            ack = ack.with("Authorization", signed);
        }
        ack.write()
    }

    // --- Small things ---

    fn talk(&mut self, now: Duration, call: usize, wanted: &Wanted, codec: u8) {
        let mut random = [0; 10];
        self.random.fill(&mut random);
        if let Some(it) = self.calls.get_mut(call) {
            it.codec = codec;
            it.voice = Some(Voice::new(now, self.who, wanted, codec, random));
        }
    }

    fn change(&mut self, now: Duration, call: usize, state: State) {
        if let Some(it) = self.calls.get_mut(call)
            && !matches!(it.state, State::Ended(_))
        {
            it.state = state;
            it.changed = now;
            if let (State::Ended(end), voice) = (state, &mut it.voice) {
                if !matches!(end, End::HungUpHere | End::NoReply) {
                    it.both_know_the_end = Some(now);
                }
                if let Some(voice) = voice {
                    voice.stop();
                }
            }
        }
    }

    fn has_ended(&self, call: usize) -> bool {
        let state = self.calls.get(call).map(|it| it.state);
        matches!(state, None | Some(State::Ended(_)))
    }

    /// By its ID and the tag that we gave it (12.2.2).
    fn call_of(&self, message: &Message) -> Option<usize> {
        let (id, ours) = (message.need("Call-ID"), tag(message.need("To")));
        let is_it = |call: &Call| call.id == id && tag(&call.here) == ours;
        self.calls.iter().position(is_it)
    }

    pub fn contact(&self) -> String {
        format!("sip:{}@{}{}", self.user, self.says, self.habits.contact)
    }

    fn complain(&mut self, now: Duration, why: &str, bytes: &[u8]) {
        let text = String::from_utf8_lossy(bytes);
        let text = text.trim_end().replace("\r\n", "\n    ");
        // Once is enough for something that happens with every packet.
        let what = format!("{}: {why}", self.user);
        if !self.complaints.iter().any(|old| old.contains(&what)) {
            self.complaints
                .push(format!("{now:.3?} {what}\n    {text}"));
        }
    }

    fn word(&mut self) -> String {
        word(&mut self.random)
    }

    fn number(&mut self) -> u64 {
        let mut bytes = [0; 8];
        self.random.fill(&mut bytes);
        u64::from_le_bytes(bytes)
    }

    pub fn sound_address(&self) -> SocketAddr {
        SocketAddr::new(self.address.ip(), self.sound_port)
    }

    pub fn believed(&self) -> IpAddr {
        self.says.ip()
    }
}

fn word(random: &mut Repeatable) -> String {
    let mut bytes = [0; 8];
    random.fill(&mut bytes);
    format!("{:016x}", u64::from_le_bytes(bytes))
}

/// Inside a call that exists already.
fn is_later(invite: &Message) -> bool {
    tag(invite.need("To")).is_some()
}

fn hash(text: &str) -> String {
    Md5::digest(text)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Replaces a header, or adds it.
fn set(message: &mut Message, name: &str, value: String) {
    let mut found = message.headers.iter_mut().filter(|(is, _)| is == name);
    match found.next() {
        Some((_, old)) => *old = value,
        None => message.headers.push((name.into(), value)),
    }
}
