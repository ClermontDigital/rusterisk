//! One leg: a call to a phone or a line or from one, from the first message to the last.
//!
//! What both sides agree on after the beginning is in `rounds`.
//!
//! The exchange knows a leg only while it is open. Once either side has ended it, it stays here for
//! a while and finishes by itself, because the last messages can get lost, too.

mod rounds;
mod signed;
mod transfer;

use std::time::Duration;

use sha2::{Digest, Sha256};
use types::{
    Caller, Cause, DeviceId, Gone, Lane, LegId, Presence, Random, RecordId, Refusal, Rejection,
    Sdp, Shown, SignalEvent, WayIn, limits,
};

use crate::{
    Out, Path,
    asking::Outside,
    caller,
    dialog::{Ack, Dialog, Us, branch, contact},
    leg::{rounds::Rounds, transfer::Transfers},
    lines::{Reach, signature::Signer},
    message::{ALLOW, ALLOW_PHONES, Draft, Method, Request, Response},
    pace::Pace,
    transaction::{GIVE_UP, InviteReceived, InviteSent, Key, RequestSent, Step},
    whose::Whose,
};

pub use self::{signed::SignedCall, transfer::Wish};

/// How many phones behind one address can answer the same call. All but the first are sent away.
const MOST_ANSWERS: usize = 4;
/// How many are kept for phones that say yes again. Nobody holds a call and goes on more often in
/// the time that a phone repeats it.
const MOST_ACKS: usize = 16;
/// How long the timers of a call rest that goes on after a step that broke. It may have been one of
/// them.
const REST: Duration = Duration::from_secs(1);

/// What a leg is given for one step.
pub struct Context<'a> {
    pub now: Duration,
    /// Our address, as the other end of this leg knows it.
    pub us: Us,
    pub random: &'a mut dyn Random,
    pub out: &'a mut Out,
}

#[derive(Debug, Clone)]
enum Invite {
    Received(InviteReceived),
    Sent(InviteSent),
}

/// How far the call has come. How far the messages about that are is in `Invite`, `Rounds` and
/// `Cancel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Nobody has said yes or no yet, whoever has called whom.
    Ringing,
    Talking,
    /// The exchange does not know the leg any more.
    Ended {
        /// Our `BYE` has to wait until the phone knows that the call was answered. RFC 3261 does
        /// not let us send it before the `ACK` is here.
        owes_bye: bool,
    },
}

/// Taking back a call that we have made. That has to wait for the first reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cancel {
    No,
    Wanted { reason: Option<&'static str> },
    Sent,
}

/// The connection of the other end is gone. It can come back by another one.
#[derive(Debug, Clone, Copy)]
struct CutOff {
    until: Duration,
    /// The time is over, and it has not come back.
    is_over: bool,
}

#[derive(Debug, Clone)]
pub struct Leg {
    pub id: LegId,
    /// The name of the whole call. A trunk is never told of it, so there it is missing.
    pub record: Option<RecordId>,
    /// Who is at the other end.
    pub peer: Caller,
    /// Where our requests go.
    pub path: Path,
    /// Where the last `INVITE` of the other end came from.
    pub invited_from: Path,
    pub reach: Reach,
    /// With whom it counts, if a phone calls for help.
    pub whose: Option<Whose>,
    /// What it has asked for, if no device counts that.
    pub asks: Pace,
    /// What its line signs with, as it was when the call began.
    pub signer: Option<Signer>,
    /// What the provider thinks of that. Whoever keeps the line takes it out.
    pub signed_call: Option<SignedCall>,
    /// Ours, and no other leg has it.
    pub tag: Box<str>,
    /// Of the last `INVITE` that came from the phone.
    pub key: Option<Key>,
    pub began: Duration,
    /// How many of its next steps break on purpose.
    #[cfg(any(test, feature = "faults"))]
    pub faults: usize,
    state: State,
    /// A step of it broke. The exchange has heard that it is gone, and it is here only to tell its
    /// phone.
    has_broken: bool,
    dialog: Dialog,
    /// The last one, whoever sent it. There is never a second one under way.
    invite: Invite,
    rounds: Rounds,
    cancel: Cancel,
    /// Whether the exchange has heard that something has come back.
    has_tried: bool,
    /// Whether the exchange has heard that it rings.
    has_rung: bool,
    /// The last sound that the exchange has heard of while it rang, as a digest.
    early: Option<[u8; 32]>,
    /// How many of those there were.
    sounds: usize,
    acks: Vec<Ack>,
    /// `BYE`, `CANCEL`, `OPTIONS` and `NOTIFY` that nobody has answered yet.
    requests: Vec<RequestSent>,
    transfers: Transfers,
    /// The exchange wants to know whether the phone is still there, and we have not asked it yet.
    must_ask: bool,
    /// When it wanted to know that the last time.
    pub asked_at: Duration,
    /// The last question went out before the call was answered, and so outside of it.
    is_asked_outside: bool,
    /// It has replied to a question of the same kind as the last one. Of a line, only a yes counts.
    has_replied: bool,
    /// Since the call began, the phone has left a question without a reply for several seconds, in
    /// the call or outside of it.
    was_away: bool,
    /// Since the call began, the phone has begun to count its registrations from the start.
    has_begun_anew: bool,
    cut_off: Option<CutOff>,
    branches: u32,
    /// After its end, a leg answers until then what the phone repeats. It stays for longer while
    /// something of ours has no reply yet.
    keep_until: Duration,
    rests_until: Duration,
}

/// The names of a leg that begins, and who is at the other end.
pub struct Party {
    pub id: LegId,
    pub record: RecordId,
    pub tag: Box<str>,
    pub peer: Caller,
    pub path: Path,
    pub reach: Reach,
}

/// A call that is about to be made.
pub struct NewCall<'a> {
    pub party: Party,
    pub call_id: Box<str>,
    pub target: Box<str>,
    /// `From` and `To` without tags.
    pub from: String,
    pub to: String,
    /// The headers that not everybody gets.
    pub more: Vec<(&'static str, String)>,
    pub sdp: &'a Sdp,
    /// What a line signs with.
    pub signer: Option<Signer>,
}

