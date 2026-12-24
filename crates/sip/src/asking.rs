//! Asks a phone again and again whether it is there, because one that has lost its power or its
//! network cannot say so. Any reply will do, whatever its code.
//!
//! Some phones never reply to such a question, or stop doing so, and would ring all the same. So
//! only a phone that has replied to the question before can be taken as gone.

use std::{mem, net::SocketAddr, time::Duration};

use tracing::{field::display, info};
use types::{DeviceId, Random};

use crate::{
    Out, Path,
    complaints::Complaints,
    dialog::{Dialog, branch, contact},
    host,
    message::{Method, Response},
    transaction::RequestSent,
};

/// Less than `GIVE_UP`, so a question is repeated until the next one takes its place.
const EVERY: Duration = Duration::from_secs(30);
/// How long a phone is left alone that does not reply, although it is there.
const SELDOM: Duration = Duration::from_secs(5 * 60);
/// How often the log says of the same phone that it is gone.
const SAY_EVERY: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Habit {
    /// It has not replied to any question yet, or not since it was silent, and may never do it.
    Unknown,
    Replies,
    /// It replied before, but not to the last question, and has not been heard since.
    Silent,
}

/// What became of the last question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum News {
    Nothing,
    /// The phone replied before, and does not any more.
    Gone,
    /// The phone is not known to reply at all.
    Mute,
}

/// What a phone has been asked, and whether it still replies.
#[derive(Debug)]
pub struct Asking {
    /// Begins with the name of the phone, so that a reply finds its way back.
    tag: Box<str>,
    count: u32,
    next: Duration,
    /// The last question, as long as it has no reply.
    open: Option<RequestSent>,
    habit: Habit,
}

impl Asking {
    /// The first question comes some time within `EVERY` after `from`, or all phones would be asked
    /// at once after a power cut.
    pub fn new(device: &DeviceId, from: Duration, random: &mut dyn Random) -> Self {
        let (mut secret, mut some) = ([0; 8], [0; 2]);
        random.fill(&mut secret);
        random.fill(&mut some);
        let wait = EVERY * u32::from(u16::from_be_bytes(some)) / (1 << 16);
        Self {
            tag: format!("{device}.{:016x}", u64::from_be_bytes(secret)).into(),
            count: 0,
            next: from.saturating_add(wait),
            open: None,
            habit: Habit::Unknown,
        }
    }

    /// The same for a phone that has just signed in, and so has just been there.
    pub fn later(device: &DeviceId, now: Duration, random: &mut dyn Random) -> Self {
        Self::new(device, now.saturating_add(EVERY), random)
    }

    pub fn is_silent(&self) -> bool {
        self.habit == Habit::Silent
    }

    /// Whether the phone has replied to the last question that it had time for.
    pub fn replies(&self) -> bool {
        self.habit == Habit::Replies
    }

    /// For people. `None`: it has not replied yet, or not since it was silent.
    pub fn still_replies(&self) -> Option<bool> {
        match self.habit {
            Habit::Unknown => None,
            Habit::Replies => Some(true),
            Habit::Silent => Some(false),
        }
    }

    pub fn is_reply(&self, response: &Response) -> bool {
        let open = self.open.as_ref();
        open.is_some_and(|open| open.branch == response.branch && open.method == response.method)
    }

    /// Gives whether the phone was silent before.
    pub fn replied(&mut self) -> bool {
        self.open = None;
        mem::replace(&mut self.habit, Habit::Replies) == Habit::Silent
    }

    /// The phone has said something else, so it is there. That does not show whether it replies to
    /// questions. If it was silent before, then it may be one that works and does not reply any
    /// more, and silence says nothing about it until it replies again. Gives whether it was.
    pub fn heard(&mut self) -> bool {
        let was_silent = self.is_silent();
        if self.habit != Habit::Unknown {
            self.open = None;
        }
        if was_silent {
            self.habit = Habit::Unknown;
        }
        was_silent
    }

    pub fn next_due(&self) -> Duration {
        let open = self.open.as_ref().map(RequestSent::next_due);
        open.map_or(self.next, |open| open.min(self.next))
    }

    /// The time that `next_due` gave has come. A silent phone is asked as often as before, because
    /// it may come back without a word.
    pub fn due(
        &mut self,
        now: Duration,
        uri: &str,
        path: Path,
        office: SocketAddr,
        out: &mut Out,
    ) -> News {
        if now < self.next {
            if let Some(open) = &mut self.open {
                open.step(now, path, out);
            }
            return News::Nothing;
        }
        let news = match (self.open.take(), self.habit) {
            (Some(_), Habit::Unknown) => {
                self.next = now.saturating_add(SELDOM);
                return News::Mute;
            }
            (Some(_), Habit::Replies) => {
                self.habit = Habit::Silent;
                News::Gone
            }
            (Some(_), Habit::Silent) | (None, _) => News::Nothing,
        };
        self.next = now.saturating_add(EVERY);
        self.count = self.count.saturating_add(1);
        self.ask(now, uri, path, office, out);
        news
    }

    fn ask(&mut self, now: Duration, uri: &str, path: Path, office: SocketAddr, out: &mut Out) {
        let (tag, host) = (&self.tag, host(office));
        let dialog = Dialog {
            call_id: format!("{tag}@{host}").into(),
            ours: format!("<sip:rusterisk@{host}>;tag={tag}").into(),
            theirs: format!("<{uri}>").into(),
            their_tag: None,
            answer_tag: None,
            target: uri.into(),
            routes: Vec::new(),
            cseq: self.count,
        };
        let (method, branch) = (Method::Options, branch(tag, self.count));
        let request = dialog
            .draft(&method, &branch, dialog.cseq, office)
            .header("Contact", contact(office))
            .header("Accept", "application/sdp")
            .finish(None);
        let open = RequestSent::new(now, branch.into(), method, path, request, out);
        self.open = Some(open);
    }
}

/// What the log has said about a phone. It is kept when the phone signs out, or one with a bad
/// cable would fill the log.
#[derive(Debug)]
pub struct Said {
    outages: Complaints,
    /// Its last line about an outage was not that the phone is back.
    is_gone: bool,
    is_mute: bool,
}

impl Default for Said {
    fn default() -> Self {
        Self {
            outages: Complaints::every(SAY_EVERY),
            is_gone: false,
            is_mute: false,
        }
    }
}

impl Said {
    pub fn gone(&mut self, now: Duration, device: &DeviceId, path: Path) {
        if let Some(unsaid) = self.outages.add(now) {
            let address = path.remote().map(display);
            info!(unsaid, %device, address, "a phone does not reply any more, and is not rung");
            self.is_gone = true;
        }
    }

    pub fn back(&mut self, device: &DeviceId, path: Path) {
        if mem::take(&mut self.is_gone) {
            let address = path.remote().map(display);
            info!(%device, address, "a phone is there again");
        }
    }

    pub fn mute(&mut self, device: &DeviceId, path: Path) {
        if !mem::replace(&mut self.is_mute, true) {
            let address = path.remote().map(display);
            info!(
                %device,
                address, "a phone does not reply to OPTIONS, so it is rung while it is signed in"
            );
        }
    }
}

/// The phone whose question has this tag.
pub fn device_of_tag(tag: &str) -> Option<DeviceId> {
    let (device, _) = tag.split_once('.')?;
    DeviceId::parse(device).ok()
}
