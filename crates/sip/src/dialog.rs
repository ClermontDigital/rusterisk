//! One leg: a call to a phone or from one, from the first message to the last.
//!
//! The exchange knows a leg only while it is open. Once either side has ended it, it stays here for
//! a while and finishes by itself, because the last messages can get lost, too.

use std::{net::SocketAddr, time::Duration};

use types::{Cause, DeviceId, Gone, LegId, Refusal, Sdp, SignalEvent, limits};

use crate::{
    Out, Path,
    message::{ALLOW, Content, Draft, Method, Request, Response},
    transaction::{InviteReceived, InviteSent, Key, RequestSent, Step},
};

/// How many phones behind one address can answer the same call. All but the first are sent away.
const MOST_ANSWERS: usize = 4;
/// How long a phone rings at most when it cannot be told to stop, because every message to it gets
/// lost. A little longer than the exchange lets it ring. Not for calls to the outside: someone there
/// can take longer to answer.
const RINGS_AT_MOST: Duration = Duration::from_secs(45);

/// What a leg is given for one step.
pub struct Context<'a> {
    pub now: Duration,
    pub office: SocketAddr,
    pub out: &'a mut Out,
}

/// How we write to the other end of a call.
#[derive(Debug, Clone)]
struct Dialog {
    call_id: Box<str>,
    /// Our `From`, with our tag.
    ours: Box<str>,
    /// Our `To`, which has their tag in it if they called us.
    theirs: Box<str>,
    their_tag: Option<Box<str>>,
    /// The tag of who answered, if we called them.
    answer_tag: Option<Box<str>>,
    /// Whom our requests name. They are sent to where the phone has signed in all the same.
    target: Box<str>,
    routes: Vec<Box<str>>,
    /// The number of our last request.
    cseq: u32,
}

/// Our `ACK` for a 200. It goes out again when the 200 does.
#[derive(Debug)]
struct Ack {
    /// Who sent the 200.
    tag: Option<Box<str>>,
    message: Box<[u8]>,
}

impl Dialog {
    fn bytes(&self) -> usize {
        let tags = [&self.their_tag, &self.answer_tag].into_iter().flatten();
        let texts = [&self.call_id, &self.ours, &self.theirs, &self.target];
        let texts = texts.into_iter().chain(tags).map(|text| text.len());
        let routes = self.routes.iter();
        let routes = routes.map(|route| size_of::<Box<str>>() + route.len());
        texts.chain(routes).sum()
    }

    fn draft(&self, method: &Method, branch: &str, cseq: u32, office: SocketAddr) -> Draft {
        let via = format_args!("SIP/2.0/UDP {office};rport;branch={branch}");
        let mut draft = Draft::request(method, &self.target).header("Via", via);
        for route in &self.routes {
            draft = draft.header("Route", route);
        }
        let to = match &self.answer_tag {
            Some(tag) => format!("{};tag={tag}", self.theirs),
            None => self.theirs.to_string(),
        };
        draft
            .header("Max-Forwards", 70)
            .header("From", &self.ours)
            .header("To", to)
            .header("Call-ID", &self.call_id)
            .header("CSeq", format_args!("{cseq} {}", method.as_str()))
            .header("User-Agent", crate::NAME)
    }

    fn with_tag_of(&self, response: &Response) -> Self {
        Self {
            their_tag: response.to_tag.clone(),
            answer_tag: response.to_tag.clone(),
            ..self.clone()
        }
    }

    /// What the call is from now on with the phone that sent this 200.
    fn answered_by(&self, response: &Response) -> Self {
        let mut dialog = self.with_tag_of(response);
        if let Some(contact) = &response.contact {
            dialog.target = contact.clone();
        }
        dialog.routes = response.record_route.iter().rev().cloned().collect();
        dialog
    }
}

#[derive(Debug)]
enum Invite {
    Received(InviteReceived),
    Sent(InviteSent),
}

/// Taking back a call that we have made. That has to wait for the first reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cancel {
    No,
    Wanted { reason: Option<&'static str> },
    Sent,
}

