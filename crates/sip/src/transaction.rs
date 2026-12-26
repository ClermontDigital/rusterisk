//! One request and its replies, as in section 17 of RFC 3261 and in RFC 6026. UDP loses packets, so
//! what matters is sent again until the other side has reacted.
//!
//! That is so for whoever has a connection as well, although RFC 3261 does not ask for it there. A
//! connection can end with something on its way, and the app or the page comes back by another one.

use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

use sha2::{Digest, Sha256};
use types::limits;

use crate::{
    Out, Path,
    dialog::Us,
    lines::signature::{Asked, Signature, Signed},
    message::{Echo, Method, Request, Response},
};

/// How long a reply takes at most when nothing is lost (T1).
const ROUND_TRIP: Duration = Duration::from_millis(500);
/// The longest wait before a message is sent again (T2). Until its first reply, a call has no such
/// limit, unless it is one for help on a line.
const LONGEST_GAP: Duration = Duration::from_secs(4);
/// 64 times T1. Nobody waits longer than this.
pub const GIVE_UP: Duration = Duration::from_secs(32);
/// What an offer has at least once it goes out, however long it has waited. Enough for four copies.
const AT_LEAST: Duration = Duration::from_secs(4);
/// How long "ringing" is sent again. The caller does not say that it has arrived, and without it
/// nobody hears that a phone rings.
const RINGING: Duration = Duration::from_millis(3500);

/// Says when to send something again. Each wait is twice as long as the one before.
///
/// It adds up the waits instead of looking at the clock. So a machine that stood still for a minute
/// goes on where it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repeat {
    next: Duration,
    gap: Duration,
    longest_gap: Duration,
    waited: Duration,
    give_up: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Wait,
    Again,
    GiveUp,
}

impl Repeat {
    fn new(now: Duration, longest_gap: Duration) -> Self {
        Self {
            next: now.saturating_add(ROUND_TRIP),
            gap: ROUND_TRIP,
            longest_gap,
            waited: Duration::ZERO,
            give_up: GIVE_UP,
        }
    }

    fn step(&mut self, now: Duration) -> Step {
        if now < self.next {
            return Step::Wait;
        }
        self.waited = self.waited.saturating_add(self.gap);
        let left = self.give_up.saturating_sub(self.waited);
        if left.is_zero() {
            return Step::GiveUp;
        }
        self.gap = self.gap.saturating_mul(2).min(self.longest_gap).min(left);
        self.next = now.saturating_add(self.gap);
        Step::Again
    }

    /// What is left of its time.
    fn left(&self) -> Duration {
        self.give_up.saturating_sub(self.waited)
    }

    /// Whether the next step gives up.
    fn is_through(&self) -> bool {
        self.waited.saturating_add(self.gap) >= self.give_up
    }
}

/// What makes a request the same one as before. The branch alone would do for phones that follow
/// RFC 3261. The rest is for older ones, and for those that use a branch twice.
///
/// It is a digest of all that, so it never takes more room, whatever a phone sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key([u8; 32]);

impl Key {
    /// `ACK` and `CANCEL` name the `INVITE` that they are about.
    pub fn new(request: &Request, path: Path) -> Self {
        let method = match &request.method {
            Method::Ack | Method::Cancel => &Method::Invite,
            method => method,
        };
        let sender = format!("{:?}", path.sender());
        let cseq = request.cseq.to_string();
        let parts: [&str; 7] = [
            &sender,
            &request.branch,
            &request.sent_by,
            &request.call_id,
            request.from_tag.as_deref().unwrap_or_default(),
            &cseq,
            method.as_str(),
        ];
        let mut digest = Sha256::new();
        for part in parts {
            // Its length comes first, so that a part cannot end somewhere else.
            digest.update(part.len().to_be_bytes());
            digest.update(part);
        }
        Self(digest.finalize().into())
    }
}

/// An `INVITE` that came in.
#[derive(Debug, Clone)]
pub struct InviteReceived {
    pub cseq: u32,
    /// The last one that was sent. It goes out again when the request comes again.
    reply: Box<[u8]>,
    state: Received,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Received {
    /// With what each reply repeats. The last one is written when this ends.
    Waiting {
        echo: Echo,
        ringing: Option<Repeat>,
    },
    Refused(Repeat),
    Accepted(Repeat),
    /// The `ACK` is here, or we have stopped waiting for it.
    Done,
}

impl InviteReceived {
    pub fn new(request: &Request) -> Self {
        Self {
            cseq: request.cseq,
            reply: Box::default(),
            state: Received::Waiting {
                echo: request.echo.clone(),
                ringing: None,
            },
        }
    }

