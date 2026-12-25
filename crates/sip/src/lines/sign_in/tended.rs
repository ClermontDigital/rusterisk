//! One line, and what it was asked.

use std::{net::SocketAddr, time::Duration};

use link::Trunk;
use tracing::{info, warn};
use types::{Random, SignalEvent, TrunkId, TrunkState, limits};

use super::{APART, Around, LineLook};
use crate::{
    Out, Path, Settings,
    complaints::Complaints,
    dialog::{Dialog, branch, contact},
    escaped, host,
    leg::SignedCall,
    lines::{
        Places, at_provider, path_to, reach,
        signature::{Asked, NotSigned, Signature, Signer},
        written,
    },
    message::{Address, Method, Response, Uri},
    provider::{SeenAt, min_expires, retry_after, seen_at, signed_in},
    transaction::{RequestSent, Step},
};

/// How many addresses of ours are kept that a provider can still have.
const OUR_CONTACTS: usize = 4;
/// Less than this is so short that somebody should ask the provider about it.
const SHORT: u32 = 40;

#[derive(Debug)]
pub struct Tended {
    line: Trunk,
    /// Stands in all that we send for this line, so that a reply finds its way back.
    name: Box<str>,
    /// The same for as long as we run (RFC 3261, 10.2).
    call_id: Box<str>,
    cseq: u32,
    /// `None`: it does not sign in, or nobody knows its password.
    signer: Option<Signer>,
    /// When the next round begins. `None`: nobody has said it yet.
    next: Option<Duration>,
    round: Option<Round>,
    /// For how long it asks to be signed in.
    seconds: u32,
    signed_in: Option<SignedIn>,
    /// Where we have said that we are, the newest one last.
    contacts: Vec<SocketAddr>,
    /// How many rounds in a row had no reply, and how many brought nothing for another reason that
    /// passes. Together they say how long to wait.
    silent: usize,
    failed: usize,
    /// How often in a row it has said no.
    refused: usize,
    has_replied: bool,
    calls: Calls,
    state: Option<(TrunkState, Duration)>,
    seen_at: SeenAt,
    is_elsewhere: bool,
    why_failed: Option<Box<str>>,
    complaints: Complaints,
}

/// What the provider thinks of the signatures of our calls.
#[derive(Debug, Default)]
struct Calls {
    /// How often in a row it has refused one, while it did not let us sign in either.
    refused: usize,
    /// No ordinary call goes out before.
    not_before: Option<Duration>,
    /// What is wrong with them.
    trouble: Option<Box<str>>,
}

#[derive(Debug, Clone, Copy)]
struct SignedIn {
    until: Duration,
    /// As which address, and where.
    us: SocketAddr,
    at: SocketAddr,
    /// When the next small packet goes out.
    keep_open: Duration,
}

#[derive(Debug)]
struct Round {
    kind: Kind,
    /// Who was asked in it, the last one now.
    asked: Vec<SocketAddr>,
    at: SocketAddr,
    is_inside: bool,
    /// Our address in the open request.
    us: SocketAddr,
    path: Path,
    sent: RequestSent,
    signatures: Asked,
    was_too_short: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    SignIn,
    SignOut,
    Question,
}

impl Tended {
    pub fn new(line: &Trunk, random: &mut dyn Random) -> Self {
        let mut own = [0; 8];
        random.fill(&mut own);
        // Tags of calls have no such letter in front.
        let name: Box<str> = format!("l{:016x}", u64::from_be_bytes(own)).into();
        Self {
            call_id: format!("{name}@rusterisk").into(),
            name,
            cseq: 0,
            signer: line.sign_in.as_ref().and_then(Signer::new),
            line: line.clone(),
            next: None,
            round: None,
            seconds: limits::LINE_SIGNS_IN_FOR,
            signed_in: None,
            contacts: Vec::new(),
            silent: 0,
            failed: 0,
            refused: 0,
            has_replied: false,
            calls: Calls::default(),
            state: None,
            seen_at: SeenAt::default(),
            is_elsewhere: false,
            why_failed: None,
            complaints: Complaints::default(),
        }
    }