#[derive(Debug)]
pub struct Leg {
    pub id: LegId,
    pub device: DeviceId,
    /// Where our requests go.
    pub path: Path,
    /// Ours, and no other leg has it.
    pub tag: Box<str>,
    /// The `INVITE` of a call that came in.
    pub key: Option<Key>,
    is_open: bool,
    dialog: Dialog,
    invite: Invite,
    cancel: Cancel,
    /// Our `BYE` has to wait until the phone knows that the call was answered.
    hang_up_later: bool,
    acks: Vec<Ack>,
    /// `BYE` and `CANCEL` that nobody has answered yet.
    requests: Vec<RequestSent>,
    branches: u32,
    /// After its end, a leg answers until then what the phone repeats. It stays for longer while
    /// something of ours has no reply yet.
    keep_until: Duration,
}

/// A call that is about to be made.
pub struct NewCall<'a> {
    pub id: LegId,
    pub tag: Box<str>,
    pub device: DeviceId,
    pub path: Path,
    pub call_id: Box<str>,
    pub target: Box<str>,
    /// `From` and `To` without tags.
    pub from: String,
    pub to: String,
    /// The value of `X-PBX-Call-ID`.
    pub call: Option<String>,
    pub sdp: &'a Sdp,
}

impl Leg {
    /// Nothing is sent before `trying` or `refuse`.
    pub fn received(
        id: LegId,
        tag: Box<str>,
        device: DeviceId,
        path: Path,
        request: &Request,
        contact: &str,
    ) -> Self {
        let dialog = Dialog {
            call_id: request.call_id.clone(),
            ours: format!("{};tag={tag}", request.echo.to).into(),
            theirs: request.from.clone(),
            their_tag: request.from_tag.clone(),
            answer_tag: None,
            target: contact.into(),
            routes: request.record_route.clone(),
            cseq: 0,
        };
        let invite = Invite::Received(InviteReceived::new(request));
        let mut leg = Self::new(id, tag, device, path, dialog, invite);
        leg.key = Some(Key::new(request, path));
        leg
    }

    pub fn call(call: NewCall<'_>, cx: &mut Context<'_>) -> Self {
        const FIRST: u32 = 1;
        let dialog = Dialog {
            call_id: call.call_id,
            ours: format!("{};tag={}", call.from, call.tag).into(),
            theirs: call.to.into(),
            their_tag: None,
            answer_tag: None,
            target: call.target,
            routes: Vec::new(),
            cseq: FIRST,
        };
        let branch: Box<str> = branch(&call.tag, 0).into();
        let mut draft = dialog
            .draft(&Method::Invite, &branch, FIRST, cx.office)
            .header("Contact", contact(cx.office))
            .header("Allow", ALLOW)
            .header("Expires", RINGS_AT_MOST.as_secs());
        if let Some(call) = call.call {
            draft = draft.header("X-PBX-Call-ID", call);
        }
        let request = draft.finish(Some(call.sdp));
        let invite = InviteSent::new(cx.now, branch, FIRST, call.path, request, cx.out);
        let invite = Invite::Sent(invite);
        Self::new(call.id, call.tag, call.device, call.path, dialog, invite)
    }

    fn new(
        id: LegId,
        tag: Box<str>,
        device: DeviceId,
        path: Path,
        dialog: Dialog,
        invite: Invite,
    ) -> Self {
        Self {
            id,
            device,
            path,
            tag,
            key: None,
            is_open: true,
            dialog,
            invite,
            cancel: Cancel::No,
            hang_up_later: false,
            acks: Vec::new(),
            requests: Vec::new(),
            branches: 0,
            keep_until: Duration::ZERO,
        }
    }

    pub fn is_open(&self) -> bool {
        self.is_open
    }

    /// Whether anything is left to do or to wait for.
    pub fn is_over(&self, now: Duration) -> bool {
        !self.is_open && self.next_repeat().is_none() && self.keep_until <= now
    }

    fn next_repeat(&self) -> Option<Duration> {
        let invite = match &self.invite {
            Invite::Received(invite) => invite.next_due(),
            Invite::Sent(invite) => invite.next_due(),
        };
        let requests = self.requests.iter().map(RequestSent::next_due);
        requests.chain(invite).min()
    }

    pub fn next_due(&self) -> Option<Duration> {
        self.next_repeat().or(self.forgotten_at())
    }

    /// Only after its end.
    pub fn forgotten_at(&self) -> Option<Duration> {
        (!self.is_open).then_some(self.keep_until)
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
        size_of::<Self>() + 2 * self.tag.len() + self.dialog.bytes() + invite + acks + requests
    }

