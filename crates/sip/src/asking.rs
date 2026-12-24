//! Asks a phone again and again whether it is there, because one that has lost its power or its
//! network cannot say so. Any reply will do, whatever its code.

use std::{net::SocketAddr, time::Duration};

use types::{DeviceId, Random};

use crate::{
    Out, Path,
    dialog::{Dialog, branch, contact},
    host,
    message::{Method, Response},
    transaction::RequestSent,
};

/// Less than `GIVE_UP`, so a question is repeated until the next one takes its place.
const EVERY: Duration = Duration::from_secs(30);

/// What a phone has been asked, and whether it still replies.
#[derive(Debug)]
pub struct Asking {
    /// Begins with the name of the phone, so that a reply finds its way back.
    tag: Box<str>,
    count: u32,
    next: Duration,
    /// The last question, as long as it has no reply.
    open: Option<RequestSent>,
    is_silent: bool,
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
            is_silent: false,
        }
    }

    /// The same for a phone that has just signed in, and so has just been there.
    pub fn later(device: &DeviceId, now: Duration, random: &mut dyn Random) -> Self {
        Self::new(device, now.saturating_add(EVERY), random)
    }

    /// It has not replied to the last question in time, and has not been heard since.
    pub fn is_silent(&self) -> bool {
        self.is_silent
    }

    pub fn is_reply(&self, response: &Response) -> bool {
        let open = self.open.as_ref();
        open.is_some_and(|open| open.branch == response.branch && open.method == response.method)
    }

    /// The phone is there. Gives whether it was silent before.
    pub fn heard(&mut self) -> bool {
        self.open = None;
        std::mem::take(&mut self.is_silent)
    }

    pub fn next_due(&self) -> Duration {
        let open = self.open.as_ref().map(RequestSent::next_due);
        open.map_or(self.next, |open| open.min(self.next))
    }

    /// The time that `next_due` gave has come. Gives whether the phone has become silent now. It is
    /// asked all the same, because it may come back without a word.
    pub fn due(
        &mut self,
        now: Duration,
        uri: &str,
        path: Path,
        office: SocketAddr,
        out: &mut Out,
    ) -> bool {
        if now < self.next {
            if let Some(open) = &mut self.open {
                open.step(now, path, out);
            }
            return false;
        }
        let was_silent = self.is_silent;
        self.is_silent |= self.open.take().is_some();
        self.next = now.saturating_add(EVERY);
        self.count = self.count.saturating_add(1);
        self.ask(now, uri, path, office, out);
        self.is_silent && !was_silent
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

/// The phone whose question has this tag.
pub fn device_of_tag(tag: &str) -> Option<DeviceId> {
    let (device, _) = tag.split_once('.')?;
    DeviceId::parse(device).ok()
}