    /// It stands in a new site like this. If the provider still knows it by the same name, it goes
    /// on, and is asked soon if anything of it is new. Otherwise it is another line now, and this one
    /// has to sign out: `false`.
    pub fn changes_to(&mut self, line: &Trunk) -> bool {
        if self.line == *line {
            return true;
        }
        let (old, new) = (&self.line, line);
        let is_same = old.server.eq_ignore_ascii_case(&new.server)
            && (old.port, old.our_port, old.inside) == (new.port, new.our_port, new.inside)
            && (&old.domain, &old.from_user) == (&new.domain, &new.from_user)
            && signs_in_as(old) == signs_in_as(new);
        if !is_same {
            return false;
        }
        self.signer = line.sign_in.as_ref().and_then(Signer::new);
        self.line = line.clone();
        self.round = None;
        self.next = None;
        (self.silent, self.failed, self.refused) = (0, 0, 0);
        self.calls = Calls::default();
        true
    }

    pub fn id(&self) -> TrunkId {
        self.line.id
    }

    pub fn is_named(&self, name: &str) -> bool {
        *self.name == *name
    }

    pub fn is_new(&self) -> bool {
        self.next.is_none()
    }

    pub fn begins(&mut self, at: Duration) {
        self.next = Some(at);
    }

    /// Whether something has gone out that has no reply yet.
    pub fn is_waiting(&self) -> bool {
        self.round.is_some()
    }

    pub fn next_due(&self) -> Duration {
        let next = match &self.round {
            Some(round) => round.sent.next_due(),
            None => self.next.unwrap_or_default(),
        };
        let keep_open = self.signed_in.map(|signed_in| signed_in.keep_open);
        keep_open.map_or(next, |keep_open| keep_open.min(next))
    }

    pub fn look(&self, settings: &Settings, places: &Places) -> Option<LineLook> {
        let (state, since) = self.state?;
        Some(LineLook {
            line: self.line.id,
            state,
            since,
            seen_at: self.seen_at,
            signed_in_elsewhere: self.is_elsewhere,
            held_back: self.wants_to_sign_in() && !settings.signs_in,
            why_failed: self.why_failed.clone(),
            unlisted: places.outside(self.line.id),
        })
    }

    pub fn wants_to_sign_in(&self) -> bool {
        let sign_in = self.line.sign_in.as_ref();
        sign_in.is_some_and(|sign_in| sign_in.register)
    }

    pub fn signer(&self) -> Option<&Signer> {
        self.signer.as_ref()
    }

    pub fn takes_calls(&self, now: Duration) -> bool {
        self.calls.not_before.is_none_or(|at| at <= now)
    }

    /// `signer`: what the call was signed with. If the line has another password by now, it says
    /// nothing about that one.
    pub fn has_looked(&mut self, signer: &Signer, what: SignedCall, cx: &mut Around<'_>) {
        if !self.signer.as_ref().is_some_and(|own| own.is_same(signer)) {
            return;
        }
        match what {
            SignedCall::Taken => self.calls = Calls::default(),
            SignedCall::Impossible(why) => {
                self.calls.trouble = Some(format!("its calls cannot be signed: {why}").into());
            }
            SignedCall::Refused(code) => {
                // A 403 can be about the number. It is about us if we cannot sign in either.
                let is_about_us = match code {
                    403 => self.refused > 0,
                    _ => self.signed_in.is_none(),
                };
                if !is_about_us || !self.takes_calls(cx.now) {
                    return;
                }
                let wait = nth(&limits::LINE_WAITS_AFTER_A_NO, self.calls.refused);
                self.calls = Calls {
                    refused: self.calls.refused.saturating_add(1),
                    not_before: Some(cx.now.saturating_add(about(wait, cx.random))),
                    trouble: Some(refused_us(code)),
                };
            }
        }
        // As long as it does not let us sign in, that is what is told.
        if self.signed_in.is_some() || !self.wants_to_sign_in() {
            self.is_there(cx.now, cx.out);
        }
    }

    /// The provider has replied, and lets us sign in if we want that.
    fn is_there(&mut self, now: Duration, out: &mut Out) {
        let trouble = self.calls.trouble.clone();
        let state = match trouble {
            None => TrunkState::Ready,
            Some(_) => TrunkState::SignInFailed,
        };
        self.becomes(state, trouble, now, out);
    }

    fn is(&self, state: TrunkState) -> bool {
        self.state.is_some_and(|(now, _)| now == state)
    }

    pub fn moved(&mut self, now: Duration, settings: &Settings) {
        let us = us(&self.line, settings);
        let is_old = self.signed_in.is_some_and(|it| Some(it.us) != us);
        if is_old && self.round.is_none() {
            self.next = Some(now.saturating_add(APART));
        }
    }

