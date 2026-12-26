//! A made-up desk phone, written from RFC 3261 and on its own. It knows nothing about the parts
//! under test, and complains about everything that a real phone could trip over.
//!
//! It also stands for whoever talks at the other end of a phone line, see `line.rs`.

use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use md5::{Digest, Md5};
use types::{Random, Repeatable};

use crate::{
    message::{COOKIE, Message, Start, address, in_challenge, parameter, tag},
    page::{self, Opened, Page},
    talk::{self, ALAW, Ear, KEYS, ULAW, Voice, Wanted},
};
pub use transfer::{GivenAway, Transfer};

mod transfer;

/// The timers of RFC 3261, table 4.
pub const T1: Duration = Duration::from_millis(500);
pub const T2: Duration = Duration::from_secs(4);
pub const GIVE_UP: Duration = Duration::from_secs(32);
/// Phones stop by themselves when a caller has gone and nobody could tell them.
const RINGS_AT_MOST: Duration = Duration::from_secs(60);
/// A phone that was signed in and gets no reply any more.
const TRIES_AGAIN: Duration = Duration::from_secs(30);
/// For packets that were on their way when a call ended, or when its sound changed.
const ON_THE_WAY: Duration = Duration::from_secs(1);

/// What phones do differently.
#[derive(Debug, Clone)]
pub struct Habits {
    pub takes_calls: TakesCalls,
    /// Says 100 as soon as a call is there, as most phones do. If its 180 gets lost, that comes
    /// again only when the INVITE does (RFC 3261, 17.2.1).
    pub says_trying: bool,
    /// Says 180 when it rings. Some phones say nothing until they are answered.
    pub says_it_rings: bool,
    /// So long after the INVITE. Some phones need a while before they ring.
    pub rings_after: Duration,
    /// Rings for as long as `Expires` in the INVITE says, and then refuses it with 487 (RFC 3261,
    /// 13.3.1). Other phones do not look at that.
    pub keeps_to_expires: bool,
    /// Signs the next request with the last challenge instead of waiting for a new one.
    pub keeps_challenge: bool,
    /// Has forgotten a call as soon as it has hung up, so a BYE from the other side gets 481.
    pub forgets_at_once: bool,
    pub takes_changes: TakesChanges,
    /// Calls without an offer, and says what it can do only in the ACK (RFC 3261, 13.2.1).
    pub offers_late: bool,
    pub codecs: Vec<u8>,
    /// Sends and understands keys as RFC 4733 says. Some phones leave them out of an offer now and
    /// then, such as the one that holds the call.
    pub has_keys: bool,
    /// How many milliseconds of sound it wants in a packet. It sends what the other side wants.
    pub length: u32,
    /// Names every codec that both have in its answer, and not only one. Then it sends the last of
    /// them, because all of them are agreed (RFC 3264, 6.1 and 7).
    pub answers_all: bool,
    /// What stands behind its address in `Contact`.
    pub contact: String,
    /// Its signalling leaves from this port, and it does not write `rport`. It listens at the port
    /// in its `Via` and nowhere else, like the older Cisco phones (RFC 3261, 18.2.2).
    pub sends_from: Option<u16>,
    /// Writes things into its first INVITE that hardly any phone writes. See `oddly`.
    pub dials_oddly: bool,
    /// Says 183 with a description in place of 180, and sends its sound from then on: a provider
    /// that plays its own ringing tone, or a voice that says why nobody answers (RFC 3960).
    pub talks_early: bool,
    /// Once somebody has transferred a call with it.
    pub given_away: GivenAway,
    /// Does not want to hear what became of a call that it gave away (RFC 4488).
    pub wants_no_news: bool,
    /// Names its other call from its own side and not from ours, see `Phone::join`.
    pub swaps_tags: bool,
}

impl Default for Habits {
    fn default() -> Self {
        Self {
            takes_calls: TakesCalls::WhenTold,
            says_trying: false,
            says_it_rings: true,
            rings_after: Duration::ZERO,
            keeps_to_expires: false,
            keeps_challenge: false,
            forgets_at_once: false,
            takes_changes: TakesChanges::Always,
            offers_late: false,
            codecs: vec![ALAW, ULAW],
            has_keys: true,
            length: talk::BLOCK,
            answers_all: false,
            contact: String::new(),
            sends_from: None,
            dials_oddly: false,
            talks_early: false,
            given_away: GivenAway::Waits,
            wants_no_news: false,
            swaps_tags: false,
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

/// What a phone does with an INVITE during a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TakesChanges {
    Always,
    /// Answers with this, such as 488.
    Never(u16),
    /// Does not reply to it at all.
    Silent,
}

/// What a phone wants during a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// It goes on sending, such as music, and does not listen (RFC 3264, 8.4).
    Hold,
    /// Neither to send nor to listen.
    Pause,
    /// To send and to listen. If it does that already, it says the same as before.
    GoOn,
    /// To have its sound at another port (RFC 3264, 8.3.1).
    Move,
    /// To hear what the other side can do. Its INVITE has no offer, so it gets one.
    Ask,
}

/// Which way the sound goes, seen from one side (RFC 3264, 5.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Direction {
    pub sends: bool,
    pub hears: bool,
}

impl Default for Direction {
    fn default() -> Self {
        Self::BOTH
    }
}

impl Direction {
    pub const BOTH: Self = Self::new(true, true);
    pub const SENDS: Self = Self::new(true, false);
    pub const HEARS: Self = Self::new(false, true);
    pub const NEITHER: Self = Self::new(false, false);

    const fn new(sends: bool, hears: bool) -> Self {
        Self { sends, hears }
    }

    fn line(self) -> &'static str {
        match (self.sends, self.hears) {
            (true, true) => "a=sendrecv",
            (true, false) => "a=sendonly",
            (false, true) => "a=recvonly",
            (false, false) => "a=inactive",
        }
    }

    /// Of the one who has written this. It is both if nothing is said about it.
    fn of(sdp: &str) -> Self {
        let says = |it: &Self| sdp.split("\r\n").any(|line| line == it.line());
        let all = [Self::BOTH, Self::SENDS, Self::HEARS, Self::NEITHER];
        all.into_iter().find(says).unwrap_or_default()
    }

    /// The same, seen from the other side.
    fn mirrored(self) -> Self {
        Self::new(self.hears, self.sends)
    }

    fn and(self, other: Self) -> Self {
        Self::new(self.sends && other.sends, self.hears && other.hears)
    }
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
    /// What each INVITE got that this phone sent during the call. 0 is nothing at all.
    pub later_offers: Vec<u16>,
    /// How many INVITEs of the other side it has accepted during the call.
    pub changes: u32,
    /// Each time that somebody has tried to give it away.
    pub transfers: Vec<Transfer>,
    pub terms: Terms,
    /// What the other side gave as `Reason` when it ended the call.
    pub reason: Option<String>,
    pub changed: Duration,
    /// When the other side cannot send sound any more. After we have hung up, it may still do so
    /// until our BYE is there.
    both_know_the_end: Option<Duration>,
    pub ear: Ear,
    /// The engine itself speaks here, and nobody else.
    pub is_for_help: bool,
    /// The same, until somebody at the other end of a line answers.
    pub can_reach_line: bool,
    pub voice: Option<Voice>,
    /// Where its sound comes from, and where the phone listens to it.
    pub sound_port: u16,
    /// Where it listens as well: in the new place as long as nobody has agreed to it, and then for
    /// a moment in the old one.
    moves_to: Option<u16>,
    has_left: Option<(u16, Duration)>,
    /// Sound that came before the answer: from where, and as what.
    came_early: Vec<(SocketAddr, u8)>,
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
    /// When it says that it rings.
    rings_at: Option<Duration>,
    rings_until: Option<Duration>,
    /// What this phone wants next, and when it may ask for it.
    wish: Option<(Change, Duration)>,
    /// What it has asked for, until the final reply is here.
    open: Option<(Change, Offer)>,
}