    /// What a reply needs. `None` after the last one.
    pub fn echo(&self) -> Option<&Echo> {
        match &self.state {
            Received::Waiting { echo, .. } => Some(echo),
            Received::Refused(_) | Received::Accepted(_) | Received::Done => None,
        }
    }

    pub fn is_waiting(&self) -> bool {
        self.echo().is_some()
    }

    pub fn bytes(&self) -> usize {
        self.reply.len() + self.echo().map_or(0, Echo::bytes)
    }

    /// We have said 200 and do not know yet whether it arrived.
    pub fn is_accepted(&self) -> bool {
        matches!(self.state, Received::Accepted(_))
    }

    pub fn is_refused(&self) -> bool {
        matches!(self.state, Received::Refused(_))
    }

    /// The phone has our last reply, or we have stopped waiting for it to say so.
    pub fn is_done(&self) -> bool {
        self.state == Received::Done
    }

    /// Something that is not final.
    pub fn progress(&mut self, path: Path, reply: Vec<u8>, out: &mut Out) {
        if self.is_waiting() {
            self.send(path, reply, out);
        }
    }

    /// What the caller has to hear while a phone rings.
    pub fn ring(&mut self, now: Duration, path: Path, reply: Vec<u8>, out: &mut Out) {
        self.progress(path, reply, out);
        if let Received::Waiting { ringing, .. } = &mut self.state {
            *ringing = Some(Repeat::new(now, LONGEST_GAP));
        }
    }

    pub fn accept(&mut self, now: Duration, path: Path, reply: Vec<u8>, out: &mut Out) {
        if self.is_waiting() {
            self.send(path, reply, out);
            self.state = Received::Accepted(Repeat::new(now, LONGEST_GAP));
        }
    }

    pub fn refuse(&mut self, now: Duration, path: Path, reply: Vec<u8>, out: &mut Out) {
        if self.is_waiting() {
            self.send(path, reply, out);
            self.state = Received::Refused(Repeat::new(now, LONGEST_GAP));
        }
    }

    fn send(&mut self, path: Path, reply: Vec<u8>, out: &mut Out) {
        self.reply = reply.as_slice().into();
        out.packets.push((path, reply));
    }

    /// The same request again.
    pub fn came_again(&self, path: Path, out: &mut Out) {
        if self.state != Received::Done && !self.reply.is_empty() {
            out.packets.push((path, self.reply.to_vec()));
        }
    }

    pub fn finish(&mut self) {
        self.state = Received::Done;
        self.reply = Box::default();
    }

    pub fn step(&mut self, now: Duration, path: Path, out: &mut Out) -> Step {
        let step = match &mut self.state {
            Received::Refused(repeat) | Received::Accepted(repeat) => repeat.step(now),
            Received::Waiting { ringing, .. } => {
                let step = ringing.as_mut().map_or(Step::Wait, |it| it.step(now));
                if ringing.as_ref().is_some_and(|it| it.waited >= RINGING) {
                    *ringing = None;
                }
                step
            }
            Received::Done => Step::Wait,
        };
        match step {
            Step::Wait => {}
            Step::Again => out.packets.push((path, self.reply.to_vec())),
            Step::GiveUp => self.finish(),
        }
        step
    }