impl NewCall<'_> {
    const FIRST: u32 = 1;

    /// The `INVITE`, its branch, and what both ends know of each other from then on.
    fn write(&self, us: Us) -> (Vec<u8>, Box<str>, Dialog) {
        let dialog = Dialog {
            call_id: self.call_id.clone(),
            ours: format!("{};tag={}", self.from, self.party.tag).into(),
            theirs: self.to.as_str().into(),
            their_tag: None,
            answer_tag: None,
            target: self.target.clone(),
            routes: Vec::new(),
            cseq: Self::FIRST,
        };
        let branch: Box<str> = branch(&self.party.tag, 0).into();
        let mut draft = dialog
            .draft(&Method::Invite, &branch, Self::FIRST, us)
            .header("Contact", contact(us))
            .header("Allow", allow(self.party.id, &self.party.peer));
        for (name, value) in &self.more {
            draft = draft.header(name, value);
        }
        let request = named(draft, self.party.told()).finish(Some(self.sdp));
        (request, branch, dialog)
    }

    /// How long the `INVITE` becomes.
    pub fn bytes(&self, us: Us) -> usize {
        let (request, ..) = self.write(us);
        request.len()
    }
}

impl Party {
    /// The name of the call, if the other end may know it.
    fn told(&self) -> Option<RecordId> {
        match self.peer {
            Caller::Device(_) | Caller::Stranger(WayIn::LocalNetwork | WayIn::Tls(_)) => {
                Some(self.record)
            }
            Caller::Trunk(_) => None,
        }
    }
}

impl Leg {
    /// Nothing is sent before `trying` or `refuse`.
    pub fn received(now: Duration, party: Party, request: &Request, contact: &str) -> Self {
        let dialog = Dialog {
            call_id: request.call_id.clone(),
            ours: format!("{};tag={}", request.echo.to, party.tag).into(),
            theirs: request.from.clone(),
            their_tag: request.from_tag.clone(),
            answer_tag: None,
            target: contact.into(),
            routes: request.record_route.clone(),
            cseq: 0,
        };
        let invite = Invite::Received(InviteReceived::new(request));
        let key = Key::new(request, party.path);
        let mut leg = Self::new(now, party, dialog, invite);
        leg.key = Some(key);
        leg.rounds.they_begin(request);
        leg
    }

    pub fn call(call: NewCall<'_>, cx: &mut Context<'_>) -> Self {
        let (request, branch, dialog) = call.write(cx.us);
        let (party, first) = (call.party, NewCall::FIRST);
        let mut invite = InviteSent::new(cx.now, branch, first, cx.us, party.path, request, cx.out);
        if is_for_help_on_a_line(party.id, &party.peer) {
            invite = invite.often(cx.now);
        }
        let mut leg = Self::new(cx.now, party, dialog, Invite::Sent(invite));
        leg.signer = call.signer;
        leg
    }

    fn new(began: Duration, party: Party, dialog: Dialog, invite: Invite) -> Self {
        let record = party.told();
        let Party {
            id,
            tag,
            peer,
            path,
            reach,
            ..
        } = party;
        Self {
            id,
            record,
            peer,
            path,
            invited_from: path,
            reach,
            whose: None,
            asks: Pace::default(),
            signer: None,
            signed_call: None,
            tag,
            key: None,
            began,
            #[cfg(any(test, feature = "faults"))]
            faults: 0,
            state: State::Ringing,
            has_broken: false,
            dialog,
            invite,
            rounds: Rounds::default(),
            cancel: Cancel::No,
            has_tried: false,
            has_rung: false,
            early: None,
            sounds: 0,
            acks: Vec::new(),
            requests: Vec::new(),
            transfers: Transfers::default(),
            must_ask: false,
            asked_at: Duration::ZERO,
            is_asked_outside: false,
            has_replied: false,
            was_away: false,
            has_begun_anew: false,
            cut_off: None,
            branches: 0,
            keep_until: Duration::ZERO,
            rests_until: Duration::ZERO,
        }
    }

    /// Which of our phones it is, if it is one that has signed in.
    pub fn device(&self) -> Option<&DeviceId> {
        match &self.peer {
            Caller::Device(device) => Some(device),
            Caller::Stranger(WayIn::LocalNetwork | WayIn::Tls(_)) | Caller::Trunk(_) => None,
        }
    }

    /// Who reads our refusals.
    fn whom(&self) -> Whom {
        Whom::new(self.id.lane, &self.peer)
    }