/// What both sides have said about the sound of a call, and what follows from it.
#[derive(Debug, Clone, Default)]
pub struct Terms {
    /// What this phone does now.
    pub way: Direction,
    /// What each side would like to do. One that holds the call does not want to listen.
    wants: Direction,
    they_want: Direction,
    /// The last description of each side, and the number of ours (RFC 3264, 8).
    ours: String,
    number: u32,
    theirs: String,
    /// What may arrive. The last one is what was agreed last. The ones before it count until the
    /// other side knows that, and a moment longer.
    hears: Vec<Hears>,
    /// What our open offer says that we listen to. It may come before the answer (RFC 3264, 5.1).
    early: Option<Hears>,
}

#[derive(Debug, Clone)]
struct Hears {
    from: SocketAddr,
    codecs: Vec<u8>,
    /// `false`: only reports. Those come also while a call is on hold.
    is_on: bool,
    until: Duration,
}

impl Terms {
    /// Whether both have agreed on keys.
    pub fn has_keys(&self) -> bool {
        let agreed = self.hears.last();
        agreed.is_some_and(|agreed| agreed.codecs.contains(&KEYS))
    }
}

/// What we have offered. Without codecs, we have asked for an offer.
#[derive(Debug, Clone)]
struct Offer {
    codecs: Vec<u8>,
    way: Direction,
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
    number: u64,
    /// See `Message::handshake`.
    handshake: String,
    call: Option<usize>,
    /// An INVITE during a call.
    is_later: bool,
    /// Our reply to it has made an offer, so its ACK has the answer.
    offer: Option<Offer>,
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

pub struct Phone {
    pub user: String,
    pub password: String,
    /// It says this with all of its sound, so that others know who talks.
    pub who: u16,
    /// Whoever talks at the other end of a line. Calls come for any number there.
    pub is_behind_provider: bool,
    /// It is a page in a browser, and no desk phone. See `page.rs`.
    pub page: Option<Page>,
    /// Where its packets come from.
    pub address: SocketAddr,
    /// What it believes and writes. Different behind NAT.
    says: SocketAddr,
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
    /// The port that it leaves from, where it goes, and what it is.
    pub out: Vec<(u16, SocketAddr, Vec<u8>)>,
    pub complaints: Vec<String>,
    /// Descriptions whose number went up by more than one. RFC 3264, 8 wants exactly one. The
    /// office also counts an offer that has never left it, because the phone made one first. A
    /// number that goes up too far does no harm, but one that comes twice is taken for the old
    /// description. So this is no complaint of the phone, and the test says whether it may be.
    pub jumps: Vec<String>,
    /// Which `INVITE` or `BYE` got no final reply although it was sent again and again, or which
    /// final reply got no `ACK`, and what to say about it. A storm can do that as well, and only the
    /// office knows what it has lost.
    pub unheard: Vec<(String, String)>,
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
            is_behind_provider: false,
            page: None,
            address,
            says: address,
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
            jumps: Vec::new(),
            unheard: Vec::new(),
        }
    }

    /// Behind a router that changes its address.
    pub fn believes(&mut self, says: SocketAddr) {
        self.says = says;
    }

    /// From now on it is a page in a browser, which finds the sound of the office at `engine`.
    pub fn in_a_browser(&mut self, engine: IpAddr) {
        let seed = self.number();
        self.page = Some(Page::new(seed, engine));
    }

    /// What the office is called in an address.
    fn host(&self) -> String {
        match &self.page {
            Some(_) => page::OFFICE.into(),
            None => self.office.ip().to_string(),
        }
    }

    /// Where the sound of the office has to come from.
    fn engine(&self) -> IpAddr {
        let page = self.page.as_ref();
        page.map_or(self.office.ip(), |page| page.engine)
    }

    /// A call is about to begin. It will be the next one in `calls`.
    fn begin_sound(&mut self, sound_port: u16) {
        let at = SocketAddr::new(self.address.ip(), sound_port);
        if let Some(page) = &mut self.page {
            page.begin(self.calls.len(), at);
        }
    }

    /// What that call says about its sound at first.
    fn first_offer(&self, sound_port: u16) -> String {
        let (codecs, length) = (self.can(), self.habits.length);
        let at = SocketAddr::new(self.says.ip(), sound_port);
        match &self.page {
            Some(page) => page.describe(self.calls.len(), &codecs, length, (1, false)),
            None => talk::describe(at, &codecs, length, 1),
        }
    }

    /// Somebody closes the page. Its calls are over at once, and it says nothing more.
    pub fn is_closed(&mut self, now: Duration) {
        for call in 0..self.calls.len() {
            self.change(now, call, State::Ended(End::HungUpHere));
            if let Some(it) = self.calls.get_mut(call) {
                it.both_know_the_end.get_or_insert(now);
            }
        }
        self.sent.clear();
        self.got.clear();
        (self.renew_at, self.registered_until) = (None, None);
    }

    /// Whether the sound of its last call is sealed with keys that both have. A desk phone needs
    /// none.
    pub fn is_ready(&self) -> bool {
        let last = self.calls.len().saturating_sub(1);
        self.page.as_ref().is_none_or(|page| page.is_ready(last))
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
        self.dial_address(now, format!("sip:{number}@{}", self.host()))
    }

    pub fn dial_address(&mut self, now: Duration, uri: String) -> usize {
        let from = format!("<sip:{}@{}>", self.user, self.host());
        let to = format!("<{uri}>");
        self.dial_as(now, uri, (&from, &to), Vec::new())
    }

    /// The same with any `From` and `To`, and with more headers.
    pub fn dial_as(
        &mut self,
        now: Duration,
        uri: String,
        (from, to): (&str, &str),
        more: Vec<(String, String)>,
    ) -> usize {
        let mark = self.word();
        let here = format!("{from};tag={mark}");
        let there = to.to_owned();
        let id = self.word();
        let first = 1 + self.number() % 5000;
        let mut invite = self.new_request("INVITE", &uri, (&here, &there), &id, first);
        invite
            .headers
            .push(("Contact".into(), format!("<{}>", self.contact())));
        invite.headers.extend(more);
        let mut terms = Terms::default();
        let sound_port = self.free_port();
        self.begin_sound(sound_port);
        if !self.habits.offers_late {
            invite.body = self.first_offer(sound_port);
            (terms.ours, terms.number) = (invite.body.clone(), 1);
        }
        if self.habits.dials_oddly {
            invite = oddly(invite);
        }
        self.calls.push(Call {
            is_outgoing: true,
            state: State::Calling,
            codes: Vec::new(),
            later_offers: Vec::new(),
            changes: 0,
            transfers: Vec::new(),
            terms,
            shown: String::new(),
            reason: None,
            changed: now,
            both_know_the_end: None,
            ear: Ear::new(self.is_behind_provider),
            is_for_help: false,
            can_reach_line: false,
            voice: None,
            sound_port,
            moves_to: None,
            has_left: None,
            came_early: Vec::new(),
            id,
            here,
            there,
            target: uri,
            number: first,
            their_number: None,
            invite: invite.clone(),
            must_end: false,
            answer_at: None,
            rings_at: None,
            rings_until: None,
            wish: None,
            open: None,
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
        let Ok(wanted) = read(self.page.as_ref(), &it.invite.body) else {
            return;
        };
        let Some(answer) = self.agree(now, call, &wanted, Direction::BOTH) else {
            self.refuse(now, call, 488, "Not Acceptable Here");
            return;
        };
        let mut reply = self.reply_to_invite(call, 200, "OK");
        reply
            .headers
            .push(("Contact".into(), format!("<{}>", self.contact())));
        reply.body = answer;
        self.final_reply(now, call, &reply, 200);
        self.change(now, call, State::Answered);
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

    /// Wants something else during the call. If an INVITE is still under way there, this waits
    /// until it is over (14.1).
    pub fn offer_again(&mut self, now: Duration, call: usize, change: Change) {
        if let Some(it) = self.calls.get_mut(call) {
            it.wish = Some((change, now));
        }
        self.go_on(now, call);
    }

    /// See `Voice::press`. If nobody has agreed on keys, nothing happens.
    pub fn press(&mut self, call: usize, key: u8) {
        if let Some(it) = self.calls.get_mut(call)
            && it.terms.has_keys()
            && let Some(voice) = &mut it.voice
        {
            voice.press(key);
        }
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

    /// What comes to a page through its connection.
    pub fn hears(&mut self, now: Duration, bytes: &[u8]) {
        self.received(now, self.office, bytes);
    }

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
                "NOTIFY" => self.notified(now, &message),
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
        for call in 0..self.calls.len() {
            self.go_on(now, call);
        }
    }

    /// `port` is where it came to. Sound comes to an even one, and reports to the one above it. A
    /// page gets everything at one port, sealed.
    pub fn heard(&mut self, now: Duration, from: SocketAddr, port: u16, packet: &[u8]) {
        let Some(page) = &mut self.page else {
            return self.hears_sound(now, (from, port), port % 2 == 1, packet);
        };
        let call = self.calls.iter().rposition(|call| call.listens_on(port));
        let mut replies = Vec::new();
        let opened = match call {
            Some(call) => page.opens(now, call, packet, &mut replies),
            None => Err("something for a port that no call has".into()),
        };
        let replies = replies.into_iter().map(|reply| (port, from, reply));
        self.out.extend(replies);
        match opened {
            Ok(Opened::Sound(sound)) => self.hears_sound(now, (from, port), false, &sound),
            Ok(Opened::Report(report)) => self.hears_sound(now, (from, port), true, &report),
            Ok(Opened::Nothing) => {}
            Err(why) => self.complain(now, &why, packet.get(..16).unwrap_or(packet)),
        }
        if let Some(call) = call {
            self.gives_up_if_failed(now, call);
        }
    }

    /// Without keys there is no sound. A page ends such a call, as its person would.
    fn gives_up_if_failed(&mut self, now: Duration, call: usize) {
        if self.page.as_ref().is_some_and(|page| page.has_failed(call)) {
            self.hang_up(now, call);
        }
    }

    /// Sound or a report that nothing hides any more.
    fn hears_sound(
        &mut self,
        now: Duration,
        (from, port): (SocketAddr, u16),
        is_report: bool,
        packet: &[u8],
    ) {
        let office = self.engine();
        // The reports for a page come from where its sound comes from.
        let apart = u16::from(is_report && self.page.is_none());
        let grace = |call: &Call| {
            let both_know = call.both_know_the_end;
            both_know.is_none_or(|at| now <= at + ON_THE_WAY)
        };
        // Sound can be faster than the message that explains it (RFC 3264, 5.1).
        let is_early = |call: &Call| call.is_outgoing && call.voice.is_none();
        let open = |call: &&mut Call| {
            call.listens_on(port) && (call.voice.is_some() || is_early(call)) && grace(call)
        };
        let result = match self.calls.iter_mut().rev().find(open) {
            None => Err("sound without a call".into()),
            // The answer has to fit to it, see `take_answer`.
            Some(call) if is_early(call) && from.ip() == office => {
                if let (false, Some(kind)) = (is_report, packet.get(1)) {
                    call.came_early.push((from, kind & 0x7f));
                }
                Ok(())
            }
            Some(call) if is_early(call) => Err(format!("early sound from {from}")),
            Some(call) => {
                let place = SocketAddr::new(from.ip(), from.port() - apart);
                let hears = call.terms.hears.iter().chain(&call.terms.early);
                let hears = hears.filter(|it| it.from == place && now <= it.until);
                let hears: Vec<_> = hears.collect();
                let codecs = hears.iter().filter(|it| it.is_on).flat_map(|it| &it.codecs);
                let codecs: Vec<u8> = codecs.copied().collect();
                if hears.is_empty() {
                    let wanted = call.voice.as_ref().map(|voice| voice.to);
                    Err(format!("sound from {from}, but it was to go to {wanted:?}"))
                } else if is_report {
                    talk::check_report(packet)
                } else if let Some(agreed) = codecs.first() {
                    let kind = packet.get(1).map(|kind| kind & 0x7f);
                    let codec = codecs.iter().find(|codec| Some(**codec) == kind);
                    let codec = *codec.unwrap_or(agreed);
                    let is_of_line = call.can_reach_line && talk::is_said(packet);
                    match codec {
                        _ if call.is_for_help && !is_of_line => {
                            call.ear.recording(now, codec, packet)
                        }
                        KEYS => call.ear.key(packet),
                        _ if call.ear.is_filled && talk::is_silence(packet) => {
                            call.ear.silence(codec, packet)
                        }
                        // The tone before a message, or music while the other one holds the call.
                        _ if !talk::is_said(packet) => call.ear.recording(now, codec, packet),
                        _ => call.ear.packet(now, codec, packet),
                    }
                } else {
                    Err("sound for a phone that does not listen".into())
                }
            }
        };
        if let Err(why) = result {
            self.complain(now, &why, packet.get(..16).unwrap_or(packet));
        }
    }

    /// The engine sends something of its own from this port. That can get lost on the way.
    pub fn is_played_to(&mut self, port: u16) {
        for call in &mut self.calls {
            let mut hears = call.terms.hears.iter();
            call.ear.is_played_to |= hears.any(|it| it.from.port() == port);
        }
    }

    /// The same for a page, where nobody on the way can see what is played, or to which call.
    pub fn is_played_to_all(&mut self) {
        let is_up = |call: &&mut Call| !matches!(call.state, State::Ended(_));
        for call in self.calls.iter_mut().filter(is_up) {
            call.ear.is_played_to = true;
        }
    }

    /// The network of a page has changed. Its sound comes from this address now, and it looks for
    /// the way to the office again at once.
    pub fn moves_to(&mut self, address: IpAddr) {
        self.address.set_ip(address);
        self.says.set_ip(address);
        if let Some(page) = &mut self.page {
            page.asks_now();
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
        let loud = ringing.clone().filter_map(|c| c.rings_at);
        let quiet = ringing.filter_map(|c| c.rings_until);
        let free = (0..self.calls.len()).filter(|call| self.is_free(*call));
        let wishes = free.filter_map(|call| Some(self.calls.get(call)?.wish?.1));
        let calls = voices.chain(answers).chain(loud).chain(quiet).chain(wishes);
        let left = self.calls.iter().filter_map(|c| Some(c.has_left?.1));
        let page = self.page.as_ref().and_then(Page::next_due);
        let all = sent
            .chain(got)
            .chain(calls)
            .chain(self.renew_at)
            .chain(left)
            .chain(page);
        all.min().filter(|due| *due < Duration::MAX)
    }

    pub fn due(&mut self, now: Duration) {
        if self.renew_at.is_some_and(|at| at <= now) {
            self.renew_at = None;
            self.register(now);
        }
        for call in 0..self.calls.len() {
            self.call_due(now, call);
            self.go_on(now, call);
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
        it.has_left.take_if(|(_, until)| *until <= now);
        let is_silent = !it.terms.way.sends;
        if let Some(page) = &mut self.page {
            let asked = page.due(now, call).into_iter();
            let asked = asked.map(|(to, packet)| (it.sound_port, to, packet));
            self.out.extend(asked);
        }
        if let Some(voice) = &mut it.voice
            && let Some((packet, is_report)) = voice.due(now, is_silent)
        {
            match &mut self.page {
                // Until it has the keys, nobody could hear it.
                Some(page) => {
                    let sealed = page.seal(call, packet, is_report);
                    let sealed = sealed.map(|packet| (it.sound_port, voice.to, packet));
                    self.out.extend(sealed);
                }
                None => {
                    let mut to = voice.to;
                    to.set_port(to.port() + u16::from(is_report));
                    let port = it.sound_port + u16::from(is_report);
                    self.out.push((port, to, packet));
                }
            }
        }
        self.gives_up_if_failed(now, call);
        let Some(it) = self.calls.get_mut(call) else {
            return;
        };
        if it.state == State::Ringing && it.rings_at.take_if(|at| *at <= now).is_some() {
            self.rings(now, call);
        } else if it.answer_at.is_some_and(|at| at <= now) {
            self.answer(now, call);
        } else if it.state == State::Ringing && it.rings_until.is_some_and(|at| at <= now) {
            let (code, reason) = match self.habits.keeps_to_expires {
                true => (487, "Request Terminated"),
                false => (480, "Temporarily Unavailable"),
            };
            self.refuse(now, call, code, reason);
        }
    }

    fn rings(&mut self, now: Duration, call: usize) {
        let Some(it) = self.calls.get(call).filter(|_| self.habits.talks_early) else {
            let reply = self.reply_to_invite(call, 180, "Ringing");
            return self.reply(&reply, 180, call);
        };
        let agreed = read(self.page.as_ref(), &it.invite.body)
            .ok()
            .and_then(|wanted| self.agree(now, call, &wanted, Direction::BOTH));
        // Then its answer will say no.
        let Some(sound) = agreed else {
            return;
        };
        let mut reply = self.reply_to_invite(call, 183, "Session Progress");
        reply
            .headers
            .push(("Contact".into(), format!("<{}>", self.contact())));
        reply.body = sound;
        self.reply(&reply, 183, call);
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
            let message = sent.message.write();
            self.post(message);
        }
    }

    fn got_no_reply(&mut self, now: Duration, sent: &Sent) {
        self.no_final_reply(now, &sent.message);
        let Some(call) = sent.call else {
            self.refused_to_register = Some(0);
            if self.registered_until.is_some() && self.register_for > 0 {
                self.renew_at = Some(now + TRIES_AGAIN);
            }
            return;
        };
        match sent.message.method() {
            "INVITE" if is_later(&sent.message) => {
                self.later_offer_got(call, 0);
                // 14.1: without any reply, the call is over as well. The last INVITE may have
                // arrived all the same. Then the sound goes by it until our BYE is there.
                self.give_up(now, call);
            }
            "INVITE" if !self.has_ended(call) => {
                self.change(now, call, State::Ended(End::NoReply));
            }
            // The INVITE is given up a while after its CANCEL (9.1).
            "CANCEL" if !self.has_ended(call) => {
                let of_call = |other: &mut Sent| other.call == Some(call);
                let others: Vec<Sent> = self.sent.extract_if(.., of_call).collect();
                for other in others.iter().filter(|other| !other.is_done) {
                    self.no_final_reply(now, &other.message);
                }
                self.change(now, call, State::Ended(End::NoReply));
            }
            "BYE" => self.needs_reply_soon(now, call),
            // 12.2.1.2: without any reply, the call is over as well.
            "REFER" => {
                self.has_come_of_it(call, 0);
                self.give_up(now, call);
            }
            _ => {}
        }
    }

    /// 13.3.1 and 15.1.2: every `INVITE` gets one, also when the call is over before that. And so
    /// does every `BYE` and every `REFER`, also when it is for no call.
    fn no_final_reply(&mut self, now: Duration, request: &Message) {
        if let Some(which) = request.handshake() {
            let what = format!("{now:.3?} {}: no final reply to {which}", self.user);
            self.unheard.push((which, what));
        }
    }

    /// Timers G, H, I and J.
    fn got_due(&mut self, now: Duration, place: usize) {
        let Some(got) = self.got.get_mut(place) else {
            return;
        };
        if got.until <= now {
            let got = self.got.remove(place);
            if got.next.is_some() {
                let who = &self.user;
                let which = got.handshake;
                let what = format!("{now:.3?} {who}: no ACK for {} to {which}", got.code);
                self.unheard.push((which, what));
            }
            // 13.3.1.4 and 14.2: nobody has confirmed the call, or the change.
            if let (Some(call), true, 200) = (got.call, got.next.is_some(), got.code) {
                self.give_up(now, call);
            } else if let (Some(call), false, 0) = (got.call, got.is_later, got.code) {
                self.change(now, call, State::Ended(End::NoReply));
            }
        } else if got.next.is_some_and(|next| next <= now) {
            got.wait = (got.wait * 2).min(T2);
            got.next = Some(now + got.wait);
            let reply = got.reply.clone().unwrap_or_default();
            self.post(reply);
        }
    }

    /// Whether the phone still has something to say, apart from signing in again and from saying
    /// that it is there.
    pub fn is_idle(&self) -> bool {
        let ended = |call: &Call| matches!(call.state, State::Ended(_));
        self.sent.iter().all(|sent| sent.call.is_none())
            && self.got.iter().all(|got| got.method == "OPTIONS")
            && self.calls.iter().all(ended)
    }

    // --- Requests of theirs ---

    fn invited(&mut self, now: Duration, message: &Message) -> Result<(), String> {
        if self.is_repeated(message) {
            return Ok(());
        }
        let uri = self.contact();
        match &message.start {
            Start::Request { uri: to, .. } if *to == uri => {}
            // Its provider knows every number, and has looked at this one.
            _ if self.is_behind_provider && !is_later(message) => {}
            _ => return Err(format!("not to our contact, which is {uri}")),
        }
        let id = message.need("Call-ID");
        if let Some(call) = self.calls.iter().position(|call| call.id == id) {
            return self.invited_again(now, message, call);
        }
        let wanted = read(self.page.as_ref(), &message.body)?;
        if wanted.to.ip() != self.engine() {
            return Err(format!("our sound is to go to {}", wanted.to));
        }
        let from = message.need("From");
        let here = format!("{};tag={}", message.need("To"), self.word());
        let number = 1 + self.number() % 5000;
        let sound_port = self.free_port();
        self.begin_sound(sound_port);
        self.calls.push(Call {
            is_outgoing: false,
            state: State::Ringing,
            codes: Vec::new(),
            later_offers: Vec::new(),
            changes: 0,
            transfers: Vec::new(),
            terms: Terms {
                theirs: message.body.clone(),
                ..Terms::default()
            },
            shown: from.split(";tag=").next().unwrap_or_default().into(),
            reason: None,
            changed: now,
            both_know_the_end: None,
            ear: Ear::new(self.is_behind_provider),
            is_for_help: false,
            can_reach_line: false,
            voice: None,
            sound_port,
            moves_to: None,
            has_left: None,
            came_early: Vec::new(),
            id: id.into(),
            here,
            there: from.into(),
            target: address(message.need("Contact")).into(),
            number,
            their_number: message.cseq().map(|(number, _)| number),
            invite: message.clone(),
            must_end: false,
            answer_at: None,
            rings_at: None,
            rings_until: None,
            wish: None,
            open: None,
        });
        let call = self.calls.len() - 1;
        self.got.push(Got {
            branch: message.branch().unwrap_or_default().into(),
            method: "INVITE".into(),
            number: message.cseq().map_or(0, |(number, _)| number),
            handshake: message.handshake().unwrap_or_default(),
            call: Some(call),
            is_later: false,
            offer: None,
            reply: None,
            code: 0,
            next: None,
            wait: T1,
            until: match self.habits.takes_calls {
                TakesCalls::Silent => now + 2 * GIVE_UP,
                _ => Duration::MAX,
            },
        });
        if self.habits.says_trying && self.habits.takes_calls != TakesCalls::Silent {
            self.reply(&message.reply(100, "Trying"), 100, call);
        }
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
        let expires = message
            .get("Expires")
            .and_then(|seconds| seconds.parse().ok());
        let rings_for = match self.habits.keeps_to_expires {
            true => expires.map(Duration::from_secs),
            false => Some(RINGS_AT_MOST),
        };
        if let Some(it) = self.calls.get_mut(call) {
            it.rings_until = rings_for.map(|time| now.saturating_add(time));
            let rings_at = now + self.habits.rings_after;
            it.rings_at = self.habits.says_it_rings.then_some(rings_at);
        }
        self.call_due(now, call);
        Ok(())
    }

    /// An INVITE for a call that is there already (14.2).
    fn invited_again(
        &mut self,
        now: Duration,
        message: &Message,
        call: usize,
    ) -> Result<(), String> {
        let is_ours = self.call_of(message) == Some(call);
        let it = self.calls.get_mut(call).ok_or("no call")?;
        if !is_ours || tag(message.need("From")) != tag(&it.there) {
            self.answer_once(now, message, 481, "Call/Transaction Does Not Exist", None)?;
            return Err("a second INVITE for a call that we know".into());
        }
        let number = message.cseq().map_or(0, |(number, _)| number);
        let last = it.their_number;
        match it.state {
            State::Answered | State::Talking => {}
            State::Calling | State::Ringing => {
                self.reply_again(now, call, message, 500, None);
                return Err("a second INVITE before the first one had its answer".into());
            }
            State::Ended(end) => {
                // Their BYE has overtaken it, or it was sent before ours was there. Then it may
                // still be repeated, but there is only one.
                let is_older = last.is_some_and(|last| number < last);
                let known = it.both_know_the_end;
                let is_soon = known.is_none_or(|at| now <= at + GIVE_UP);
                let is_481 = |got: &Got| got.call == Some(call) && got.is_later && got.code == 481;
                let is_first = !self.got.iter().any(is_481);
                let is_ours = matches!(end, End::HungUpHere | End::NoReply);
                let can_cross = is_older || is_ours && is_soon && is_first;
                self.reply_again(now, call, message, 481, None);
                let wrong = "an INVITE for a call that is over";
                return can_cross.then_some(()).ok_or(wrong.into());
            }
        }
        if last.is_some_and(|last| number <= last) {
            self.reply_again(now, call, message, 500, None);
            return Err("an INVITE whose CSeq is not higher than the last one".into());
        }
        it.their_number = Some(number);
        it.target = address(message.need("Contact")).into();
        let of_call = |got: &&Got| got.call == Some(call) && got.is_later;
        // The answer to an offer of ours is not here yet. This one comes again after it, and is
        // read then.
        let mut others = self.got.iter().filter(of_call);
        let is_open = others.any(|got| got.offer.is_some() && got.next.is_some());
        let missed = last.map_or(0, |last| number - last - 1);
        let sound = (!is_open && !message.body.is_empty())
            .then(|| self.read_again(call, missed, &message.body))
            .transpose();
        let sound = match sound {
            Ok(sound) => sound,
            Err(why) => {
                self.reply_again(now, call, message, 488, None);
                return Err(why);
            }
        };
        let mut others = self.got.iter().filter(of_call);
        // Whoever sent it gives up after that time, and may try again.
        if others.any(|got| got.code == 0 && now + GIVE_UP < got.until) {
            self.reply_again(now, call, message, 500, None);
            return Err("an INVITE while the last one still waits".into());
        }
        let code = match self.habits.takes_changes {
            TakesChanges::Silent => 0,
            _ if is_open || self.is_inviting(call) => 491,
            TakesChanges::Never(code) => code,
            TakesChanges::Always => 200,
        };
        if code != 200 {
            self.reply_again(now, call, message, code, None);
            return Ok(());
        }
        let (body, offer) = match sound {
            Some((wanted, way)) => (self.agree(now, call, &wanted, way), None),
            None => {
                let way = self.calls.get(call).ok_or("no call")?.terms.wants;
                let codecs = self.can();
                let body = self.describe(call, &codecs, way, false);
                (Some(body), Some(Offer { codecs, way }))
            }
        };
        let Some(body) = body else {
            self.reply_again(now, call, message, 488, None);
            return Ok(());
        };
        self.reply_again(now, call, message, 200, Some((body, offer)));
        if let Some(it) = self.calls.get_mut(call) {
            it.changes += 1;
        }
        Ok(())
    }

    /// The final reply to an INVITE during a call. It is repeated until the ACK is here. 0 is none.
    fn reply_again(
        &mut self,
        now: Duration,
        call: usize,
        message: &Message,
        code: u16,
        sound: Option<(String, Option<Offer>)>,
    ) {
        let reason = match code {
            200 => "OK",
            481 => "Call/Transaction Does Not Exist",
            488 => "Not Acceptable Here",
            491 => "Request Pending",
            _ => "No",
        };
        let mut reply = message.reply(code, reason);
        let mut offer = None;
        if let Some((body, offered)) = sound {
            reply = reply.with("Contact", format!("<{}>", self.contact()));
            (reply.body, offer) = (body, offered);
        }
        if code == 500 {
            reply = reply.with("Retry-After", "5");
        }
        let bytes = reply.write();
        let is_silent = code == 0;
        if !is_silent {
            self.post(bytes.clone());
        }
        self.got.push(Got {
            branch: message.branch().unwrap_or_default().into(),
            method: "INVITE".into(),
            number: message.cseq().map_or(0, |(number, _)| number),
            handshake: message.handshake().unwrap_or_default(),
            call: Some(call),
            is_later: true,
            offer,
            reply: (!is_silent).then_some(bytes),
            code,
            next: (!is_silent).then_some(now + T1),
            wait: T1,
            until: now + if is_silent { 2 * GIVE_UP } else { GIVE_UP },
        });
    }

    fn acknowledged(&mut self, now: Duration, message: &Message) -> Result<(), String> {
        let call = self.call_of(message).ok_or("an ACK for no call")?;
        let number = message.cseq().map(|(number, _)| number);
        let branch = message.branch().unwrap_or_default();
        // For an answer it goes to our contact (12.2.1.1), and for a refusal to where its INVITE
        // went (17.1.1.3).
        let is_no = |got: &Got| got.code >= 300 && !got.is_later && got.branch == branch;
        let first = self.calls.get(call).map(|it| &it.invite.start);
        let wanted = match first {
            Some(Start::Request { uri, .. }) if self.got.iter().any(is_no) => uri.clone(),
            _ => self.contact(),
        };
        if !matches!(&message.start, Start::Request { uri, .. } if *uri == wanted) {
            return Err(format!("an ACK that is not to {wanted}"));
        }
        let invites = self
            .got
            .iter_mut()
            .filter(|got| got.call == Some(call) && got.method == "INVITE");
        let mut invites = invites.peekable();
        // Again, because our reply was repeated before the ACK was here.
        if invites.peek().is_none() {
            return Ok(());
        }
        let Some(got) = invites.find(|got| Some(got.number) == number) else {
            return Err("an ACK with another CSeq than its INVITE".into());
        };
        if got.code < 200 {
            return Err("an ACK before there was an answer".into());
        }
        // For a refusal it belongs to the INVITE, for an answer it stands alone (17.1.1.3,
        // 13.2.2.4).
        if (got.code < 300) == (got.branch == branch) {
            return Err(format!("the branch of an ACK for a {}", got.code));
        }
        let is_first = got.next.take().is_some();
        if is_first {
            got.until = now + GIVE_UP;
        }
        let (is_later, is_yes) = (got.is_later, got.code < 300);
        // 13.2.1: it has a description if our reply has made an offer, and only then.
        let done = match (got.offer.clone(), message.body.as_str()) {
            (None, "") => Ok(()),
            (None, _) => Err("an ACK with a description that nobody has asked for".into()),
            (Some(_), "") => Err("an ACK without the answer to our offer".into()),
            (Some(offer), sdp) if is_first => self.take_answer(now, call, sdp, &offer),
            (Some(_), _) => Ok(()),
        };
        let it = self.calls.get_mut(call).ok_or("no call")?;
        let (state, must_end) = (it.state, it.must_end);
        // After a no, everything is as before, also what an open offer of ours says.
        if is_first && is_yes && it.their_number == number {
            self.settle(now, call);
        }
        if state == State::Answered && !is_later {
            self.change(now, call, State::Talking);
            if must_end {
                self.bye(now, call);
            }
        }
        done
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
        // It has given up, and the last copy of its INVITE has arrived all the same. So there is a
        // call, and this is the first that it hears of it.
        if it.state == State::Ended(End::NoReply) && tag(&it.there).is_none() {
            it.both_know_the_end = Some(now);
            return self.answer_once(now, message, gone.0, gone.1, Some(call));
        }
        it.reason = message.get("Reason").map(str::to_owned);
        if tag(message.need("From")) != tag(&it.there) {
            return Err("a BYE from someone else than the one we talk to".into());
        }
        let number = message.cseq().map(|(number, _)| number);
        let is_next = number > it.their_number;
        it.their_number = number;
        // Someone has answered, and we have never heard of it (15.1.2).
        let was_calling = it.is_outgoing && it.state == State::Ringing;
        let was_open = was_calling || matches!(it.state, State::Talking | State::Answered);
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
            self.needs_reply_soon(now, call);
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
            self.post(reply);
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
        self.post(bytes.clone());
        self.got.push(Got {
            branch: message.branch().unwrap_or_default().into(),
            method: message.method().into(),
            number: message.cseq().map_or(0, |(number, _)| number),
            handshake: message.handshake().unwrap_or_default(),
            call,
            is_later: false,
            offer: None,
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
        self.post(bytes.clone());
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
        let host = self.host();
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
        let via = self.via();
        let mut request = Message::request(method, uri)
            .with("Via", via)
            .with("Max-Forwards", "70")
            .with("From", from)
            .with("To", to)
            .with("Call-ID", id)
            .with("CSeq", format!("{number} {method}"));
        if self.habits.keeps_challenge && ["REGISTER", "INVITE", "REFER"].contains(&method) {
            self.sign(&mut request);
        }
        request
    }

    /// With a new branch.
    fn via(&mut self) -> String {
        let branch = format!("{COOKIE}{}", self.word());
        if let Some(page) = &self.page {
            return format!("SIP/2.0/WSS {};branch={branch}", page.name);
        }
        let rport = match self.habits.sends_from {
            Some(_) => "",
            None => ";rport",
        };
        format!("SIP/2.0/UDP {}{rport};branch={branch}", self.says)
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

    /// The port that its signalling leaves from.
    fn port(&self) -> u16 {
        self.habits.sends_from.unwrap_or(self.address.port())
    }

    fn post(&mut self, message: Vec<u8>) {
        match &mut self.page {
            Some(page) => page.says.push(message),
            None => self.out.push((self.port(), self.office, message)),
        }
    }

    fn send(&mut self, now: Duration, message: Message, call: Option<usize>) {
        self.post(message.write());
        // A connection loses nothing, so nothing is said twice there (RFC 3261, 17.1.1.2).
        let again = self.page.is_none().then_some(now + T1);
        self.sent.push(Sent {
            message,
            call,
            next: again,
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
        let (ends_soon, left_from) = (self.ends_soon(place), self.port());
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
        if from.is_some_and(|port| port != Ok(left_from)) {
            return Err("rport is not the port that we sent from".into());
        }
        if code < 200 && sent.is_done {
            // Overtaken by the last one.
            return Ok(());
        }
        if code < 200 {
            sent.has_reply = true;
            if method == "INVITE" {
                sent.next = None;
                sent.until = if ends_soon {
                    now + GIVE_UP
                } else {
                    Duration::MAX
                };
            }
        } else if !sent.is_done {
            sent.is_done = true;
            sent.next = None;
            // Long enough to see a repeated one (timers D, K and M).
            sent.until = now + GIVE_UP;
        } else {
            // A repeated one. Only an INVITE has to say that it is here.
            if let Some(ack) = sent.ack.clone() {
                self.post(ack);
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
            ("REFER", Some(call)) => self.refer_replied(now, (message, code), call, request),
            ("BYE", Some(call)) if code == 200 || code == 481 => {
                if let Some(it) = self.calls.get_mut(call) {
                    it.both_know_the_end = Some(now);
                }
                self.needs_reply_soon(now, call);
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
                if code > 100 {
                    // 12.1.2: from here on, the other side has a name in this call.
                    it.there = message.need("To").into();
                    if it.state == State::Calling {
                        self.change(now, call, State::Ringing);
                    }
                }
                self.hears_early(now, call, &message.body);
                if must_end {
                    self.cancel(now, call);
                }
            }
            200..300 => {
                it.there = message.need("To").into();
                it.target = address(message.need("Contact")).into();
                let target = it.target.clone();
                // In the INVITE, the offer can be one part of several.
                let offered = it.terms.ours.clone();
                // Without an offer in our INVITE this is one, and the ACK has the answer (13.2.1).
                let is_late = it.invite.body.is_empty();
                let late = is_late.then(|| self.take_offer(now, call, &message.body));
                let answer = match &late {
                    Some(Ok(answer)) => answer.clone(),
                    _ => String::new(),
                };
                let ack = self.ack_for_answer(call, answer);
                self.post(ack.clone());
                if let Some(sent) = self.sent.get_mut(place) {
                    sent.ack = Some(ack);
                }
                self.change(now, call, State::Talking);
                if must_end {
                    self.bye(now, call);
                    return Ok(());
                }
                let wanted = read(self.page.as_ref(), &message.body)?;
                let is_ours = match &self.page {
                    Some(_) => target.contains(page::OFFICE),
                    None => target.contains(&office.to_string()),
                };
                if wanted.to.ip() != self.engine() || !is_ours {
                    return Err("the call is not with the office".into());
                }
                if let Some(late) = late {
                    return late.map(|_| ());
                }
                let offer = Offer {
                    codecs: codecs_of(self.page.as_ref(), &offered)?,
                    way: Direction::BOTH,
                };
                self.take_answer(now, call, &message.body, &offer)?;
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
        if code < 200 {
            return Ok(());
        }
        let has_ended = self.has_ended(call);
        let it = self.calls.get_mut(call).ok_or("no call")?;
        let (change, offer) = it.open.take().ok_or("we have asked for nothing")?;
        if code < 300 {
            it.target = address(message.need("Contact")).into();
            let (answer, done) = if offer.codecs.is_empty() {
                match self.take_offer(now, call, &message.body) {
                    Ok(answer) => (answer, Ok(())),
                    Err(why) => (String::new(), Err(why)),
                }
            } else {
                let done = self.take_answer(now, call, &message.body, &offer);
                (String::new(), done)
            };
            let number = message.cseq().map_or(0, |(number, _)| number);
            let ack = self.ack_for(call, number, None, answer);
            self.post(ack.clone());
            if let Some(sent) = self.sent.get_mut(place) {
                sent.ack = Some(ack);
            }
            if let Some(it) = self.calls.get_mut(call)
                && let Some(port) = it.moves_to.take()
            {
                it.has_left = Some((it.sound_port, now + ON_THE_WAY));
                it.sound_port = port;
            }
            self.settle(now, call);
            self.later_offer_got(call, code);
            return done;
        }
        let is_outgoing = it.is_outgoing;
        // 15.1.2: a 487 to this can also come a moment before the BYE.
        self.is_over(now, call, has_ended || code == 487);
        self.acknowledge_refusal(place, message);
        if code == 401 && self.take_challenge(message)? && !has_ended {
            let kept = std::mem::replace(&mut self.habits.keeps_challenge, true);
            self.ask_for(now, call, change);
            self.habits.keeps_challenge = kept;
            return Ok(());
        }
        self.later_offer_got(call, code);
        match code {
            // 14.1: the one that has called waits longer, so that the two do not cross again.
            491 => {
                let number = self.number();
                let steps = if is_outgoing {
                    210 + number % 191
                } else {
                    number % 201
                };
                if let Some(it) = self.calls.get_mut(call) {
                    let again = (change, now + Duration::from_millis(10 * steps));
                    it.wish.get_or_insert(again);
                }
            }
            // 12.2.1.2: the other side does not know the call any more.
            408 | 481 => self.give_up(now, call),
            _ => {}
        }
        Ok(())
    }

    /// Our INVITE during a call has come to nothing. What was agreed before still counts.
    ///
    /// If the call ends, the other side may have agreed a moment before it heard of that. Then the
    /// last packets go by our offer.
    fn is_over(&mut self, now: Duration, call: usize, with_the_call: bool) {
        if let Some(it) = self.calls.get_mut(call) {
            it.open = None;
            let place = it.moves_to.take();
            if !with_the_call {
                it.terms.early = None;
            } else if let Some(port) = place {
                it.has_left = Some((port, now + ON_THE_WAY));
            }
        }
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
        sent.ack = Some(ack.clone());
        self.post(ack);
    }

    /// The same call, signed this time (22.2).
    fn dial_again(&mut self, now: Duration, call: usize, mut invite: Message) {
        let via = self.via();
        let Some(it) = self.calls.get_mut(call) else {
            return;
        };
        it.number += 1;
        set(&mut invite, "CSeq", format!("{} INVITE", it.number));
        set(&mut invite, "Via", via);
        self.sign(&mut invite);
        if let Some(it) = self.calls.get_mut(call) {
            it.invite = invite.clone();
        }
        self.send(now, invite, Some(call));
    }

    /// 13.2.2.4: a request of its own, with the number and the signature of its INVITE.
    fn ack_for_answer(&mut self, call: usize, body: String) -> Vec<u8> {
        let Some(it) = self.calls.get(call) else {
            return Vec::new();
        };
        let number = it.invite.cseq().map_or(0, |(number, _)| number);
        let signed = it.invite.get("Authorization").map(str::to_owned);
        self.ack_for(call, number, signed, body)
    }

    fn ack_for(
        &mut self,
        call: usize,
        number: u64,
        signed: Option<String>,
        body: String,
    ) -> Vec<u8> {
        let Some(it) = self.calls.get(call).cloned() else {
            return Vec::new();
        };
        let mut ack = self.new_request("ACK", &it.target, (&it.here, &it.there), &it.id, number);
        if let Some(signed) = signed {
            ack = ack.with("Authorization", signed);
        }
        ack.body = body;
        ack.write()
    }

    // --- Changes during a call ---

    fn is_inviting(&self, call: usize) -> bool {
        self.sent.iter().any(|sent| {
            sent.call == Some(call) && sent.message.method() == "INVITE" && !sent.is_done
        })
    }

    /// No INVITE is under way in this call, neither ours nor theirs. Only then we may send one
    /// (14.1).
    fn is_free(&self, call: usize) -> bool {
        let is_up = |it: &Call| it.state == State::Talking;
        let is_open = |got: &Got| {
            let is_confirmed = got.code >= 200 && got.next.is_none();
            got.call == Some(call) && got.method == "INVITE" && !is_confirmed
        };
        self.calls.get(call).is_some_and(is_up)
            && !self.is_inviting(call)
            && !self.got.iter().any(is_open)
    }

    /// Asks for what this phone wants, if the time for it has come.
    fn go_on(&mut self, now: Duration, call: usize) {
        if !self.is_free(call) {
            return;
        }
        let wish = self.calls.get_mut(call).map(|it| &mut it.wish);
        let wish = wish.and_then(|wish| wish.take_if(|(_, at)| *at <= now));
        if let Some((change, _)) = wish {
            self.ask_for(now, call, change);
        }
    }

    fn ask_for(&mut self, now: Duration, call: usize, change: Change) {
        let Some(mut invite) = self.request_in_call("INVITE", call) else {
            return;
        };
        invite
            .headers
            .push(("Contact".into(), format!("<{}>", self.contact())));
        let wants = self.calls.get(call).map(|it| it.terms.wants);
        let mut offer = Offer {
            codecs: self.can(),
            way: wants.unwrap_or_default(),
        };
        match change {
            Change::Hold => offer.way = Direction::SENDS,
            Change::Pause => offer.way = Direction::NEITHER,
            Change::GoOn => offer.way = Direction::BOTH,
            Change::Move => {
                if let Some(it) = self.calls.get_mut(call) {
                    it.moves_to = Some(it.sound_port + 1000);
                }
            }
            Change::Ask => offer.codecs.clear(),
        }
        if change != Change::Ask {
            invite.body = self.describe(call, &offer.codecs, offer.way, false);
        }
        if let Some(it) = self.calls.get_mut(call) {
            it.terms.early = it.terms.hears.last().map(|agreed| Hears {
                from: agreed.from,
                codecs: offer.codecs.clone(),
                is_on: offer.way.hears,
                until: Duration::MAX,
            });
            it.open = Some((change, offer));
        }
        self.send(now, invite, Some(call));
    }

    /// All that it can hear, for an offer.
    fn can(&self) -> Vec<u8> {
        let mut codecs = self.habits.codecs.clone();
        codecs.extend(self.habits.has_keys.then_some(KEYS));
        codecs
    }

    /// What this phone says about its sound. It has the next number if it is anything new
    /// (RFC 3264, 8).
    fn describe(&mut self, call: usize, codecs: &[u8], way: Direction, is_answer: bool) -> String {
        let (host, length) = (self.says.ip(), self.habits.length);
        let Some(it) = self.calls.get_mut(call) else {
            return String::new();
        };
        let to = SocketAddr::new(host, it.moves_to.unwrap_or(it.sound_port));
        let page = self.page.as_ref();
        let write = |number| {
            let all = match page {
                Some(page) => page.describe(call, codecs, length, (number, is_answer)),
                None => talk::describe(to, codecs, length, number),
            };
            all.replace(Direction::BOTH.line(), way.line())
        };
        let terms = &mut it.terms;
        if terms.ours != write(terms.number) {
            terms.number += 1;
            terms.ours = write(terms.number);
        }
        terms.ours.clone()
    }

    /// Reads what the other side says during a call. So many of its INVITEs have been `missed`.
    fn read_again(
        &mut self,
        call: usize,
        missed: u64,
        sdp: &str,
    ) -> Result<(Wanted, Direction), String> {
        let office = self.engine();
        let it = self.calls.get_mut(call).ok_or("no call")?;
        let way = Direction::of(sdp);
        let both = sdp.replace(way.line(), Direction::BOTH.line());
        let wanted = read(self.page.as_ref(), &both)?;
        if wanted.to.ip() != office {
            return Err(format!("our sound is to go to {}", wanted.to));
        }
        let last = std::mem::replace(&mut it.terms.theirs, sdp.to_owned());
        if let Some(jump) = check_number(&last, sdp, missed)? {
            self.jumps.push(format!("{}: {jump}", self.user));
        }
        Ok((wanted, way))
    }

    fn take_offer(&mut self, now: Duration, call: usize, sdp: &str) -> Result<String, String> {
        let (wanted, way) = self.read_again(call, 0, sdp)?;
        let answer = self.agree(now, call, &wanted, way);
        answer.ok_or("an offer without a codec of ours".into())
    }

    /// The answer has nothing that we have not offered, and it goes the other way (RFC 3264, 6.1).
    fn take_answer(
        &mut self,
        now: Duration,
        call: usize,
        sdp: &str,
        offer: &Offer,
    ) -> Result<(), String> {
        let (wanted, way) = self.read_again(call, 0, sdp)?;
        let is_new = |codec: &&u8| !offer.codecs.contains(codec);
        if let Some(codec) = wanted.codecs.iter().find(is_new) {
            return Err(format!("codec {codec}, which we did not offer"));
        }
        let it = self.calls.get_mut(call).ok_or("no call")?;
        if way != offer.way.mirrored().and(it.terms.they_want) {
            let (theirs, ours) = (way.line(), offer.way.line());
            return Err(format!("{theirs} is no answer to {ours}"));
        }
        it.terms.wants = offer.way;
        let codec = wanted.codecs.first().copied().unwrap_or_default();
        let is_other =
            |(from, kind): &(SocketAddr, u8)| *from != wanted.to || !wanted.codecs.contains(kind);
        let early = std::mem::take(&mut it.came_early);
        let early = early.into_iter().find(is_other);
        // The other side may send any codec that its answer names.
        self.talk(now, call, &wanted, (codec, &wanted.codecs), way.mirrored());
        match early {
            Some((from, kind)) => Err(format!(
                "early sound came from {from} with codec {kind}, but the answer says {wanted:?}"
            )),
            None => Ok(()),
        }
    }

    /// Does what the other side has offered. Gives our answer. `None`: there is no codec that both
    /// have.
    fn agree(
        &mut self,
        now: Duration,
        call: usize,
        wanted: &Wanted,
        their_way: Direction,
    ) -> Option<String> {
        let codecs = self.habits.codecs.iter().copied();
        let mut codecs: Vec<u8> = codecs
            .filter(|codec| wanted.codecs.contains(codec))
            .collect();
        if !self.habits.answers_all {
            codecs.truncate(1);
        }
        let codec = codecs.last().copied()?;
        let has_keys = self.habits.has_keys && wanted.codecs.contains(&KEYS);
        codecs.extend(has_keys.then_some(KEYS));
        let terms = &mut self.calls.get_mut(call)?.terms;
        terms.they_want = their_way;
        let way = terms.wants.and(their_way.mirrored());
        let answer = self.describe(call, &codecs, way, true);
        self.talk(now, call, wanted, (codec, &codecs), way);
        Some(answer)
    }

    /// From now on it sends this codec, and hears these.
    fn talk(
        &mut self,
        now: Duration,
        call: usize,
        wanted: &Wanted,
        (codec, hears): (u8, &[u8]),
        way: Direction,
    ) {
        if self.has_ended(call) {
            return;
        }
        let mut random = [0; 10];
        self.random.fill(&mut random);
        let Some(it) = self.calls.get_mut(call) else {
            return;
        };
        it.terms.way = way;
        it.terms.hears.push(Hears {
            from: wanted.to,
            codecs: hears.to_vec(),
            is_on: way.hears,
            until: Duration::MAX,
        });
        match &mut it.voice {
            // It is still the same sound, only for another place or in another form.
            Some(voice) => {
                (voice.to, voice.codec, voice.length) = (wanted.to, codec, wanted.length);
            }
            none => *none = Some(Voice::new(now, self.who, wanted, codec, random)),
        }
        if let (Some(page), Some(seal)) = (&mut self.page, &wanted.seal) {
            page.knows(now, call, wanted.to, seal);
        }
    }

    /// What the office says before anybody has answered. A page needs it to hear what comes
    /// early, and a desk phone hears that anyway.
    fn hears_early(&mut self, now: Duration, call: usize, sdp: &str) {
        if let Some(page) = &mut self.page
            && let Ok(wanted) = page::read(sdp)
            && let Some(seal) = &wanted.seal
        {
            page.knows(now, call, wanted.to, seal);
        }
    }

    /// The other side knows what was agreed last, too.
    fn settle(&mut self, now: Duration, call: usize) {
        if let Some(it) = self.calls.get_mut(call) {
            let terms = &mut it.terms;
            terms.early = None;
            let older = terms.hears.len().saturating_sub(1);
            for hears in terms.hears.iter_mut().take(older) {
                hears.until = hears.until.min(now + ON_THE_WAY);
            }
            terms.hears.retain(|hears| now < hears.until);
        }
    }

    /// Whether this phone waits for sound there, or for reports at the port above.
    pub fn listens_on(&self, port: u16) -> bool {
        self.calls.iter().any(|call| call.listens_on(port))
    }

    /// Each call has the next one, because sound for the last one can still be on its way.
    fn free_port(&self) -> u16 {
        let is_up = |call: &&Call| !matches!(call.state, State::Ended(_));
        let used = self.calls.iter().filter(is_up).map(|call| call.sound_port);
        let used: Vec<u16> = used.collect();
        let next = self.calls.len() as u16 % 100;
        let mut ports = (0..100).map(|n| 20000 + 2 * self.who + 200 * ((next + n) % 100));
        ports
            .find(|port| !used.contains(port))
            .expect("not that many calls")
    }

    /// The other side is gone. It is told so all the same, in case it is not.
    fn give_up(&mut self, now: Duration, call: usize) {
        if self.has_ended(call) {
            return;
        }
        self.bye(now, call);
        if let Some(it) = self.calls.get_mut(call) {
            it.state = State::Ended(End::NoReply);
        }
    }

    /// Whether the other side has replied to a CANCEL or a BYE of ours. Then this INVITE has to get
    /// its reply soon, also if a "Ringing" from before that comes only now.
    fn ends_soon(&self, place: usize) -> bool {
        let call = self.sent.get(place).and_then(|sent| sent.call);
        let is_cancel =
            |sent: &Sent| sent.call == call && sent.message.method() == "CANCEL" && sent.is_done;
        let of_call = call.and_then(|call| self.calls.get(call));
        self.sent.iter().any(is_cancel)
            || of_call.is_some_and(|call| call.both_know_the_end.is_some())
    }

    /// The call is over, and an INVITE of ours in it still has to get its reply (15.1.2).
    fn needs_reply_soon(&mut self, now: Duration, call: usize) {
        for sent in &mut self.sent {
            let is_invite = sent.message.method() == "INVITE";
            if sent.call == Some(call) && is_invite && sent.until == Duration::MAX {
                sent.until = now + GIVE_UP;
            }
        }
    }

    // --- Small things ---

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
                if let Some(page) = &mut self.page {
                    page.ends(call);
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
        if let Some(page) = &self.page {
            return format!("sip:{}@{};transport=ws", self.user, page.name);
        }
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

    pub fn believed(&self) -> IpAddr {
        self.says.ip()
    }
}

impl Call {
    fn listens_on(&self, port: u16) -> bool {
        let left = self.has_left.map(|(port, _)| port);
        let mut others = self.moves_to.into_iter().chain(left);
        let port = port & !1;
        port == self.sound_port || others.any(|other| other == port)
    }
}

/// Reads what the office says about its sound, as a desk phone or as a page needs it.
fn read(page: Option<&Page>, sdp: &str) -> Result<Wanted, String> {
    match page {
        Some(_) => page::read(sdp),
        None => talk::read(sdp),
    }
}

/// What an offer of our own has named.
fn codecs_of(page: Option<&Page>, sdp: &str) -> Result<Vec<u8>, String> {
    let ours = match page {
        Some(_) => talk::read_as(sdp, page::SEALED),
        None => talk::read(sdp),
    };
    ours.map(|ours| ours.codecs)
}

/// The same INVITE with a second address, which is one too many (RFC 3261, 8.1.1.8), with
/// something that the other side has to be able to do (20.32), and with the place of the phone in
/// front of the description of its sound (RFC 5621).
fn oddly(invite: Message) -> Message {
    let parts = [
        ("application/pidf+xml", "<presence/>"),
        ("application/sdp", invite.body.as_str()),
    ];
    let mut body = String::new();
    for (kind, part) in parts {
        body += &format!("--part\r\nContent-Type: {kind}\r\n\r\n{part}\r\n");
    }
    body += "--part--\r\n";
    let mut odd = invite
        .with("Contact", "<sip:192.0.2.1>")
        .with("Require", "100rel")
        .with("Content-Type", "multipart/mixed;boundary=part");
    odd.body = body;
    odd
}

pub fn word(random: &mut Repeatable) -> String {
    let mut bytes = [0; 8];
    random.fill(&mut bytes);
    format!("{:016x}", u64::from_le_bytes(bytes))
}

/// Inside a call that exists already.
fn is_later(invite: &Message) -> bool {
    tag(invite.need("To")).is_some()
}

/// A description has the same origin as the one before it, and a higher number if anything in it is
/// new (RFC 3264, 8). `missed` of them may have been lost in between. Says if the number has gone
/// up by more than that. Only then can there have been others that never left.
fn check_number(last: &str, sdp: &str, missed: u64) -> Result<Option<String>, String> {
    if last.is_empty() || last == sdp {
        return Ok(None);
    }
    let parts = |sdp: &str| {
        let origin = sdp.split("\r\n").find(|line| line.starts_with("o="));
        let origin = origin.unwrap_or_default().to_owned();
        let mut words: Vec<_> = origin.split(' ').map(str::to_owned).collect();
        let number = (words.len() == 6).then(|| words.remove(2));
        let number: Option<u64> = number.and_then(|number| number.parse().ok());
        (number, words, sdp.replacen(&origin, "", 1))
    };
    let ((was, old_origin, old), (is, origin, new)) = (parts(last), parts(sdp));
    let (Some(was), Some(is)) = (was, is) else {
        return Err("a description without a number".into());
    };
    if origin != old_origin {
        return Err(format!("the origin {old_origin:?} became {origin:?}"));
    }
    let kind = if old == new { "the same" } else { "a new" };
    let went = format!("{kind} description, and its number went from {was} to {is}");
    if is <= was {
        return Err(went);
    }
    if old == new && missed == 0 && is == was + 1 {
        return Err(format!("the number {is} for what was said before"));
    }
    Ok((is > was + 1 + missed).then_some(went))
}

pub fn hash(text: &str) -> String {
    Md5::digest(text)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Replaces a header, or adds it.
pub fn set(message: &mut Message, name: &str, value: String) {
    let mut found = message.headers.iter_mut().filter(|(is, _)| is == name);
    match found.next() {
        Some((_, old)) => *old = value,
        None => message.headers.push((name.into(), value)),
    }
}
