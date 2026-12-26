//! A phone gives its call to somebody else (`REFER`, RFC 3515), or joins two of its calls. Whether
//! it can, and what becomes of everybody, is up to the exchange.
//!
//! As soon as the exchange has taken it, the phone hears that it is done (`NOTIFY`), and its own
//! part of the call ends. Whether anybody answers is not its business any more: a call that nobody
//! takes comes back as a new one.

use std::time::Duration;

use types::{Cause, Dialled, LegId, SignalEvent, limits};

use crate::{
    Path,
    dialog::contact,
    leg::{Context, Leg, named},
    message::{Echo, Method, Request},
    transaction::{Key, RequestSent},
};

/// Where a phone wants its call to go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wish {
    pub to: Dialled,
    /// Its other call.
    pub joining: Option<LegId>,
    /// Whether it wants a `NOTIFY` (RFC 4488).
    pub wants_news: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Transfers {
    last: Option<Refer>,
    /// Our `BYE` has to wait until the phone has replied to our `NOTIFY`. Some phones show a
    /// transfer that is done as one that has failed if the call ends first.
    bye_waits: bool,
}

/// The last `REFER`.
#[derive(Debug, Clone)]
struct Refer {
    key: Key,
    cseq: u32,
    wants_news: bool,
    reply: Reply,
}

#[derive(Debug, Clone)]
enum Reply {
    /// The exchange has until then.
    Waits { echo: Echo, until: Duration },
    /// It goes out again when the request comes again.
    Said(Box<[u8]>),
}

impl Transfers {
    fn is_waiting(&self) -> bool {
        self.next_due().is_some()
    }

    pub fn next_due(&self) -> Option<Duration> {
        match self.last.as_ref()?.reply {
            Reply::Waits { until, .. } => Some(until),
            Reply::Said(_) => None,
        }
    }

    pub fn bytes(&self) -> usize {
        self.last.as_ref().map_or(0, |last| match &last.reply {
            Reply::Waits { echo, .. } => echo.bytes(),
            Reply::Said(reply) => reply.len(),
        })
    }

    /// Only after the end, where nothing waits.
    pub fn forget(&mut self) {
        self.last = None;
    }
}

impl Leg {
    /// Whether this is a copy of its last `REFER`.
    pub fn has_referred_with(&self, request: &Key) -> bool {
        let last = self.transfers.last.as_ref();
        last.is_some_and(|last| last.key == *request)
    }

    /// As long as the exchange has not said anything, the phone has to wait as well.
    pub fn refer_came_again(&mut self, path: Path, cx: &mut Context<'_>) {
        self.heard_from(path);
        if let Some(last) = &self.transfers.last
            && let Reply::Said(reply) = &last.reply
        {
            cx.out.packets.push((path, reply.to_vec()));
        }
    }

    /// The error in `wish` is the code of the reply. Then the exchange hears nothing of it, and the
    /// call goes on.
    pub fn refer(
        &mut self,
        path: Path,
        request: &Request,
        wish: Result<Wish, u16>,
        cx: &mut Context<'_>,
    ) {
        self.heard_from(path);
        if self.transfers.is_waiting() {
            self.reply(self.not_now(), path, request, cx);
            return;
        }
        let can_go = self.is_connected() && self.knows_our_answer(cx);
        let wish = wish.and_then(|wish| can_go.then_some(wish).ok_or(self.not_now()));
        let until = cx.now.saturating_add(limits::TRANSFER_REPLY_WITHIN);
        self.transfers.last = Some(Refer {
            key: Key::new(request, path),
            cseq: request.cseq,
            wants_news: wish.as_ref().is_ok_and(|wish| wish.wants_news),
            reply: Reply::Waits {
                echo: request.echo.clone(),
                until,
            },
        });
        match wish {
            Ok(Wish { to, joining, .. }) => {
                let leg = self.id;
                let transfer = SignalEvent::Transfer { leg, to, joining };
                cx.out.events.push(transfer);
            }
            Err(code) => self.answer_refer(code, cx),
        }
    }

    /// What the exchange says to it.
    ///
    /// A no is always 403. With 404 or 481, a phone may give up the whole call (RFC 5057, 5.1), and
    /// that goes on as it was.
    pub fn transferred(&mut self, result: Result<(), Cause>, cx: &mut Context<'_>) {
        if !self.transfers.is_waiting() {
            return;
        }
        if result.is_err() {
            self.answer_refer(403, cx);
            return;
        }
        self.answer_refer(202, cx);
        let last = self.transfers.last.as_ref();
        if let Some(cseq) = last.filter(|last| last.wants_news).map(|last| last.cseq) {
            self.notify(cseq, cx);
        }
    }

    /// Does nothing if there is none, or if it has its reply already.
    pub(super) fn answer_refer(&mut self, code: u16, cx: &mut Context<'_>) {
        let allow = self.allow();
        let Some(last) = &mut self.transfers.last else {
            return;
        };
        let Reply::Waits { echo, .. } = &last.reply else {
            return;
        };
        let draft = named(echo.reply(code, &self.tag), self.record).header("Allow", allow);
        let draft = match code {
            202 if last.wants_news => draft.header("Contact", contact(cx.us)),
            202 => draft
                .header("Contact", contact(cx.us))
                .header("Refer-Sub", "false"),
            _ => draft,
        };
        let reply = draft.finish(None);
        last.reply = Reply::Said(reply.as_slice().into());
        cx.out.packets.push((self.path, reply));
    }

    /// Nobody has told us what became of it.
    pub(super) fn refer_is_due(&mut self, cx: &mut Context<'_>) {
        if self.transfers.next_due().is_some_and(|due| due <= cx.now) {
            self.answer_refer(500, cx);
        }
    }

    /// The first and last word about a transfer. `cseq` is the number of its `REFER`.
    fn notify(&mut self, cseq: u32, cx: &mut Context<'_>) {
        self.dialog.cseq = self.dialog.cseq.saturating_add(1);
        let branch = self.next_branch();
        let draft = self
            .dialog
            .draft(&Method::Notify, &branch, self.dialog.cseq, cx.us)
            .header("Contact", contact(cx.us))
            .header("Event", format_args!("refer;id={cseq}"))
            .header("Subscription-State", "terminated;reason=noresource");
        let bytes = draft.finish_with("message/sipfrag;version=2.0", "SIP/2.0 200 OK\r\n");
        let sent = RequestSent::new(cx.now, branch, Method::Notify, self.path, bytes, cx.out);
        self.requests.push(sent.within(limits::TRANSFER_END_WAITS));
    }

    /// Hangs up, or lets a `NOTIFY` do it that is still under way. What is left of the call has to
    /// be small enough for that, or it would be forgotten before its `BYE` has gone out.
    pub(super) fn hang_up_after_news(&mut self, cx: &mut Context<'_>) {
        let mut sent = self.requests.iter();
        let has_news = sent.any(|sent| sent.method == Method::Notify);
        if has_news && self.shrink() {
            self.transfers.bye_waits = true;
        } else {
            self.hang_up(cx);
        }
    }

    /// The phone has replied to our `NOTIFY`, or it had enough time for that.
    pub(super) fn news_is_over(&mut self, cx: &mut Context<'_>) {
        if std::mem::take(&mut self.transfers.bye_waits) {
            self.hang_up(cx);
        }
    }

    /// The phone has hung up by itself.
    pub(super) fn forget_news(&mut self) {
        self.transfers.bye_waits = false;
        self.requests.retain(|sent| sent.method != Method::Notify);
    }
}