    pub fn next_due(&self) -> Option<Duration> {
        match &self.state {
            Received::Refused(repeat) | Received::Accepted(repeat) => Some(repeat.next),
            Received::Waiting { ringing, .. } => ringing.as_ref().map(|it| it.next),
            Received::Done => None,
        }
    }
}

/// An `INVITE` that we sent.
#[derive(Debug, Clone)]
pub struct InviteSent {
    pub branch: Box<str>,
    pub cseq: u32,
    /// Our address in it. Whatever is about this request has to name the same one, also if we have
    /// another one by then (RFC 3261, 9.1 and 17.1.1.3).
    pub us: Us,
    request: Box<[u8]>,
    /// Only an offer during a call has to be answered by then. Someone has to come to the phone to
    /// answer a call.
    until: Option<Duration>,
    state: Sent,
    /// What a provider wanted to have signed, and with what the request went out then.
    pub asked: Asked,
    signatures: Vec<Signature>,
    /// The branches and numbers from before it was signed. A yes to one of them can still come.
    before: Vec<(Box<str>, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Sent {
    /// Nothing has come back yet.
    Calling(Repeat),
    /// A phone that we call has said only 100. If its 180 gets lost, that comes again only when the
    /// request does (17.2.1).
    ///
    /// By 17.1.1.2 we should not repeat the request any more. We do it on purpose, because the
    /// phone cannot tell that from the case that its 100 was lost.
    Trying(Repeat),
    /// Nothing has come back, and nobody wants the call any more, or it has waited for long enough.
    /// So the request does not go out again. One that is on its way can still arrive, and then its
    /// replies count.
    Stopped,
    /// Something has come back, and the answer is still missing.
    Ringing,
    Done,
}

impl InviteSent {
    pub fn new(
        now: Duration,
        branch: Box<str>,
        cseq: u32,
        us: Us,
        path: Path,
        request: Vec<u8>,
        out: &mut Out,
    ) -> Self {
        let kept = request.as_slice().into();
        out.packets.push((path, request));
        Self {
            branch,
            cseq,
            us,
            request: kept,
            until: None,
            state: Sent::Calling(Repeat::new(now, GIVE_UP)),
            asked: Asked::default(),
            signatures: Vec::new(),
            before: Vec::new(),
        }
    }

    /// The same for one that has just been turned away because it was not signed. For whoever waits
    /// for it nothing begins anew, so its times run on.
    pub fn signed(
        &mut self,
        now: Duration,
        (branch, cseq): (Box<str>, u32),
        path: Path,
        signed: Signed,
        out: &mut Out,
    ) {
        let (longest_gap, left) = match (&self.state, self.until) {
            (_, Some(until)) => (GIVE_UP, until.saturating_sub(now)),
            (Sent::Calling(repeat) | Sent::Trying(repeat), None) => {
                (repeat.longest_gap, repeat.left())
            }
            (Sent::Stopped | Sent::Ringing | Sent::Done, None) => (GIVE_UP, GIVE_UP),
        };
        let before = std::mem::replace(&mut self.branch, branch);
        self.before.push((before, self.cseq));
        self.cseq = cseq;
        self.request = signed.request.as_slice().into();
        self.signatures = signed.signatures;
        self.state = Sent::Calling(Repeat {
            give_up: left,
            ..Repeat::new(now, longest_gap)
        });
        out.packets.push((path, signed.request));
    }

    /// `None` once it does not go out again.
    pub fn request(&self) -> Option<&[u8]> {
        (!self.request.is_empty()).then_some(&*self.request)
    }

    pub fn is_for(&self, response: &Response) -> bool {
        self.branch == response.branch && self.cseq == response.cseq
    }

    /// Whether this is about the same request before it was signed.
    pub fn was_for(&self, response: &Response) -> bool {
        let mut before = self.before.iter();
        before.any(|(branch, cseq)| *branch == response.branch && *cseq == response.cseq)
    }

    /// What its `ACK` has to repeat (RFC 3261, 22.1).
    pub fn signatures(&self) -> &[Signature] {
        &self.signatures
    }

    /// Only an `ACK` would still need them.
    pub fn forget_signatures(&mut self) {
        self.asked = Asked::default();
        self.signatures = Vec::new();
    }

    /// The same for an offer during a call that has waited for this long.
    pub fn after(self, now: Duration, waited: Duration) -> Self {
        let give_up = GIVE_UP.saturating_sub(waited).max(AT_LEAST);
        let repeat = Repeat::new(now, GIVE_UP);
        Self {
            until: Some(now.saturating_add(give_up)),
            state: Sent::Calling(Repeat { give_up, ..repeat }),
            ..self
        }
    }

    /// The same for a call for help on a line, where a wait never gets longer than `LONGEST_GAP`.
    /// By 17.1.1.2 each wait has to be twice as long as the one before. We leave that on purpose,
    /// so that a line that comes back hears of the call soon.
    pub fn often(self, now: Duration) -> Self {
        Self {
            state: Sent::Calling(Repeat::new(now, LONGEST_GAP)),
            ..self
        }
    }

    pub fn bytes(&self) -> usize {
        let signatures = self.signatures.iter();
        let signatures = signatures.map(|one| size_of::<Signature>() + one.value.len());
        let before = self.before.iter();
        let before = before.map(|one| size_of_val(one) + one.0.len());
        let more: usize = signatures.chain(before).sum();
        self.branch.len() + self.request.len() + self.asked.bytes() + more
    }

    /// Before the first reply, nothing may be sent that is about this request.
    pub fn is_calling(&self) -> bool {
        matches!(self.state, Sent::Calling(_) | Sent::Stopped)
    }

    pub fn is_done(&self) -> bool {
        self.state == Sent::Done
    }

    /// A phone that we call has said that it has the request, and nothing more. It gets it again 1,
    /// 3, 7 and 11 seconds after that. Later than that, the exchange does not wait for it to ring.
    ///
    /// An offer during a call does not go out again. It has a time of its own.
    pub fn trying(&mut self, now: Duration) {
        if self.until.is_some() {
            self.rings();
        } else if self.is_calling() {
            let gap = ROUND_TRIP.saturating_mul(2);
            self.state = Sent::Trying(Repeat {
                next: now.saturating_add(gap),
                gap,
                give_up: limits::RINGS_WITHIN,
                ..Repeat::new(now, LONGEST_GAP)
            });
        }
    }

    /// A provider has said that it has the request, and nothing more. It does not get it again, but
    /// it can still want to have it signed.
    pub fn has_arrived(&mut self) {
        if !self.is_done() {
            self.state = Sent::Ringing;
        }
    }

    /// Nobody wants the call any more. Changes nothing once something has come back.
    pub fn stop(&mut self) {
        if self.is_calling() {
            self.state = Sent::Stopped;
            self.request = Box::default();
        }
    }

    /// From now on the request does not go out again.
    pub fn rings(&mut self) {
        if !self.is_done() {
            self.state = Sent::Ringing;
            self.request = Box::default();
        }
    }

    pub fn finish(&mut self) {
        self.state = Sent::Done;
        self.request = Box::default();
    }

    pub fn step(&mut self, now: Duration, path: Path, out: &mut Out) -> Step {
        let step = match &mut self.state {
            Sent::Calling(repeat) | Sent::Trying(repeat) => repeat.step(now),
            Sent::Ringing if self.until.is_some_and(|until| until <= now) => Step::GiveUp,
            Sent::Stopped | Sent::Ringing | Sent::Done => Step::Wait,
        };
        match step {
            Step::Wait => {}
            Step::Again => out.packets.push((path, self.request.to_vec())),
            // Whoever rings after that has to be told to stop.
            Step::GiveUp if self.until.is_none() => self.stop(),
            Step::GiveUp => self.finish(),
        }
        // That was the last one. The phone may still ring for as long as the exchange lets it.
        if matches!(&self.state, Sent::Trying(repeat) if repeat.is_through()) {
            self.rings();
        }
        step
    }

    pub fn next_due(&self) -> Option<Duration> {
        match &self.state {
            Sent::Calling(repeat) | Sent::Trying(repeat) => Some(repeat.next),
            Sent::Ringing => self.until,
            Sent::Stopped | Sent::Done => None,
        }
    }
}

/// Any other request that we sent.
#[derive(Debug, Clone)]
pub struct RequestSent {
    pub branch: Box<str>,
    pub method: Method,
    request: Box<[u8]>,
    repeat: Repeat,
    /// What a provider wanted to have signed.
    pub asked: Asked,
}

impl RequestSent {
    pub fn new(
        now: Duration,
        branch: Box<str>,
        method: Method,
        path: Path,
        request: Vec<u8>,
        out: &mut Out,
    ) -> Self {
        let kept = request.as_slice().into();
        out.packets.push((path, request));
        Self {
            branch,
            method,
            request: kept,
            repeat: Repeat::new(now, LONGEST_GAP),
            asked: Asked::default(),
        }
    }

    /// This one with a signature. It has as long as the first one had.
    pub fn signed(
        self,
        now: Duration,
        branch: Box<str>,
        path: Path,
        signed: Signed,
        out: &mut Out,
    ) -> Self {
        let give_up = self.repeat.give_up;
        let sent = Self::new(now, branch, self.method, path, signed.request, out).within(give_up);
        Self {
            asked: self.asked,
            ..sent
        }
    }

    pub fn request(&self) -> &[u8] {
        &self.request
    }

    pub fn is_for(&self, response: &Response) -> bool {
        self.branch == response.branch && self.method == response.method
    }

    /// The same for one that has to have its reply sooner.
    pub fn within(self, give_up: Duration) -> Self {
        let repeat = Repeat {
            give_up,
            ..self.repeat
        };
        Self { repeat, ..self }
    }

    /// So many copies have had no reply that it is not about one that got lost.
    pub fn is_late(&self) -> bool {
        self.repeat.waited >= LONGEST_GAP
    }

    /// Out of its turn.
    pub fn again(&self, path: Path, out: &mut Out) {
        out.packets.push((path, self.request.to_vec()));
    }

    pub fn bytes(&self) -> usize {
        size_of::<Self>() + self.branch.len() + self.request.len() + self.asked.bytes()
    }

    pub fn step(&mut self, now: Duration, path: Path, out: &mut Out) -> Step {
        let step = self.repeat.step(now);
        if step == Step::Again {
            self.again(path, out);
        }
        step
    }

    pub fn next_due(&self) -> Duration {
        self.repeat.next
    }
}

/// The replies to requests that changed something, for when the same request comes again.
#[derive(Debug, Default)]
pub struct Replies {
    replies: BTreeMap<Key, Vec<u8>>,
    /// Until when each of them is kept. The oldest one is in front.
    order: VecDeque<(Duration, Key)>,
}

impl Replies {
    const MOST: usize = limits::DEVICES;

    pub fn find(&self, key: &Key) -> Option<&[u8]> {
        self.replies.get(key).map(Vec::as_slice)
    }

    pub fn keep(&mut self, now: Duration, key: Key, reply: Vec<u8>) {
        self.forget(now);
        if self.replies.contains_key(&key) {
            return;
        }
        if self.order.len() >= Self::MOST
            && let Some((_, oldest)) = self.order.pop_front()
        {
            self.replies.remove(&oldest);
        }
        self.replies.insert(key, reply);
        self.order.push_back((now.saturating_add(GIVE_UP), key));
    }

    pub fn forget(&mut self, now: Duration) {
        while self.order.front().is_some_and(|(until, _)| *until <= now) {
            if let Some((_, key)) = self.order.pop_front() {
                self.replies.remove(&key);
            }
        }
    }

    pub fn next_due(&self) -> Option<Duration> {
        self.order.front().map(|(until, _)| *until)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// When `repeat` sends again, and when it gives up.
    fn times(mut repeat: Repeat) -> (Vec<f64>, f64) {
        let mut times = Vec::new();
        loop {
            let now = repeat.next;
            assert_eq!(
                repeat.step(now - Duration::from_millis(1)),
                Step::Wait,
                "too early"
            );
            match repeat.step(now) {
                Step::Wait => panic!("it waits for a time that has come"),
                Step::Again => times.push(now.as_secs_f64()),
                Step::GiveUp => return (times, now.as_secs_f64()),
            }
        }
    }

    #[test]
    fn waits_get_longer_as_the_rfc_says() {
        let (times_of_invite, end) = times(Repeat::new(Duration::ZERO, GIVE_UP));
        assert_eq!(times_of_invite, [0.5, 1.5, 3.5, 7.5, 15.5, 31.5]);
        assert_eq!(end, 32.0);
        let (times_of_others, end) = times(Repeat::new(Duration::ZERO, LONGEST_GAP));
        let expected = [0.5, 1.5, 3.5, 7.5, 11.5, 15.5, 19.5, 23.5, 27.5, 31.5];
        assert_eq!(times_of_others, expected);
        assert_eq!(end, 32.0);
    }

    #[test]
    fn a_machine_that_stood_still_goes_on() {
        let mut repeat = Repeat::new(Duration::ZERO, GIVE_UP);
        let hour = Duration::from_secs(3600);
        assert_eq!(repeat.step(hour), Step::Again);
        assert_eq!(repeat.step(hour), Step::Wait);
        assert_eq!(repeat.next, hour + Duration::from_secs(1));
    }

    #[test]
    fn an_offer_does_not_go_out_again_after_a_100_and_ends_in_time() {
        let (now, mut out) = (Duration::ZERO, Out::default());
        let remote = "192.168.1.12:5060".parse().unwrap();
        let path = Path::Udp { socket: 0, remote };
        let (branch, request) = ("b".into(), b"INVITE".to_vec());
        let invite = InviteSent::new(now, branch, 1, Us::At(remote), path, request, &mut out);
        let mut offer = invite.after(now, GIVE_UP);
        offer.trying(now);
        // Now it can be taken back.
        assert!(!offer.is_calling());
        assert_eq!(offer.next_due(), Some(AT_LEAST));
        assert_eq!(offer.step(AT_LEAST, path, &mut out), Step::GiveUp);
        assert_eq!(out.packets.len(), 1);
    }

    #[test]
    fn replies_are_kept_for_a_while_and_not_too_many() {
        let key = |n: u32| {
            let mut key = [0; 32];
            key[..4].copy_from_slice(&n.to_be_bytes());
            Key(key)
        };
        let mut replies = Replies::default();
        let most = u32::try_from(Replies::MOST).unwrap();
        for n in 0..=most {
            replies.keep(Duration::ZERO, key(n), n.to_be_bytes().to_vec());
        }
        assert_eq!(replies.replies.len(), Replies::MOST);
        assert_eq!(replies.find(&key(0)), None);
        assert_eq!(replies.find(&key(1)), Some(&1u32.to_be_bytes()[..]));
        replies.forget(GIVE_UP - Duration::from_millis(1));
        assert_eq!(replies.replies.len(), Replies::MOST);
        replies.forget(GIVE_UP);
        assert!(replies.replies.is_empty() && replies.order.is_empty());
    }
}