    /// What the other end can ask of us.
    fn allow(&self) -> &'static str {
        allow(self.id, &self.peer)
    }

    /// The code for a request that comes too early or too late in this call.
    pub fn not_now(&self) -> u16 {
        match self.whom() {
            Whom::Provider => 491,
            Whom::Phone | Whom::ForHelp => 500,
        }
    }

    /// Whether the other end has begun it with this request, by whichever way that came (RFC 3261,
    /// 8.2.2.2).
    pub fn has_begun_with(&self, request: &Request) -> bool {
        matches!(&self.invite, Invite::Received(invite) if invite.cseq == request.cseq)
            && self.dialog.call_id == request.call_id
            && self.dialog.their_tag == request.from_tag
    }

    pub fn is_open(&self) -> bool {
        !matches!(self.state, State::Ended { .. })
    }

    /// Whether this is a call for help that is connected. As long as nobody hangs up, only the
    /// exchange ends it: what one end does not reply, or does not know any more, says nothing about
    /// whether they still hear each other.
    fn is_help_under_way(&self) -> bool {
        self.id.lane == Lane::Emergency && self.is_connected()
    }

    /// Whether it was answered, and neither side has hung up.
    pub fn is_connected(&self) -> bool {
        self.state == State::Talking
    }

    /// Whether the exchange has to hear of its end.
    pub fn is_known(&self) -> bool {
        self.is_open() && !self.has_broken
    }

    /// To go on with if the next step breaks.
    pub fn spare(&self, now: Duration) -> Self {
        Self {
            #[cfg(any(test, feature = "faults"))]
            faults: self.faults.saturating_sub(1),
            rests_until: now.saturating_add(REST),
            ..self.clone()
        }
    }

    /// To say goodbye with if the next step breaks. `None` if that is what this one is there for,
    /// or something that always breaks would never end.
    pub fn last(&self) -> Option<Self> {
        (!self.has_broken).then(|| Self {
            #[cfg(any(test, feature = "faults"))]
            faults: self.faults.saturating_sub(1),
            has_broken: true,
            ..self.clone()
        })
    }

    /// Whether anything is left to do or to wait for.
    pub fn is_over(&self, now: Duration) -> bool {
        !self.is_open() && self.next_repeat().is_none() && self.keep_until <= now
    }

    fn next_repeat(&self) -> Option<Duration> {
        let invite = match &self.invite {
            Invite::Received(invite) => invite.next_due(),
            Invite::Sent(invite) => invite.next_due(),
        };
        let requests = self.requests.iter().map(RequestSent::next_due);
        let transfer = self.transfers.next_due();
        let cut_off = self.cut_off.filter(|it| self.is_open() && !it.is_over);
        let cut_off = cut_off.map(|it| it.until);
        requests.chain(invite).chain(transfer).chain(cut_off).min()
    }

    pub fn next_due(&self) -> Option<Duration> {
        let next = self.next_repeat().or(self.forgotten_at())?;
        Some(next.max(self.rests_until))
    }

    /// Only after its end.
    pub fn forgotten_at(&self) -> Option<Duration> {
        (!self.is_open()).then_some(self.keep_until)
    }

    /// Whether everything is said: nothing of ours is without its reply or its `ACK`, and no late
    /// reply can come to an `INVITE` of ours. Only after its end.
    pub fn owes_nothing(&self) -> bool {
        self.next_repeat().is_none() && !self.is_unanswered()
    }

    /// How much memory it takes up, with its places in `Legs`.
    pub fn bytes(&self) -> usize {
        let invite = match &self.invite {
            Invite::Received(invite) => invite.bytes(),
            Invite::Sent(invite) => invite.bytes(),
        };
        let ack = |ack: &Ack| {
            size_of::<Ack>() + ack.message.len() + ack.tag.as_deref().map_or(0, str::len)
        };
        let acks: usize = self.acks.iter().map(ack).sum();
        let requests: usize = self.requests.iter().map(RequestSent::bytes).sum();
        let signer = self.signer.as_ref().map_or(0, Signer::bytes);
        let own = size_of::<Self>() + 2 * self.tag.len() + self.asks.bytes() + signer;
        let more = self.rounds.bytes() + self.transfers.bytes();
        own + self.dialog.bytes() + invite + more + acks + requests
    }

    /// Makes what is left after the end small enough to be kept. `false` if that cannot be done: the
    /// phone wrote so much into its messages that ours, which repeat some of it, are too long. Then
    /// it has got the last one once, and has to do with that.
    pub fn shrink(&mut self) -> bool {
        // An answer that comes again gets a BYE again, and that is enough to end it.
        while self.bytes() > limits::ENDED_BYTES && !self.acks.is_empty() {
            self.acks.remove(0);
        }
        self.forget_signed();
        if self.bytes() > limits::ENDED_BYTES {
            self.transfers.forget();
        }
        self.bytes() <= limits::ENDED_BYTES
    }

    // What the exchange wants.

    pub fn trying(&mut self, cx: &mut Context<'_>) {
        self.progress_with(100, None, None, cx);
    }

    pub fn progress(&mut self, early: Option<&Sdp>, cx: &mut Context<'_>) {
        if self.state == State::Ringing {
            let code = if early.is_some() { 183 } else { 180 };
            self.progress_with(code, early, None, cx);
        }
    }

    fn progress_with(
        &mut self,
        code: u16,
        sdp: Option<&Sdp>,
        shown: Option<&Shown>,
        cx: &mut Context<'_>,
    ) {
        let path = self.for_replies();
        if let Invite::Received(invite) = &mut self.invite
            && let Some(echo) = invite.echo()
        {
            let draft = named(echo.reply(code, &self.tag), self.record);
            if code == 100 {
                invite.progress(path, draft.finish(None), cx.out);
            } else {
                let draft = draft.header("Contact", contact(cx.us));
                let draft = shows(draft, shown, cx.us);
                invite.ring(cx.now, path, draft.finish(sdp), cx.out);
            }
        }
    }

    /// `shown`: what the phone is to show in place of what it has dialled.
    pub fn answer(&mut self, shown: Option<&Shown>, sdp: &Sdp, cx: &mut Context<'_>) {
        if self.state == State::Ringing {
            // Some phones look for it only here.
            if shown.is_some() {
                self.progress_with(180, None, shown, cx);
            }
            self.say_yes(shown, sdp, cx);
        }
    }

    fn say_yes(&mut self, shown: Option<&Shown>, sdp: &Sdp, cx: &mut Context<'_>) {
        let path = self.for_replies();
        if let Invite::Received(invite) = &mut self.invite
            && let Some(echo) = invite.echo()
        {
            let draft = named(echo.reply(200, &self.tag), self.record);
            let draft = draft
                .header("Contact", contact(cx.us))
                .header("Allow", allow(self.id, &self.peer));
            let draft = shows(draft, shown, cx.us);
            invite.accept(cx.now, path, draft.finish(Some(sdp)), cx.out);
            self.state = State::Talking;
        }
    }

    pub fn end(&mut self, why: Cause, cx: &mut Context<'_>) {
        let before = self.state;
        self.close(None, cx);
        match before {
            State::Ringing => match &self.invite {
                Invite::Received(_) => {
                    let code = code_for(why, self.whom());
                    self.say_no_with(code, self.reason(why), cx);
                }
                Invite::Sent(_) => self.take_back(why, cx),
            },
            State::Talking => self.end_talk(cx),
            State::Ended { .. } => {}
        }
    }

    fn end_talk(&mut self, cx: &mut Context<'_>) {
        match &mut self.invite {
            Invite::Received(invite) if invite.is_accepted() => {
                self.state = State::Ended { owes_bye: true };
                return;
            }
            Invite::Received(_) => self.say_no(487, cx),
            Invite::Sent(invite) => invite.finish(),
        }
        self.hang_up_after_news(cx);
    }

    /// Whether somebody calls for help, and we have not said yes yet.
    fn waits_for_help(&self) -> bool {
        let has_called = matches!(self.invite, Invite::Received(_));
        self.id.lane == Lane::Emergency && self.state == State::Ringing && has_called
    }

    /// Asks the phone whether it is still there. In a call that goes out once nothing else is under
    /// way, or it would overtake an `INVITE` that got lost, and the phone would refuse that one.
    /// Gives whether this is a new question. While one is out, that is enough.
    ///
    /// Before our yes, only somebody who calls for help is asked, and outside of the call. For the
    /// phone, a question can belong to the call only once a 180 or 183 of ours has arrived (RFC
    /// 3261, 12.1), and nobody tells us whether one has.
    pub fn ask(&mut self, now: Duration) -> bool {
        let mut methods = self.requests.iter().map(|sent| &sent.method);
        let is_asked = methods.any(|method| *method == Method::Options);
        let is_outside = self.waits_for_help();
        if is_asked || !(is_outside || self.is_connected()) {
            return false;
        }
        // Some phones reply to only one of the two kinds.
        self.has_replied &= is_outside == self.is_asked_outside;
        self.is_asked_outside = is_outside;
        self.must_ask = true;
        self.asked_at = now;
        true
    }

    /// The final reply to a call that came in, when it is not a yes.
    pub fn refuse(&mut self, code: u16, cx: &mut Context<'_>) {
        self.close(None, cx);
        self.say_no(code, cx);
    }

    fn say_no(&mut self, code: u16, cx: &mut Context<'_>) {
        self.say_no_with(code, None, cx);
    }

    fn say_no_with(&mut self, code: u16, reason: Option<&'static str>, cx: &mut Context<'_>) {
        let path = self.for_replies();
        if let Invite::Received(invite) = &mut self.invite
            && let Some(echo) = invite.echo()
        {
            let mut draft = named(echo.reply(code, &self.tag), self.record);
            if let Some(reason) = reason {
                draft = draft.header("X-Rusterisk-Why", reason);
            }
            invite.refuse(cx.now, path, draft.finish(None), cx.out);
        }
    }

    /// What an app or a page can say to a person that the code does not tell. A desk phone shows
    /// nothing of it.
    fn reason(&self, why: Cause) -> Option<&'static str> {
        let reason = match why {
            Cause::LimitReached => "limit",
            Cause::NotAllowed => "not_open",
            _ => return None,
        };
        matches!(self.path, Path::App { .. }).then_some(reason)
    }

    /// The connection of the other end has ended. `has_left`: it has said goodbye before, as a page
    /// does that is closed. Otherwise the call waits for it, because an app or a page whose network
    /// has changed comes back by another connection.
    ///
    /// Nobody waits for one that rings. The call goes on without it.
    pub fn connection_ended(&mut self, has_left: bool, cx: &mut Context<'_>) {
        self.cut_off = Some(CutOff {
            until: cx.now.saturating_add(limits::CUT_OFF_FOR),
            is_over: false,
        });
        let is_called = matches!(self.invite, Invite::Sent(_));
        if has_left {
            self.has_left(cx);
        } else if self.state == State::Ringing && is_called {
            let (leg, code, why) = (self.id, 0, Refusal::Unavailable);
            self.close(Some(SignalEvent::Refused { leg, code, why }), cx);
            // If it is back soon, it hears that it need not ring any more.
            self.take_back(Cause::Offline, cx);
        }
    }

    /// Nobody is left who could hear anything of this call. It ends as if the page had hung up,
    /// and nothing more goes out for it, also if it had ended before.
    fn has_left(&mut self, cx: &mut Context<'_>) {
        // Or a transfer that waits for its reply would get one now.
        self.transfers = Transfers::default();
        self.gone(Gone::HungUp, cx);
        self.state = State::Ended { owes_bye: false };
        match &mut self.invite {
            Invite::Received(invite) => invite.finish(),
            Invite::Sent(invite) => invite.finish(),
        }
        self.requests.clear();
    }

    /// A caller who is still cut off after that time does not wait any more, unless the call is
    /// one for help. Whoever talks may still be heard: that is for the exchange to say, and it asks.
    fn is_cut_off_for_long(&mut self, cx: &mut Context<'_>) {
        let Some(cut_off) = self.cut_off.as_mut().filter(|it| it.until <= cx.now) else {
            return;
        };
        if std::mem::replace(&mut cut_off.is_over, true) {
            return;
        }
        // One who calls for help may be unable to come back, and is not given up for that.
        if self.state == State::Ringing && self.id.lane == Lane::Ordinary {
            self.give_up_waiting(cx);
        }
        // A question that was on its way when the connection ended has its answer now.
        let before = self.requests.len();
        self.requests.retain(|sent| sent.method != Method::Options);
        if self.requests.len() < before {
            self.asked(Presence::Gone, cx);
        }
    }

    /// The phone has no right to go on, and the exchange has to know.
    pub fn sign_out(&mut self, cx: &mut Context<'_>) {
        self.end_by_ourselves(Gone::Lost, Cause::DeviceRemoved, cx);
    }

    fn end_by_ourselves(&mut self, gone: Gone, why: Cause, cx: &mut Context<'_>) {
        if self.is_open() {
            let leg = self.id;
            cx.out.events.push(SignalEvent::Gone { leg, why: gone });
            self.end(why, cx);
        }
    }

    /// From now on the leg finishes by itself. The exchange hears of the end once at most.
    fn close(&mut self, event: Option<SignalEvent>, cx: &mut Context<'_>) {
        if self.is_open() {
            self.state = State::Ended { owes_bye: false };
            cx.out.events.extend(event);
            self.rounds.forget_waiting();
            self.must_ask = false;
            self.requests.retain(|sent| sent.method != Method::Options);
            // As RFC 3261 wants it in section 15.1.2.
            self.answer_refer(487, cx);
            self.keep_until = cx.now.saturating_add(limits::ENDED_TIME);
        }
    }

    fn gone(&mut self, why: Gone, cx: &mut Context<'_>) {
        let leg = self.id;
        self.close(Some(SignalEvent::Gone { leg, why }), cx);
    }

    fn hang_up(&mut self, cx: &mut Context<'_>) {
        self.dialog.cseq = self.dialog.cseq.saturating_add(1);
        let dialog = self.dialog.clone();
        self.send_bye(&dialog, cx);
    }

    fn send_bye(&mut self, dialog: &Dialog, cx: &mut Context<'_>) {
        let branch = self.next_branch();
        let draft = dialog.draft(&Method::Bye, &branch, dialog.cseq, cx.us);
        self.send(branch, Method::Bye, draft, cx);
    }

    fn send(&mut self, branch: Box<str>, method: Method, draft: Draft, cx: &mut Context<'_>) {
        let bytes = draft.finish(None);
        let is_urgent = method == Method::Options && self.id.lane == Lane::Emergency;
        let request = RequestSent::new(cx.now, branch, method, self.path, bytes, cx.out);
        self.requests.push(match is_urgent {
            true => request.within(limits::EMERGENCY_REPLY_WITHIN),
            false => request,
        });
    }

    fn next_branch(&mut self) -> Box<str> {
        self.branches = self.branches.saturating_add(1);
        branch(&self.tag, self.branches).into()
    }

    /// Ends a call that we have made and that nobody has answered.
    fn take_back(&mut self, why: Cause, cx: &mut Context<'_>) {
        // With this, phones do not list the call as missed.
        let elsewhere = "SIP;cause=200;text=\"Call completed elsewhere\"";
        let reason = (why == Cause::AnsweredElsewhere).then_some(elsewhere);
        self.cancel = Cancel::Wanted { reason };
        // Another call for help may go out on this line now, and must not meet this one there. The
        // line still gets a `CANCEL` or a `BYE` if it replies after all.
        if is_for_help_on_a_line(self.id, &self.peer)
            && let Invite::Sent(invite) = &mut self.invite
        {
            invite.stop();
        }
        self.send_cancel(cx);
    }

    /// Does nothing before the first reply, because RFC 3261 does not let us cancel earlier.
    ///
    /// Until then the `INVITE` to a phone goes on being repeated, although nobody wants the call.
    /// The phone may be ringing, and only its reply was lost. It does not repeat that by itself,
    /// but it replies to every repeated `INVITE`, and then we can tell it to stop.
    ///
    /// After the `CANCEL` no `INVITE` goes out again, or a phone that has forgotten the call would
    /// ring anew.
    fn send_cancel(&mut self, cx: &mut Context<'_>) {
        let Cancel::Wanted { reason } = self.cancel else {
            return;
        };
        let Invite::Sent(invite) = &mut self.invite else {
            return;
        };
        if invite.is_calling() {
            return;
        }
        invite.rings();
        let branch = invite.branch.clone();
        let draft = self
            .dialog
            .draft(&Method::Cancel, &branch, invite.cseq, invite.us);
        let draft = match reason {
            Some(reason) => draft.header("Reason", reason),
            None => draft,
        };
        self.cancel = Cancel::Sent;
        self.send(branch, Method::Cancel, draft, cx);
    }

    // What the phone wants.

    /// Whether a request with our tag really belongs to this call.
    pub fn is_theirs(&self, request: &Request) -> bool {
        let is_known = self.dialog.their_tag == request.from_tag;
        // Before the answer has arrived, we cannot know the tag.
        self.dialog.call_id == request.call_id && (is_known || self.is_unanswered())
    }

    /// The same for what a request in another call says about this one.
    pub fn is_named(&self, call_id: &str, their_tag: &str) -> bool {
        *self.dialog.call_id == *call_id && self.dialog.their_tag.as_deref() == Some(their_tag)
    }

    /// Whether we have called, and the phone has not said yes or no yet. It may still do that after
    /// the end.
    fn is_unanswered(&self) -> bool {
        self.state != State::Talking
            && matches!(&self.invite, Invite::Sent(invite) if !invite.is_done())
    }

    /// The device has signed in there. If its phone was here until now, what is under way follows
    /// it. Otherwise that is another phone with the same name.
    pub fn phone_is_at(&mut self, path: Path, was_at: Option<Path>, anew: bool) {
        let is_here = |place: Path| place.sender() == self.path.sender();
        if is_here(path) || was_at.is_some_and(is_here) {
            self.is_at(path);
            self.has_begun_anew |= anew;
        }
    }

    /// The phone there has not replied to the usual question for a while.
    pub fn phone_is_late(&mut self, path: Path) {
        self.was_away |= self.path.sender() == path.sender();
    }

    /// Our requests go to where the last one of a phone came from, because its router can change
    /// the port at any time. On a line they go on to where the call went: a provider can have
    /// several machines, and not every one that sends us something also takes something from us.
    fn heard_from(&mut self, path: Path) {
        if !self.path.is_of_a_line() {
            self.is_at(path);
        }
    }

    /// Whether its other end has lost its connection, and has not come back.
    pub fn is_cut_off(&self) -> bool {
        self.cut_off.is_some()
    }

    fn is_at(&mut self, path: Path) {
        self.path = path;
        self.cut_off = None;
    }

    /// Where our replies to the last `INVITE` of the other end go. A phone may have moved since.
    fn for_replies(&self) -> Path {
        match self.path.is_of_a_line() {
            true => self.invited_from,
            false => self.path,
        }
    }

    pub fn came_again(&mut self, path: Path, cx: &mut Context<'_>) {
        self.heard_from(path);
        self.invited_from = path;
        if let Invite::Received(invite) = &self.invite {
            invite.came_again(path, cx.out);
        }
    }

    /// The caller gives up. After an answer this changes nothing.
    pub fn cancelled(&mut self, path: Path, request: &Request, cx: &mut Context<'_>) {
        self.reply(200, path, request, cx);
        self.give_up_waiting(cx);
    }

    fn give_up_waiting(&mut self, cx: &mut Context<'_>) {
        if !matches!(&self.invite, Invite::Received(invite) if invite.is_waiting()) {
            return;
        }
        match self.rounds.now {
            None => self.gone(Gone::Cancelled, cx),
            Some(id) => self.rejected(id, Rejection::NoReply, cx),
        }
        self.say_no(487, cx);
    }

    /// The `ACK` of a refusal. It has the branch of its `INVITE`.
    pub fn refusal_arrived(&mut self) {
        if let Invite::Received(invite) = &mut self.invite
            && invite.is_refused()
        {
            invite.finish();
        }
    }

    /// An `ACK` that names the call.
    pub fn answer_arrived(&mut self, path: Path, request: &Request, cx: &mut Context<'_>) {
        self.heard_from(path);
        match &self.invite {
            Invite::Received(invite) if invite.cseq == request.cseq => {
                if invite.is_accepted() {
                    self.confirmed(request.content.sdp(), cx);
                } else {
                    self.refusal_arrived();
                }
            }
            Invite::Received(_) | Invite::Sent(_) => {}
        }
    }

    /// Whoever goes on with the call knows our last answer. Then only the `ACK` was lost. `false` if
    /// that would have had something in it that we need.
    pub fn knows_our_answer(&mut self, cx: &mut Context<'_>) -> bool {
        if matches!(&self.invite, Invite::Received(invite) if invite.is_accepted()) {
            if self.rounds.wants_answer().is_some() {
                return false;
            }
            self.confirmed(None, cx);
        }
        true
    }

    /// The phone knows our answer. If we made the offer, it says here what it answers.
    fn confirmed(&mut self, answer: Option<Sdp>, cx: &mut Context<'_>) {
        if let Invite::Received(invite) = &mut self.invite {
            invite.finish();
        }
        let is_first = self.rounds.now.is_none();
        match self.state {
            State::Talking if is_first => {
                let leg = self.id;
                cx.out.events.push(SignalEvent::Confirmed { leg });
            }
            State::Ended { owes_bye: true } => self.hang_up(cx),
            _ => {}
        }
        if let Some(id) = self.rounds.wants_answer() {
            self.agreed(id, answer, cx);
        }
    }

    /// Any request within the call but `ACK` and `CANCEL`.
    pub fn request(&mut self, path: Path, request: &Request, cx: &mut Context<'_>) {
        self.heard_from(path);
        match request.method {
            Method::Bye => {
                self.reply(200, path, request, cx);
                self.phone_hung_up(cx);
            }
            Method::Options => self.reply(200, path, request, cx),
            Method::Invite => self.offered(path, request, cx),
            // Whoever can transfer this call has not come here.
            Method::Refer if !self.path.is_of_a_line() => self.reply(403, path, request, cx),
            _ => self.reply(405, path, request, cx),
        }
    }

    fn phone_hung_up(&mut self, cx: &mut Context<'_>) {
        let is_unanswered = self.is_unanswered();
        if self.state == State::Ringing {
            self.give_up_waiting(cx);
        }
        self.gone(Gone::HungUp, cx);
        // It may still wait for our yes, and gets that until it says that it has it. Then no BYE
        // has to follow.
        self.state = State::Ended { owes_bye: false };
        match &mut self.invite {
            Invite::Received(invite) if invite.is_waiting() => self.say_no(487, cx),
            Invite::Sent(invite) if !is_unanswered => invite.finish(),
            Invite::Received(_) | Invite::Sent(_) => {}
        }
        // Both sides have hung up at once, and ours has nothing more to say.
        self.requests.retain(|sent| sent.method != Method::Bye);
        self.forget_news();
        if is_unanswered && self.cancel == Cancel::No {
            self.take_back(Cause::HungUp, cx);
        }
    }

    /// A reply of which nothing is kept. When the request comes again, it gets the same one.
    fn reply(&self, code: u16, path: Path, request: &Request, cx: &mut Context<'_>) {
        let draft = request.echo.reply(code, &self.tag);
        let draft = draft.header("Allow", self.allow());
        cx.out.packets.push((path, draft.finish(None)));
    }

    pub fn response(&mut self, response: &Response, cx: &mut Context<'_>) {
        if response.method != Method::Invite {
            self.reacted(response, cx);
            return;
        }
        if response.call_id != self.dialog.call_id {
            return;
        }
        let is_last = matches!(&self.invite, Invite::Sent(invite) if invite.is_for(response));
        if is_last {
            self.tried(cx);
            self.look_at_signature(response.code);
        }
        match response.code {
            ..200 if is_last => self.rings(response, cx),
            200..300 => self.answered(response, is_last, cx),
            300.. => self.refused(response, is_last, cx),
            ..200 => {}
        }
    }

    /// The reply to a request of ours that is not an `INVITE`. The branch says which one it is about
    /// (RFC 3261, 17.1.3). A question outside of the call has another `Call-ID`.
    fn reacted(&mut self, response: &Response, cx: &mut Context<'_>) {
        let mut sent = self.requests.iter();
        let Some(n) = sent.position(|sent| response.code >= 200 && sent.is_for(response)) else {
            return;
        };
        let sent = self.requests.remove(n);
        // If it goes out again, this reply says nothing yet.
        let sent = self.sign_request(sent, response, cx);
        match sent.map(|sent| sent.method) {
            Some(Method::Options) => {
                let phone = self.presence(response.code);
                self.asked(phone, cx);
            }
            Some(Method::Notify) => self.news_is_over(cx),
            _ => {}
        }
    }

    /// Something has come back, whatever it means. Of our first `INVITE`, the exchange wants to
    /// know.
    fn tried(&mut self, cx: &mut Context<'_>) {
        let is_calling = matches!(&self.invite, Invite::Sent(invite) if invite.is_calling());
        if is_calling && self.state == State::Ringing && !self.has_tried {
            self.has_tried = true;
            let leg = self.id;
            cx.out.events.push(SignalEvent::Trying { leg });
        }
    }

    /// What a reply to our question says. Of a phone, whatever it replies is a sign of life. At a
    /// provider, a machine in front of the others can say no for ever and know nothing of the call.
    fn presence(&mut self, code: u16) -> Presence {
        let is_a_yes = (200..300).contains(&code);
        let counts = is_a_yes || !matches!(self.peer, Caller::Trunk(_));
        self.has_replied |= counts;
        if self.is_forgotten(code) {
            Presence::Gone
        } else if counts {
            Presence::Replied
        } else {
            Presence::Mute
        }
    }

    /// Whether the phone does not know this call any more, by its reply to our question.
    ///
    /// 481 alone does not say so. Some phones reply that to every `OPTIONS` during a call, and one
    /// that is on hold must not end because of that. Nor does it say more if the phone has a new
    /// name for its registrations, because it may take one each time. So it also has to have been
    /// away, as it is while it starts.
    ///
    /// The price is on purpose: a phone that was switched off for a moment, and that names its
    /// registrations as before, keeps its dead call until the longest time for a call is over.
    ///
    /// Of somebody without a sign-in nobody can see whether they have begun anew, so there 481 is
    /// enough, and so it is for a line in a call for help. It ends no call by itself.
    ///
    /// Before our yes the phone may not know the call yet, and the question names none. So there it
    /// has to have been away as well.
    fn is_forgotten(&self, code: u16) -> bool {
        let is_enough = match &self.peer {
            Caller::Stranger(WayIn::LocalNetwork | WayIn::Tls(_)) => {
                self.was_away || !self.is_asked_outside
            }
            Caller::Trunk(_) => self.id.lane == Lane::Emergency,
            Caller::Device(_) => self.has_begun_anew && self.was_away,
        };
        code == 481 && is_enough
    }

    /// What it means that the phone has not replied to our question.
    ///
    /// Only one that is known to reply can be gone, because that ends an ordinary call. Somebody
    /// may be at any other, and not speak.
    fn without_reply(&self, outside: Outside) -> Presence {
        match outside {
            _ if self.is_cut_off() => Presence::Gone,
            Outside::There => Presence::Outside,
            Outside::Unknown if !self.has_replied => Presence::Mute,
            Outside::Silent | Outside::Unknown => Presence::Gone,
        }
    }

    fn asked(&mut self, phone: Presence, cx: &mut Context<'_>) {
        if self.is_open() {
            let leg = self.id;
            cx.out.events.push(SignalEvent::Asked { leg, phone });
        }
    }

    /// Whether the call goes out again to someone who has said only 100. On a connection nothing
    /// gets lost, nobody knows what a provider makes of it, and an offer during a call has a time
    /// of its own. A call for help is worth the risk.
    fn is_worth_repeating(&self) -> bool {
        let is_worth_it = self.device().is_some() || is_for_help_on_a_line(self.id, &self.peer);
        is_worth_it && self.state == State::Ringing && matches!(self.path, Path::Udp { .. })
    }

    fn rings(&mut self, response: &Response, cx: &mut Context<'_>) {
        let is_worth_repeating = self.is_worth_repeating();
        let Invite::Sent(invite) = &mut self.invite else {
            return;
        };
        if invite.is_done() {
            return;
        }
        if response.code == 100 && is_worth_repeating {
            invite.trying(cx.now);
        } else if response.code == 100 && self.signer.is_some() {
            invite.has_arrived();
        } else {
            invite.rings();
        }
        self.send_cancel(cx);
        if self.state == State::Ringing && response.code > 100 {
            self.has_said_that_it_rings(response.code, response.content.sdp(), cx);
        }
    }

    /// It can say so as often as it likes. The exchange hears of the first time, and of each new
    /// sound, but not without end: two in turn are new each time. After a sound it also hears of a
    /// 180 that has none, because then the phone that calls may have to make the tone itself
    /// (RFC 3960, 3.2).
    fn has_said_that_it_rings(&mut self, code: u16, early: Option<Sdp>, cx: &mut Context<'_>) {
        let digest = |sdp: &Sdp| -> [u8; 32] { Sha256::digest(sdp.as_str()).into() };
        let sound = early.as_ref().map(digest);
        let is_new = sound.is_some() && sound != self.early;
        let has_room = self.sounds < limits::SOUNDS_BEFORE_ANSWER;
        let only_rings = code == 180 && sound.is_none() && self.early.is_some();
        if self.has_rung && !(is_new && has_room) && !only_rings {
            return;
        }
        self.has_rung = true;
        self.sounds = self.sounds.saturating_add(sound.is_some().into());
        self.early = sound;
        let leg = self.id;
        cx.out.events.push(SignalEvent::Rings { leg, early });
    }

    fn answered(&mut self, response: &Response, is_last: bool, cx: &mut Context<'_>) {
        let acks = self.acks.iter().filter(|ack| ack.cseq == response.cseq);
        if let Some(ack) = acks.clone().find(|ack| ack.tag == response.to_tag) {
            cx.out.packets.push((self.path, ack.message.to_vec()));
            return;
        }
        let answers = acks.count();
        if answers >= MOST_ANSWERS {
            return;
        }
        if !is_last {
            if matches!(&self.invite, Invite::Sent(invite) if invite.was_for(response)) {
                self.answered_unsigned(response, cx);
            }
            return;
        }
        if let Some(id) = self.rounds.now {
            self.round_answered(id, response, cx);
            return;
        }
        let mut dialog = self.dialog.answered_by(response);
        self.confirm(&dialog, response, cx);
        if answers == 0 {
            self.dialog = dialog;
            if self.is_open() {
                self.state = State::Talking;
                let (leg, sdp) = (self.id, response.content.sdp());
                cx.out.events.push(SignalEvent::Answered { leg, sdp });
            } else {
                self.hang_up(cx);
            }
        } else {
            dialog.cseq = dialog.cseq.saturating_add(1);
            self.send_bye(&dialog, cx);
        }
    }

    /// Our `ACK` for a 200.
    fn confirm(&mut self, dialog: &Dialog, response: &Response, cx: &mut Context<'_>) {
        if let Invite::Sent(invite) = &mut self.invite {
            invite.finish();
        }
        self.acknowledge(dialog, response, cx);
    }

    fn acknowledge(&mut self, dialog: &Dialog, response: &Response, cx: &mut Context<'_>) {
        let branch = self.next_branch();
        let ack = dialog.draft(&Method::Ack, &branch, response.cseq, cx.us);
        let is_last = matches!(&self.invite, Invite::Sent(it) if it.cseq == response.cseq);
        let ack = match is_last {
            true => self.with_signatures(ack),
            false => ack,
        };
        let ack = ack.finish(None);
        self.acks.retain(|ack| cx.now < ack.until);
        if self.acks.len() >= MOST_ACKS {
            self.acks.remove(0);
        }
        self.acks.push(Ack {
            until: cx.now.saturating_add(GIVE_UP),
            cseq: response.cseq,
            tag: response.to_tag.clone(),
            message: ack.as_slice().into(),
        });
        cx.out.packets.push((self.path, ack));
    }

    fn refused(&mut self, response: &Response, is_last: bool, cx: &mut Context<'_>) {
        // After a yes, a phone cannot say no.
        let was_answered = self.acks.iter().any(|ack| ack.cseq == response.cseq);
        if was_answered || response.cseq > self.dialog.cseq {
            return;
        }
        // It repeats its no until it gets this, also when we are at another round already.
        let us = match &self.invite {
            Invite::Sent(invite) if is_last || invite.was_for(response) => invite.us,
            Invite::Sent(_) | Invite::Received(_) => cx.us,
        };
        let ack = |dialog: &Dialog| dialog.draft(&Method::Ack, &response.branch, response.cseq, us);
        let ack = match self.dialog.their_tag {
            Some(_) => ack(&self.dialog),
            None => ack(&self.dialog.with_tag_of(response)),
        };
        let ack = match is_last {
            true => self.with_signatures(ack),
            false => ack,
        };
        cx.out.packets.push((self.path, ack.finish(None)));
        let is_done = matches!(&self.invite, Invite::Sent(invite) if invite.is_done());
        if !is_last || is_done || self.sign_invite(response, cx) {
            return;
        }
        if let Invite::Sent(invite) = &mut self.invite {
            invite.finish();
        }
        let (leg, code) = (self.id, response.code);
        match self.rounds.now {
            None => {
                let why = refusal(code);
                self.close(Some(SignalEvent::Refused { leg, code, why }), cx);
            }
            Some(id) => self.round_refused(id, code, cx),
        }
    }

    /// The time that `next_due` gave has come. `outside`: what the phone has said outside of this
    /// call since it was asked.
    pub fn due(&mut self, outside: Outside, cx: &mut Context<'_>) {
        let for_replies = self.for_replies();
        match &mut self.invite {
            Invite::Received(invite) => {
                let was_accepted = invite.is_accepted();
                let is_over = invite.step(cx.now, for_replies, cx.out) == Step::GiveUp;
                // If the phone has hung up all the same, there is nothing more to say.
                let has_hung_up = self.state == State::Ended { owes_bye: false };
                if is_over && was_accepted && !has_hung_up {
                    self.never_confirmed(cx);
                }
            }
            Invite::Sent(invite) => {
                let was_silent = invite.is_calling();
                if invite.step(cx.now, self.path, cx.out) == Step::GiveUp {
                    self.nobody_answered(was_silent, cx);
                }
            }
        }
        let path = self.path;
        let (mut is_late, mut is_silent, mut has_no_news) = (false, false, false);
        self.requests.retain_mut(|sent| {
            let is_over = sent.step(cx.now, path, cx.out) == Step::GiveUp;
            let is_question = sent.method == Method::Options;
            is_late |= is_question && sent.is_late();
            is_silent |= is_question && is_over;
            has_no_news |= sent.method == Method::Notify && is_over;
            !is_over
        });
        if has_no_news {
            self.news_is_over(cx);
        }
        self.refer_is_due(cx);
        self.is_cut_off_for_long(cx);
        self.was_away |= is_late;
        if is_silent && self.cut_off.is_some_and(|it| !it.is_over) {
            // It has not heard the question. If it comes back in time, it is asked again.
            self.must_ask = true;
        } else if is_silent {
            let phone = self.without_reply(outside);
            self.asked(phone, cx);
        }
    }

    /// The phone never said that it knows of the answer.
    fn never_confirmed(&mut self, cx: &mut Context<'_>) {
        if !self.is_help_under_way() {
            self.gone(Gone::Lost, cx);
            self.hang_up(cx);
        } else if let Some(id) = self.rounds.wants_answer() {
            self.rejected(id, Rejection::NoReply, cx);
        }
    }

    fn nobody_answered(&mut self, was_silent: bool, cx: &mut Context<'_>) {
        let Some(id) = self.rounds.now else {
            let (leg, code, why) = (self.id, 0, Refusal::NoReply);
            self.close(Some(SignalEvent::Refused { leg, code, why }), cx);
            // Its reply may be on its way.
            if self.cancel == Cancel::No {
                self.cancel = Cancel::Wanted { reason: None };
            }
            return;
        };
        self.all_rejected(id, Rejection::NoReply, cx);
        if !was_silent {
            self.cancel = Cancel::Wanted { reason: None };
            self.send_cancel(cx);
        }
    }
}

