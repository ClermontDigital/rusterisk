//! One request and its replies, as in section 17 of RFC 3261 and in RFC 6026. UDP loses packets, so
//! what matters is sent again until the other side has reacted.

use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

use types::limits;

use crate::{
    Out, Path,
    message::{Echo, Method, Request},
};

/// How long a reply takes at most when nothing is lost (T1).
const ROUND_TRIP: Duration = Duration::from_millis(500);
/// The longest wait before a message is sent again (T2). A call to a phone has no such limit.
const LONGEST_GAP: Duration = Duration::from_secs(4);
/// 64 times T1. Nobody waits longer than this.
pub const GIVE_UP: Duration = Duration::from_secs(32);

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
        }
    }

    fn step(&mut self, now: Duration) -> Step {
        if now < self.next {
            return Step::Wait;
        }
        self.waited = self.waited.saturating_add(self.gap);
        let left = GIVE_UP.saturating_sub(self.waited);
        if left.is_zero() {
            return Step::GiveUp;
        }
        self.gap = self.gap.saturating_mul(2).min(self.longest_gap).min(left);
        self.next = now.saturating_add(self.gap);
        Step::Again
    }
}

/// What makes a request the same one as before. The branch alone would do for phones that follow
/// RFC 3261. The rest is for older ones, and for those that use a branch twice.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key {
    from: Path,
    branch: Box<str>,
    sent_by: Box<str>,
    call_id: Box<str>,
    from_tag: Option<Box<str>>,
    cseq: u32,
    method: Method,
}

impl Key {
    /// `ACK` and `CANCEL` name the `INVITE` that they are about.
    pub fn new(request: &Request, path: Path) -> Self {
        let method = match &request.method {
            Method::Ack | Method::Cancel => Method::Invite,
            method => method.clone(),
        };
        Self {
            from: path.sender(),
            branch: request.branch.clone(),
            sent_by: request.sent_by.clone(),
            call_id: request.call_id.clone(),
            from_tag: request.from_tag.clone(),
            cseq: request.cseq,
            method,
        }
    }
}

/// An `INVITE` that came in.
#[derive(Debug, Clone)]
pub struct InviteReceived {
    pub cseq: u32,
    echo: Echo,
    /// The last one that was sent. It goes out again when the request comes again.
    reply: Vec<u8>,
    state: Received,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Received {
    Waiting,
    Refused(Repeat),
    Accepted(Repeat),
    /// The `ACK` is here, or we have stopped waiting for it.
    Done,
}

impl InviteReceived {
    pub fn new(request: &Request) -> Self {
        Self {
            cseq: request.cseq,
            echo: request.echo.clone(),
            reply: Vec::new(),
            state: Received::Waiting,
        }
    }

    pub fn echo(&self) -> &Echo {
        &self.echo
    }

    pub fn is_waiting(&self) -> bool {
        self.state == Received::Waiting
    }

    /// We have said 200 and do not know yet whether it arrived.
    pub fn is_accepted(&self) -> bool {
        matches!(self.state, Received::Accepted(_))
    }

    pub fn is_refused(&self) -> bool {
        matches!(self.state, Received::Refused(_))
    }

    /// Something that is not final, such as "ringing".
    pub fn progress(&mut self, path: Path, reply: Vec<u8>, out: &mut Out) {
        if self.is_waiting() {
            self.send(path, reply, out);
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
        out.packets.push((path, reply.clone()));
        self.reply = reply;
    }

    /// The same request again.
    pub fn came_again(&self, path: Path, out: &mut Out) {
        if self.state != Received::Done && !self.reply.is_empty() {
            out.packets.push((path, self.reply.clone()));
        }
    }

    pub fn finish(&mut self) {
        self.state = Received::Done;
        self.reply = Vec::new();
    }

    pub fn step(&mut self, now: Duration, path: Path, out: &mut Out) -> Step {
        let (Received::Refused(repeat) | Received::Accepted(repeat)) = &mut self.state else {
            return Step::Wait;
        };
        let step = repeat.step(now);
        match step {
            Step::Wait => {}
            Step::Again => out.packets.push((path, self.reply.clone())),
            Step::GiveUp => self.finish(),
        }
        step
    }

    pub fn next_due(&self) -> Option<Duration> {
        match &self.state {
            Received::Refused(repeat) | Received::Accepted(repeat) => Some(repeat.next),
            Received::Waiting | Received::Done => None,
        }
    }
}

/// An `INVITE` that we sent.
#[derive(Debug, Clone)]
pub struct InviteSent {
    pub branch: Box<str>,
    pub cseq: u32,
    request: Vec<u8>,
    state: Sent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Sent {
    /// Nothing has come back yet.
    Calling(Repeat),
    Ringing,
    Done,
}

impl InviteSent {
    pub fn new(
        now: Duration,
        branch: Box<str>,
        cseq: u32,
        path: Path,
        request: Vec<u8>,
        out: &mut Out,
    ) -> Self {
        out.packets.push((path, request.clone()));
        Self {
            branch,
            cseq,
            request,
            state: Sent::Calling(Repeat::new(now, GIVE_UP)),
        }
    }

    /// Before the first reply, nothing may be sent that is about this request.
    pub fn is_calling(&self) -> bool {
        matches!(self.state, Sent::Calling(_))
    }

    pub fn is_done(&self) -> bool {
        self.state == Sent::Done
    }

    pub fn rings(&mut self) {
        if self.is_calling() {
            self.state = Sent::Ringing;
            self.request = Vec::new();
        }
    }

    pub fn finish(&mut self) {
        self.state = Sent::Done;
        self.request = Vec::new();
    }

    pub fn step(&mut self, now: Duration, path: Path, out: &mut Out) -> Step {
        let Sent::Calling(repeat) = &mut self.state else {
            return Step::Wait;
        };
        let step = repeat.step(now);
        match step {
            Step::Wait => {}
            Step::Again => out.packets.push((path, self.request.clone())),
            Step::GiveUp => self.finish(),
        }
        step
    }

    pub fn next_due(&self) -> Option<Duration> {
        match &self.state {
            Sent::Calling(repeat) => Some(repeat.next),
            Sent::Ringing | Sent::Done => None,
        }
    }
}

/// Any other request that we sent.
#[derive(Debug, Clone)]
pub struct RequestSent {
    pub branch: Box<str>,
    pub method: Method,
    request: Vec<u8>,
    repeat: Repeat,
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
        out.packets.push((path, request.clone()));
        Self {
            branch,
            method,
            request,
            repeat: Repeat::new(now, LONGEST_GAP),
        }
    }

    pub fn step(&mut self, now: Duration, path: Path, out: &mut Out) -> Step {
        let step = self.repeat.step(now);
        if step == Step::Again {
            out.packets.push((path, self.request.clone()));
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
        self.replies.insert(key.clone(), reply);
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
    fn replies_are_kept_for_a_while_and_not_too_many() {
        let key = |cseq| Key {
            from: Path::App { connection: 1 },
            branch: "a".into(),
            sent_by: "b".into(),
            call_id: "c".into(),
            from_tag: None,
            cseq,
            method: Method::Register,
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