    pub fn has_address(&mut self, now: Duration) {
        if self.is(TrunkState::NoAddress) && self.round.is_none() {
            self.next = Some(now.saturating_add(APART));
        }
    }

    pub fn heard(&mut self, now: Duration, out: &mut Out) {
        self.has_replied = true;
        self.silent = 0;
        if !self.is(TrunkState::NoReply) {
            return;
        }
        if !self.wants_to_sign_in() {
            self.is_there(now, out);
        } else if self.round.is_none() {
            self.next = Some(now.saturating_add(APART));
        }
    }

    pub fn due(&mut self, cx: &mut Around<'_>) {
        self.keep_open(cx);
        if let Some(mut round) = self.round.take() {
            match round.sent.step(cx.now, round.path, cx.out) {
                Step::Wait | Step::Again => self.round = Some(round),
                Step::GiveUp => self.no_reply(round, cx),
            }
        } else if self.next.is_some_and(|next| next <= cx.now) {
            // First the next time and then the work, so a fault leaves nothing that is due for ever.
            self.next = Some(cx.now.saturating_add(limits::LINE_ASKED_EVERY));
            if !self.ask_next(Vec::new(), cx) {
                self.becomes(TrunkState::NoAddress, None, cx.now, cx.out);
            }
        }
    }

    /// A router in front of us forgets a way that nobody uses, and then no call comes in.
    fn keep_open(&mut self, cx: &mut Around<'_>) {
        let Some(signed_in) = &mut self.signed_in else {
            return;
        };
        if signed_in.until <= cx.now {
            self.signed_in = None;
        } else if signed_in.keep_open <= cx.now {
            signed_in.keep_open = cx.now.saturating_add(limits::LINE_KEPT_OPEN_EVERY);
            let path = path_to(&self.line, signed_in.at);
            cx.out
                .packets
                .extend(path.map(|path| (path, b"\r\n\r\n".to_vec())));
        }
    }

    // What goes out.

    /// Asks the next address of this round. `false` if there is none.
    fn ask_next(&mut self, mut asked: Vec<SocketAddr>, cx: &mut Around<'_>) -> bool {
        let next = cx.places.to_ask(self.line.id, &asked);
        let kind = match self.wants_to_sign_in() && self.signer.is_some() && cx.settings.signs_in {
            true => Kind::SignIn,
            false => Kind::Question,
        };
        let Some((at, is_inside)) = next else {
            return false;
        };
        let (Some(path), Some(us)) = (path_to(&self.line, at), us(&self.line, cx.settings)) else {
            return false;
        };
        asked.push(at);
        self.round = Some(Round {
            kind,
            asked,
            at,
            is_inside,
            us,
            path,
            sent: self.send(kind, us, path, &[], cx),
            signatures: Asked::default(),
            was_too_short: false,
        });
        true
    }

    fn send(
        &mut self,
        kind: Kind,
        us: SocketAddr,
        path: Path,
        signatures: &[Signature],
        cx: &mut Around<'_>,
    ) -> RequestSent {
        self.cseq = self.cseq.saturating_add(1);
        let (dialog, branch) = (self.dialog(kind, us), branch(&self.name, self.cseq));
        let sign_in = |seconds: u32| {
            let draft = dialog.draft(&Method::Register, &branch, self.cseq, us);
            let draft = draft.header("Contact", contact(us));
            draft.header("Expires", seconds)
        };
        let (method, mut draft) = match kind {
            Kind::SignIn => (Method::Register, sign_in(self.seconds)),
            Kind::SignOut => (Method::Register, sign_in(0)),
            Kind::Question => (Method::Options, dialog.question(&branch, us)),
        };
        for signature in signatures {
            draft = draft.header(signature.name, &signature.value);
        }
        let request = draft.finish(None);
        let sent = RequestSent::new(cx.now, branch.into(), method, path, request, cx.out);
        sent.within(limits::LINE_REPLIES_WITHIN)
    }