/// Only a phone can transfer a call, and none to emergency services.
fn allow(id: LegId, peer: &Caller) -> &'static str {
    match (id.lane, peer) {
        (Lane::Ordinary, Caller::Device(_)) => ALLOW_PHONES,
        _ => ALLOW,
    }
}

/// Such an `INVITE` goes out more often than others, and never after its end.
fn is_for_help_on_a_line(id: LegId, peer: &Caller) -> bool {
    id.lane == Lane::Emergency && matches!(peer, Caller::Trunk(_))
}

/// With the name of the call, so that a phone can say which one it means.
fn named(draft: Draft, record: Option<RecordId>) -> Draft {
    match record {
        Some(record) => draft.header("X-Rusterisk-Call", record),
        None => draft,
    }
}

/// With what a phone is to show in place of what it has dialled. Which of the two headers it reads
/// depends on who has made it.
fn shows(draft: Draft, shown: Option<&Shown>, us: Us) -> Draft {
    let Some(shown) = shown else {
        return draft;
    };
    let who = caller(shown, &us.host());
    let more = "party=called;id-type=subscriber;privacy=off;screen=yes";
    draft
        .header("P-Asserted-Identity", &who)
        .header("Remote-Party-ID", format_args!("{who};{more}"))
}

/// Who reads a refusal of ours, because each of them does something else with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whom {
    Phone,
    /// A phone that calls for help.
    ForHelp,
    /// Whoever sends us calls on a line.
    Provider,
}