    /// Makes what is left after the end small enough to be kept. `false` if that cannot be done: the
    /// phone wrote so much into its messages that ours, which repeat some of it, are too long. Then
    /// it has got the last one once, and has to do with that.
    pub fn shrink(&mut self) -> bool {
        // An answer that comes again gets a BYE again, and that is enough to end it.
        while self.bytes() > limits::ENDED_BYTES && !self.acks.is_empty() {
            self.acks.remove(0);
        }
        self.bytes() <= limits::ENDED_BYTES
    }

    // What the exchange wants.

    pub fn trying(&mut self, cx: &mut Context<'_>) {
        self.progress_with(100, None, cx);
    }

    pub fn progress(&mut self, early: Option<&Sdp>, cx: &mut Context<'_>) {
        if self.is_open {
            let code = if early.is_some() { 183 } else { 180 };
            self.progress_with(code, early, cx);
        }
    }

    fn progress_with(&mut self, code: u16, sdp: Option<&Sdp>, cx: &mut Context<'_>) {
        if let Invite::Received(invite) = &mut self.invite
            && let Some(echo) = invite.echo()
        {
            let mut draft = echo.reply(code, &self.tag);
            if code > 100 {
                draft = draft.header("Contact", contact(cx.office));
            }
            invite.progress(self.path, draft.finish(sdp), cx.out);
        }
    }

    pub fn answer(&mut self, sdp: &Sdp, cx: &mut Context<'_>) {
        if let Invite::Received(invite) = &mut self.invite
            && self.is_open
            && let Some(echo) = invite.echo()
        {
            let draft = echo.reply(200, &self.tag);
            let draft = draft
                .header("Contact", contact(cx.office))
                .header("Allow", ALLOW);
            invite.accept(cx.now, self.path, draft.finish(Some(sdp)), cx.out);
        }
    }

    pub fn end(&mut self, why: Cause, cx: &mut Context<'_>) {
        if !self.is_open {
            return;
        }
        self.close(None, cx);
        match &self.invite {
            Invite::Received(invite) if invite.is_waiting() => self.refuse(code_for(why), cx),
            Invite::Received(invite) => {
                // RFC 3261 does not let us send a BYE before the ACK is here.
                if invite.is_accepted() {
                    self.hang_up_later = true;
                } else {
                    self.hang_up(cx);
                }
            }
            Invite::Sent(invite) if invite.is_done() => self.hang_up(cx),
            Invite::Sent(_) => self.take_back(why, cx),
        }
    }

    /// The final reply to a call that came in, when it is not a yes.
    pub fn refuse(&mut self, code: u16, cx: &mut Context<'_>) {
        self.close(None, cx);
        if let Invite::Received(invite) = &mut self.invite
            && let Some(echo) = invite.echo()
        {
            let mut draft = echo.reply(code, &self.tag);
            if code == 415 {
                draft = draft.header("Accept", "application/sdp");
            }
            invite.refuse(cx.now, self.path, draft.finish(None), cx.out);
        }
    }

    /// Something went wrong here, and the exchange has to know.
    pub fn fail(&mut self, cx: &mut Context<'_>) {
        if self.is_open {
            let (leg, why) = (self.id, Gone::Broken);
            cx.out.events.push(SignalEvent::Gone { leg, why });
            self.end(Cause::Broken, cx);
        }
    }