    fn dialog(&self, kind: Kind, us: SocketAddr) -> Dialog {
        let line = &self.line;
        let provider = at_provider(line, None);
        let user = line.sign_in.as_ref().map(|sign_in| &sign_in.user);
        let user = line.from_user.as_ref().or(user).map(|user| escaped(user));
        let ours = match (&line.sign_in, user) {
            (Some(_), user) => {
                let domain = line.domain.as_deref().unwrap_or(&line.server);
                format!("sip:{}@{domain}", user.unwrap_or_default())
            }
            (None, user) => {
                let user = user.unwrap_or_else(|| written(line, &line.main_number));
                format!("sip:{user}@{}", host(us))
            }
        };
        // Whoever signs in is on both sides of it (RFC 3261, 10.2).
        let theirs = match kind {
            Kind::SignIn | Kind::SignOut => &ours,
            Kind::Question => &provider,
        };
        Dialog {
            call_id: self.call_id.clone(),
            ours: format!("<{ours}>;tag={}", self.name).into(),
            theirs: format!("<{theirs}>").into(),
            their_tag: None,
            answer_tag: None,
            target: provider.into(),
            routes: Vec::new(),
            cseq: self.cseq,
        }
    }

    /// The same request once more, with all that the provider wants to have signed.
    fn sign(
        &mut self,
        round: &mut Round,
        reply: &Response,
        cx: &mut Around<'_>,
    ) -> Result<(), NotSigned> {
        let uri = self.dialog(round.kind, round.us).target;
        let signer = self.signer.as_mut();
        let signer = signer.ok_or(NotSigned::Impossible("its password is missing"))?;
        let signatures = signer.sign(&mut round.signatures, reply, &uri, cx.random)?;
        round.sent = self.send(round.kind, round.us, round.path, &signatures, cx);
        Ok(())
    }

    /// Exactly where we have signed in, and for nothing else that is signed in there. Whether there
    /// is anything to wait for.
    pub fn sign_out(&mut self, cx: &mut Around<'_>) -> bool {
        self.next = None;
        let signed_in = self.signed_in.take().filter(|it| it.until > cx.now);
        let open = self.round.take().filter(|it| it.kind == Kind::SignIn);
        let open = open.map(|round| (round.us, round.at));
        let place = signed_in.map(|it| (it.us, it.at)).or(open);
        // Nothing with a signature leaves the networks of the line.
        let place = place.filter(|(_, at)| self.is_in_networks(*at));
        let Some((us, at)) = place.filter(|_| cx.settings.signs_in) else {
            return false;
        };
        let Some(path) = path_to(&self.line, at) else {
            return false;
        };
        self.round = Some(Round {
            kind: Kind::SignOut,
            asked: vec![at],
            at,
            is_inside: true,
            us,
            path,
            sent: self.send(Kind::SignOut, us, path, &[], cx),
            signatures: Asked::default(),
            was_too_short: false,
        });
        true
    }

    // What comes back.

    fn is_in_networks(&self, at: SocketAddr) -> bool {
        self.line.networks.iter().any(|net| net.contains(at.ip()))
    }

    /// A provider can have several machines, and another one of them can reply.
    fn is_reply(&self, round: &Round, path: Path, response: &Response) -> bool {
        let is_beside = || match (round.path, path) {
            (Path::Udp { socket: ours, .. }, Path::Udp { socket, remote }) => {
                round.is_inside && socket == ours && self.is_in_networks(remote)
            }
            _ => false,
        };
        round.sent.branch == response.branch
            && round.sent.method == response.method
            && (path.sender() == round.path.sender() || is_beside())
    }

    pub fn replied(&mut self, path: Path, response: &Response, cx: &mut Around<'_>) -> bool {
        let Some(round) = self.round.take() else {
            return false;
        };
        if !self.is_reply(&round, path, response) {
            self.round = Some(round);
            return false;
        }
        if response.code < 200 {
            self.round = Some(round);
            return true;
        }
        self.has_replied = true;
        self.silent = 0;
        let seen = seen_at(&response.headers);
        if seen != SeenAt::default() {
            self.seen_at = seen;
        }
        match round.kind {
            Kind::SignOut => self.signs_out(round, response, cx),
            Kind::Question => {
                cx.places.has_replied(cx.now, self.line.id, round.at);
                self.failed = 0;
                if self.wants_to_sign_in() {
                    let why = Some(self.why_it_only_asks());
                    self.becomes(TrunkState::SignInFailed, why, cx.now, cx.out);
                } else {
                    self.is_there(cx.now, cx.out);
                }
            }
            Kind::SignIn => {
                cx.places.has_replied(cx.now, self.line.id, round.at);
                self.sign_in_replied(round, response, cx);
            }
        }
        true
    }