impl Whom {
    pub fn new(lane: Lane, peer: &Caller) -> Self {
        match (peer, lane) {
            (Caller::Trunk(_), _) => Self::Provider,
            (_, Lane::Emergency) => Self::ForHelp,
            (_, Lane::Ordinary) => Self::Phone,
        }
    }
}

/// What a caller is told whom nobody has answered.
///
/// Whoever calls for help always gets 503, and can try another way then. Other codes say that it is
/// no use, or when to try again, and a phone may hold back the next call for help until then.
///
/// A provider never gets a code from 500 on. It may take that for a line that does not work, and
/// send no call for a while. What is our own fault is for whoever calls like an office in which
/// everybody talks.
pub fn code_for(why: Cause, whom: Whom) -> u16 {
    if whom == Whom::ForHelp {
        return 503;
    }
    let is_provider = whom == Whom::Provider;
    match why {
        Cause::NotFound => 404,
        Cause::Busy => 486,
        Cause::NoCodec => 488,
        Cause::NotAllowed | Cause::DeviceRemoved if is_provider => 480,
        Cause::NotAllowed | Cause::DeviceRemoved => 403,
        Cause::Full
        | Cause::DeviceFull
        | Cause::NoTrunk
        | Cause::LimitReached
        | Cause::MadeRoom
        | Cause::Broken
            if is_provider =>
        {
            486
        }
        Cause::Full
        | Cause::DeviceFull
        | Cause::NoTrunk
        | Cause::LimitReached
        | Cause::MadeRoom => 503,
        Cause::Broken => 500,
        Cause::HungUp
        | Cause::NoAnswer
        | Cause::Offline
        | Cause::AnsweredElsewhere
        | Cause::TooLong => 480,
    }
}

/// What a phone means that does not take a call. Sending the caller somewhere else counts as no.
fn refusal(code: u16) -> Refusal {
    match code {
        486 | 600 => Refusal::Busy,
        300..=399 | 603 => Refusal::Declined,
        404 | 410 | 484 | 604 => Refusal::NotFound,
        401 | 403 | 407 => Refusal::NotAllowed,
        415 | 488 | 606 => Refusal::NoCodec,
        503 => Refusal::Full,
        _ => Refusal::Unavailable,
    }
}