    /// From now on the leg finishes by itself. The exchange hears of the end once at most.
    fn close(&mut self, event: Option<SignalEvent>, cx: &mut Context<'_>) {
        if self.is_open {
            self.is_open = false;
            cx.out.events.extend(event);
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
        let draft = dialog.draft(&Method::Bye, &branch, dialog.cseq, cx.office);
        self.send(branch, Method::Bye, draft, cx);
    }

    fn send(&mut self, branch: Box<str>, method: Method, draft: Draft, cx: &mut Context<'_>) {
        let bytes = draft.finish(None);
        let request = RequestSent::new(cx.now, branch, method, self.path, bytes, cx.out);
        self.requests.push(request);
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
        self.send_cancel(cx);
    }

    /// Does nothing before the first reply, because RFC 3261 does not let us cancel earlier.
    ///
    /// Until then the `INVITE` goes on being repeated, although nobody wants the call any more. The
    /// phone may be ringing, and only its reply was lost. It does not repeat that by itself, but it
    /// replies to every repeated `INVITE`, and then we can tell it to stop.
    fn send_cancel(&mut self, cx: &mut Context<'_>) {
        let (Cancel::Wanted { reason }, Invite::Sent(invite)) = (self.cancel, &self.invite) else {
            return;
        };
        if invite.is_calling() {
            return;
        }
        let branch = invite.branch.clone();
        let draft = self
            .dialog
            .draft(&Method::Cancel, &branch, invite.cseq, cx.office);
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
        let is_early = matches!(&self.invite, Invite::Sent(invite) if !invite.is_done());
        self.dialog.call_id == request.call_id && (is_known || is_early)
    }

    /// The phone has signed in there. What is under way follows it, unless this is another phone
    /// with the same name.
    pub fn phone_is_at(&mut self, path: Path, is_same: bool) {
        if is_same || self.path.sender() == path.sender() {
            self.path = path;
        }
    }

    pub fn came_again(&mut self, path: Path, cx: &mut Context<'_>) {
        self.path = path;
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
        if let Invite::Received(invite) = &self.invite
            && invite.is_waiting()
        {
            self.gone(Gone::Cancelled, cx);
            self.refuse(487, cx);
        }
    }

    /// The `ACK` of a refusal. It has the branch of its `INVITE`.
    pub fn refusal_arrived(&mut self) {
        if let Invite::Received(invite) = &mut self.invite
            && invite.is_refused()
        {
            invite.finish();
        }
    }

    /// The `ACK` of our 200.
    pub fn answer_arrived(&mut self, path: Path, request: &Request, cx: &mut Context<'_>) {
        self.path = path;
        if let Invite::Received(invite) = &mut self.invite
            && invite.is_accepted()
            && invite.cseq == request.cseq
        {
            invite.finish();
            if self.is_open {
                let leg = self.id;
                cx.out.events.push(SignalEvent::Confirmed { leg });
            }
            if self.hang_up_later {
                self.hang_up(cx);
            }
        }
    }

    /// Any request within the call but `ACK` and `CANCEL`.
    pub fn request(&mut self, path: Path, request: &Request, cx: &mut Context<'_>) {
        self.path = path;
        match request.method {
            Method::Bye => {
                self.reply(200, path, request, cx);
                self.phone_hung_up(cx);
            }
            Method::Options => self.reply(200, path, request, cx),
            // Another agreement about the sound. The one that there is stays.
            Method::Invite => self.reply(488, path, request, cx),
            _ => self.reply(405, path, request, cx),
        }
    }

    fn phone_hung_up(&mut self, cx: &mut Context<'_>) {
        self.give_up_waiting(cx);
        let is_unanswered = match &mut self.invite {
            Invite::Received(invite) => {
                // It knows that the call was answered, or it could not have hung up.
                if invite.is_accepted() {
                    invite.finish();
                }
                false
            }
            Invite::Sent(invite) => !invite.is_done(),
        };
        self.gone(Gone::HungUp, cx);
        // Both sides have hung up at once, and ours has nothing more to say.
        self.requests.retain(|sent| sent.method != Method::Bye);
        if is_unanswered && self.cancel == Cancel::No {
            self.take_back(Cause::HungUp, cx);
        }
    }

    /// A reply of which nothing is kept. When the request comes again, it gets the same one.
    fn reply(&self, code: u16, path: Path, request: &Request, cx: &mut Context<'_>) {
        let draft = request.echo.reply(code, &self.tag);
        let draft = draft.header("Allow", ALLOW);
        cx.out.packets.push((path, draft.finish(None)));
    }

    pub fn response(&mut self, response: &Response, cx: &mut Context<'_>) {
        if response.call_id != self.dialog.call_id {
            return;
        }
        if let Invite::Sent(invite) = &self.invite
            && response.method == Method::Invite
        {
            if invite.branch == response.branch && invite.cseq == response.cseq {
                match response.code {
                    ..200 => self.rings(response, cx),
                    200..300 => self.answered(response, cx),
                    300.. => self.refused(response, cx),
                }
            }
        } else if response.code >= 200 {
            self.requests
                .retain(|sent| sent.branch != response.branch || sent.method != response.method);
        }
    }

    fn rings(&mut self, response: &Response, cx: &mut Context<'_>) {
        let Invite::Sent(invite) = &mut self.invite else {
            return;
        };
        if invite.is_done() {
            return;
        }
        invite.rings();
        self.send_cancel(cx);
        if self.is_open && response.code > 100 {
            let (leg, early) = (self.id, sdp(response));
            cx.out.events.push(SignalEvent::Rings { leg, early });
        }
    }

    fn answered(&mut self, response: &Response, cx: &mut Context<'_>) {
        let known = self.acks.iter().find(|ack| ack.tag == response.to_tag);
        if let Some(ack) = known {
            cx.out.packets.push((self.path, ack.message.to_vec()));
            return;
        }
        if self.acks.len() >= MOST_ANSWERS {
            return;
        }
        let is_first = self.acks.is_empty();
        let mut dialog = self.dialog.answered_by(response);
        let branch = self.next_branch();
        let Invite::Sent(invite) = &mut self.invite else {
            return;
        };
        invite.finish();
        let ack = dialog.draft(&Method::Ack, &branch, invite.cseq, cx.office);
        let ack = ack.finish(None);
        self.acks.push(Ack {
            tag: response.to_tag.clone(),
            message: ack.as_slice().into(),
        });
        cx.out.packets.push((self.path, ack));
        if is_first {
            self.dialog = dialog;
            if self.is_open {
                let (leg, sdp) = (self.id, sdp(response));
                cx.out.events.push(SignalEvent::Answered { leg, sdp });
            } else {
                self.hang_up(cx);
            }
        } else {
            dialog.cseq = dialog.cseq.saturating_add(1);
            self.send_bye(&dialog, cx);
        }
    }

    fn refused(&mut self, response: &Response, cx: &mut Context<'_>) {
        let Invite::Sent(invite) = &mut self.invite else {
            return;
        };
        if !self.acks.is_empty() {
            return;
        }
        let dialog = self.dialog.with_tag_of(response);
        let ack = dialog.draft(&Method::Ack, &invite.branch, invite.cseq, cx.office);
        cx.out.packets.push((self.path, ack.finish(None)));
        invite.finish();
        let (leg, code) = (self.id, response.code);
        let why = refusal(code);
        self.close(Some(SignalEvent::Refused { leg, code, why }), cx);
    }

    /// The time that `next_due` gave has come.
    pub fn due(&mut self, cx: &mut Context<'_>) {
        match &mut self.invite {
            Invite::Received(invite) => {
                let was_accepted = invite.is_accepted();
                if invite.step(cx.now, self.path, cx.out) == Step::GiveUp && was_accepted {
                    // The phone never said that it knows of the answer.
                    self.gone(Gone::Lost, cx);
                    self.hang_up(cx);
                }
            }
            Invite::Sent(invite) => {
                if invite.step(cx.now, self.path, cx.out) == Step::GiveUp {
                    let (leg, code, why) = (self.id, 0, Refusal::NoReply);
                    self.close(Some(SignalEvent::Refused { leg, code, why }), cx);
                }
            }
        }
        let (path, Context { now, out, .. }) = (self.path, cx);
        self.requests
            .retain_mut(|sent| sent.step(*now, path, out) != Step::GiveUp);
    }
}

/// Names the leg, so that a reply finds its way back.
fn branch(tag: &str, n: u32) -> String {
    format!("{BRANCH}{tag}-{n}")
}

/// Every branch of RFC 3261 begins with this.
const BRANCH: &str = "z9hG4bK";

/// The tag of the leg that made this branch.
pub fn tag_of_branch(branch: &str) -> Option<&str> {
    let (tag, _) = branch.strip_prefix(BRANCH)?.rsplit_once('-')?;
    Some(tag)
}

fn contact(office: SocketAddr) -> String {
    format!("<sip:rusterisk@{office}>")
}

fn sdp(response: &Response) -> Option<Sdp> {
    match &response.content {
        Content::Sdp(sdp) => Some(sdp.clone()),
        Content::Nothing | Content::Other => None,
    }
}

/// What a caller is told whom nobody has answered.
fn code_for(why: Cause) -> u16 {
    match why {
        Cause::NotFound => 404,
        Cause::Busy => 486,
        Cause::NotAllowed | Cause::DeviceRemoved => 403,
        Cause::NoCodec => 488,
        Cause::Full | Cause::NoTrunk => 503,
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