    fn why_it_only_asks(&self) -> Box<str> {
        match self.signer {
            None => "its password is missing".into(),
            Some(_) => "this machine may be a copy".into(),
        }
    }

    /// Whatever the provider says, only a challenge makes a difference. It forgets us by itself.
    fn signs_out(&mut self, mut round: Round, response: &Response, cx: &mut Around<'_>) {
        let is_challenge = matches!(response.code, 401 | 407);
        if is_challenge && self.sign(&mut round, response, cx).is_ok() {
            self.round = Some(round);
        }
    }

    fn sign_in_replied(&mut self, mut round: Round, response: &Response, cx: &mut Around<'_>) {
        let code = response.code;
        match code {
            // Whoever can change what the name leads to would get something to try passwords on, or
            // could say that all is well.
            _ if !round.is_inside => {
                let why = "it replies from outside of its networks".into();
                self.becomes(TrunkState::SignInFailed, Some(why), cx.now, cx.out);
                self.waits(None, cx);
            }
            200..=299 => self.is_signed_in(&round, response, cx),
            401 | 407 => match self.sign(&mut round, response, cx) {
                Ok(()) => self.round = Some(round),
                Err(NotSigned::Impossible(why)) => self.refuses(why.into(), cx),
                Err(NotSigned::Refused) => self.refuses(refused_us(code), cx),
            },
            423 => {
                let wants = min_expires(&response.headers);
                let may_be = self.seconds + 1..=limits::LINE_SIGNS_IN_AT_MOST;
                match wants.filter(|it| may_be.contains(it) && !round.was_too_short) {
                    Some(seconds) => {
                        self.seconds = seconds;
                        // It is another request, so it begins without a signature.
                        round.was_too_short = true;
                        round.signatures = Asked::default();
                        round.sent = self.send(round.kind, round.us, round.path, &[], cx);
                        self.round = Some(round);
                    }
                    None => self.refuses("it said 423".into(), cx),
                }
            }
            480 | 500..=599 => {
                if self.ask_next(round.asked, cx) {
                    return;
                }
                // It has no time for us now, and what it has said before still holds.
                if self.signed_in.is_none_or(|it| it.until <= cx.now) {
                    let why = format!("it said {code}").into();
                    self.becomes(TrunkState::SignInFailed, Some(why), cx.now, cx.out);
                }
                self.waits(retry_after(&response.headers), cx);
            }
            _ => self.refuses(format!("it said {code}").into(), cx),
        }
    }

    fn is_signed_in(&mut self, round: &Round, response: &Response, cx: &mut Around<'_>) {
        let (now, us) = (cx.now, round.us);
        cx.places.takes_us(self.line.id, round.at);
        let ours = |us: SocketAddr| {
            let contact = contact(us);
            Address::read(&contact).and_then(|address| Uri::read(address.uri))
        };
        self.contacts.retain(|before| *before != us);
        self.contacts.push(us);
        if self.contacts.len() > OUR_CONTACTS {
            self.contacts.remove(0);
        }
        let said = ours(us).map(|contact| signed_in(&response.headers, &contact));
        let is_before = |other: &Uri| {
            let mut before = self.contacts.iter().filter_map(|us| ours(*us));
            before.any(|before| before.is_same_place(other))
        };
        self.is_elsewhere = said
            .iter()
            .flat_map(|said| &said.others)
            .any(|other| !is_before(other));
        let granted = said.and_then(|said| said.seconds).unwrap_or(self.seconds);
        let granted = match granted {
            0 => limits::LINE_SIGNS_IN_FOR,
            granted => granted,
        };
        if granted < SHORT
            && let Some(unsaid) = self.complaints.add(now)
        {
            let line = self.line.id;
            info!(unsaid, %line, seconds = granted, "a phone line is signed in for a very short time");
        }
        let granted = Duration::from_secs(granted.into());
        self.signed_in = Some(SignedIn {
            until: now.saturating_add(granted),
            us,
            at: round.at,
            keep_open: now.saturating_add(limits::LINE_KEPT_OPEN_EVERY),
        });
        let (soonest, latest) = limits::LINE_SIGNS_IN_AGAIN.into_inner();
        let after = (granted / 2).clamp(soonest, latest);
        // Our address can have changed while this was on its way.
        let has_moved = self::us(&self.line, cx.settings) != Some(us);
        let after = if has_moved { APART } else { after };
        self.next = Some(now.saturating_add(after));
        (self.failed, self.refused) = (0, 0);
        if self.calls.refused > 0 {
            self.calls = Calls::default();
        }
        self.is_there(now, cx.out);
    }

    /// It has said no, and would say it again.
    fn refuses(&mut self, why: Box<str>, cx: &mut Around<'_>) {
        self.becomes(TrunkState::SignInFailed, Some(why), cx.now, cx.out);
        let wait = nth(&limits::LINE_WAITS_AFTER_A_NO, self.refused);
        self.refused = self.refused.saturating_add(1);
        self.next = Some(cx.now.saturating_add(about(wait, cx.random)));
    }

    /// `at_least`: how many seconds the provider wants, if it says so.
    fn waits(&mut self, at_least: Option<u32>, cx: &mut Around<'_>) {
        let before = self.silent.saturating_add(self.failed);
        self.failed = self.failed.saturating_add(1);
        let wait = about(nth(&limits::LINE_WAITS_WHILE_SILENT, before), cx.random);
        let at_least = Duration::from_secs(at_least.unwrap_or_default().into());
        let wait = wait.max(at_least.min(limits::LINE_WAITS_AT_MOST));
        self.next = Some(cx.now.saturating_add(wait));
    }

    fn no_reply(&mut self, round: Round, cx: &mut Around<'_>) {
        if round.kind == Kind::SignOut {
            return;
        }
        cx.places.is_silent(cx.now, self.line.id, round.at);
        let asked = round.asked.len();
        if self.ask_next(round.asked, cx) {
            return;
        }
        let is_gone = self.silent > 0 || asked > 1 || !self.has_replied;
        if is_gone {
            let (state, why) = match self.line.lacks_password() {
                false => (TrunkState::NoReply, None),
                true => (TrunkState::SignInFailed, Some(self.why_it_only_asks())),
            };
            self.becomes(state, why, cx.now, cx.out);
        }
        let before = self.silent.saturating_add(self.failed);
        self.silent = self.silent.saturating_add(1);
        let wait = match round.kind {
            Kind::SignIn => about(nth(&limits::LINE_WAITS_WHILE_SILENT, before), cx.random),
            _ => limits::LINE_ASKED_EVERY.saturating_sub(limits::LINE_REPLIES_WITHIN),
        };
        self.next = Some(cx.now.saturating_add(wait));
    }

    fn becomes(&mut self, state: TrunkState, why: Option<Box<str>>, now: Duration, out: &mut Out) {
        let is_new = !self.is(state);
        if is_new {
            let trunk = self.line.id;
            self.state = Some((state, now));
            out.events.push(SignalEvent::Trunk { trunk, state });
        }
        if (is_new || self.why_failed != why)
            && let Some(unsaid) = self.complaints.add(now)
        {
            let line = self.line.id;
            let why = why.as_deref().unwrap_or("it does not say why");
            match state {
                TrunkState::Ready => info!(unsaid, %line, "a phone line is ready"),
                TrunkState::SignInFailed => {
                    warn!(unsaid, %line, "a phone line cannot sign in: {why}");
                }
                TrunkState::NoReply => {
                    warn!(unsaid, %line, "nobody replies on a phone line");
                }
                TrunkState::NoAddress => {
                    warn!(unsaid, %line, "it is not known where the server of a phone line is");
                }
            }
        }
        self.why_failed = why;
    }
}

fn refused_us(code: u16) -> Box<str> {
    format!("it said {code} to our name and password").into()
}

/// By which name, and whether it does so to get calls.
fn signs_in_as(line: &Trunk) -> Option<(&str, bool)> {
    let sign_in = line.sign_in.as_ref()?;
    Some((&sign_in.user, sign_in.register))
}

/// Our address, as the provider of this line knows it.
fn us(line: &Trunk, settings: &Settings) -> Option<SocketAddr> {
    let path = path_to(line, settings.office)?;
    Some(settings.us(reach(line), path))
}

/// The last one goes on.
fn nth(waits: &[Duration], n: usize) -> Duration {
    let last = waits.last().copied().unwrap_or_default();
    waits.get(n).copied().unwrap_or(last)
}

/// Up to a tenth longer or shorter, or all lines would come back at the same moment.
fn about(wait: Duration, random: &mut dyn Random) -> Duration {
    let mut some = [0; 2];
    random.fill(&mut some);
    let some = u32::from(u16::from_be_bytes(some));
    wait * 9 / 10 + wait / 5 * some / (1 << 16)
}
