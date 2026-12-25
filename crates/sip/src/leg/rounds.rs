//! What both sides agree on after a call has begun: to hold it, to go on, or to sound different.
//! Each round is an `INVITE` of its own, and either side can begin one, but there is only one at a
//! time (section 14 of RFC 3261).

use std::{collections::VecDeque, time::Duration};

use types::{Gone, Maker, OfferId, Presence, Random, Rejection, Sdp, Side, SignalEvent, limits};

use crate::{
    Path,
    dialog::{Dialog, contact},
    leg::{Cancel, Context, Invite, Leg, named},
    message::{Content, Method, Request, Response},
    transaction::{GIVE_UP, InviteReceived, InviteSent, Key},
};

#[derive(Debug, Clone, Default)]
pub struct Rounds {
    /// The last one that began. `None`: only the `INVITE` that began the call.
    pub now: Option<OfferId>,
    /// How many the phone has begun.
    theirs: u32,
    /// The number of its last `INVITE`.
    their_cseq: Option<u32>,
    /// The code with which that one was turned away before the exchange heard of it.
    turned_away: Option<u16>,
    /// In that one, the phone asked for our offer. Its answer comes in the `ACK`.
    is_late: bool,
    /// What the exchange wants to offer as soon as it can, and since when.
    waiting: VecDeque<(OfferId, Sdp, Duration)>,
}

impl Rounds {
    pub fn they_begin(&mut self, request: &Request) -> OfferId {
        let (by, n) = (Side::Them, self.theirs);
        self.theirs = self.theirs.saturating_add(1);
        self.their_cseq = Some(request.cseq);
        self.turned_away = None;
        self.is_late = request.content == Content::Nothing;
        OfferId { by, n }
    }

    /// The round whose answer the `ACK` has to bring.
    pub fn wants_answer(&self) -> Option<OfferId> {
        let (by, n) = (Side::Them, 0);
        let first = OfferId { by, n };
        self.is_late.then(|| self.now.unwrap_or(first))
    }

    pub fn forget_waiting(&mut self) {
        self.waiting = VecDeque::new();
    }

    pub fn bytes(&self) -> usize {
        let room = size_of::<(OfferId, Sdp, Duration)>();
        let one = |sdp: &Sdp| room + sdp.as_str().len();
        self.waiting.iter().map(|(_, sdp, _)| one(sdp)).sum()
    }
}

impl Leg {
    // What the exchange wants.

    /// Goes out as soon as nothing else is under way. The exchange hears within about `GIVE_UP` how
    /// it ended, also if most of that has passed before its turn.
    pub fn offer(&mut self, id: OfferId, sdp: Sdp, cx: &mut Context<'_>) {
        if !self.is_open() {
            return;
        }
        if self.rounds.now.is_some() && self.is_theirs_waiting() {
            let wait = self.wait_after_crossing(cx.random);
            self.rejected(id, Rejection::Crossed { wait }, cx);
        } else if self.rounds.waiting.len() >= limits::ROUNDS_WAITING {
            self.rejected(id, Rejection::TooOften, cx);
        } else {
            self.rounds.waiting.push_back((id, sdp, cx.now));
        }
    }

    pub fn accept(&mut self, id: OfferId, sdp: &Sdp, cx: &mut Context<'_>) {
        if self.is_open() && self.rounds.now == Some(id) {
            self.say_yes(None, sdp, cx);
        }
    }

    /// The call goes on as it was.
    pub fn reject(&mut self, id: OfferId, why: Rejection, cx: &mut Context<'_>) {
        if self.is_open() && self.rounds.now == Some(id) {
            // Not 408 or 481. With those, a phone gives up the whole call.
            let code = match why {
                Rejection::NotAcceptable => 488,
                Rejection::Crossed { .. } => 491,
                Rejection::NoReply | Rejection::TooOften => self.not_now(),
            };
            self.say_no(code, cx);
        }
    }

    /// Sends what has waited, if its turn has come. Belongs at the end of every step.
    pub fn go_on(&mut self, cx: &mut Context<'_>) {
        let is_done = match &self.invite {
            Invite::Received(invite) => invite.is_done(),
            Invite::Sent(invite) => invite.is_done(),
        };
        if !self.is_open() {
            return;
        }
        match self.cut_off {
            // It can still come back, and is asked then.
            Some(cut_off) if !cut_off.is_over => {}
            Some(_) => {
                if std::mem::take(&mut self.must_ask) {
                    self.asked(Presence::Gone, cx);
                }
            }
            None => {
                if (is_done || self.is_asked_outside) && std::mem::take(&mut self.must_ask) {
                    self.send_question(cx);
                }
            }
        }
        if !is_done {
            return;
        }
        let (id, sdp, waited) = loop {
            let Some((id, sdp, since)) = self.rounds.waiting.pop_front() else {
                return;
            };
            let waited = cx.now.saturating_sub(since);
            if waited < GIVE_UP {
                break (id, sdp, waited);
            }
            self.rejected(id, Rejection::NoReply, cx);
        };
        self.dialog.cseq = self.dialog.cseq.saturating_add(1);
        let (cseq, branch) = (self.dialog.cseq, self.next_branch());
        let draft = self
            .dialog
            .draft(&Method::Invite, &branch, cseq, cx.us)
            .header("Contact", contact(cx.us))
            .header("Allow", self.allow());
        let request = named(draft, self.record).finish(Some(&sdp));
        let invite = InviteSent::new(cx.now, branch, cseq, cx.us, self.path, request, cx.out);
        self.invite = Invite::Sent(invite.after(cx.now, waited));
        self.rounds.now = Some(id);
        self.cancel = Cancel::No;
    }

    fn send_question(&mut self, cx: &mut Context<'_>) {
        let branch = self.next_branch();
        let draft = if self.is_asked_outside {
            let name = format!("{}-outside", self.tag);
            Dialog::outside(&name, &self.dialog.target, self.branches, cx.us)
                .question(&branch, cx.us)
        } else {
            self.dialog.cseq = self.dialog.cseq.saturating_add(1);
            let cseq = self.dialog.cseq;
            self.dialog.draft(&Method::Options, &branch, cseq, cx.us)
        };
        self.send(branch, Method::Options, draft, cx);
    }

    // What the phone wants.

    pub(super) fn offered(&mut self, path: Path, request: &Request, cx: &mut Context<'_>) {
        let key = Key::new(request, path);
        if self.key == Some(key) {
            self.came_again(path, cx);
            return;
        }
        if let Some(code) = self.turns_away(request) {
            self.reply(code, path, request, cx);
            return;
        }
        self.knows_our_answer(cx);
        let id = self.rounds.they_begin(request);
        self.rounds.now = Some(id);
        self.dialog.move_to(request.contact().ok());
        self.key = Some(key);
        self.invited_from = path;
        self.invite = Invite::Received(InviteReceived::new(request));
        self.trying(cx);
        let (leg, sdp) = (self.id, request.content.sdp());
        cx.out.events.push(SignalEvent::Offered { leg, id, sdp });
        // As in `offer`. If one went out after this round, it would undo what this round changes.
        if !self.rounds.waiting.is_empty() {
            let wait = self.wait_after_crossing(cx.random);
            for (id, ..) in std::mem::take(&mut self.rounds.waiting) {
                self.rejected(id, Rejection::Crossed { wait }, cx);
            }
        }
    }

    /// The code for an `INVITE` that the exchange does not hear of. A copy of it gets the same one,
    /// also when it comes so late that we could take it by now.
    fn turns_away(&mut self, request: &Request) -> Option<u16> {
        if !self.is_open() {
            return Some(481);
        }
        let last = self.rounds.their_cseq;
        if last.is_some_and(|last| request.cseq <= last) {
            let code = self.rounds.turned_away;
            let code = code.filter(|_| last == Some(request.cseq));
            return Some(code.unwrap_or(self.not_now()));
        }
        let code = match &self.invite {
            Invite::Sent(invite) if !invite.is_done() => 491,
            Invite::Received(invite) if invite.is_waiting() => self.not_now(),
            // We do not know yet what the phone answers to our offer.
            Invite::Received(invite) if invite.is_accepted() && self.rounds.is_late => {
                self.not_now()
            }
            _ if matches!(request.content, Content::Other(_)) => 415,
            _ => return None,
        };
        self.rounds.their_cseq = Some(request.cseq);
        self.rounds.turned_away = Some(code);
        Some(code)
    }

    fn is_theirs_waiting(&self) -> bool {
        matches!(&self.invite, Invite::Received(invite) if invite.is_waiting())
    }

    pub(super) fn round_answered(
        &mut self,
        id: OfferId,
        response: &Response,
        cx: &mut Context<'_>,
    ) {
        if response.to_tag != self.dialog.their_tag {
            return;
        }
        let was_over = matches!(&self.invite, Invite::Sent(invite) if invite.is_done());
        self.dialog.move_to(response.contact.as_deref());
        let dialog = self.dialog.clone();
        self.confirm(&dialog, response, cx);
        if !was_over {
            self.agreed(id, response.content.sdp(), cx);
        }
    }

    pub(super) fn round_refused(&mut self, id: OfferId, code: u16, cx: &mut Context<'_>) {
        match code {
            // The phone does not know this call any more.
            481 if self.is_help_under_way() => self.all_rejected(id, Rejection::NoReply, cx),
            481 => {
                self.gone(Gone::Lost, cx);
                self.hang_up(cx);
            }
            // With the last two, the phone has a trouble that is not about what we offer.
            491 | 500 | 503 => {
                let wait = self.wait_after_crossing(cx.random);
                self.all_rejected(id, Rejection::Crossed { wait }, cx);
            }
            408 => self.rejected(id, Rejection::NoReply, cx),
            _ => self.rejected(id, Rejection::NotAcceptable, cx),
        }
    }

    /// With what the other side has answered. Without that, nothing is agreed.
    pub(super) fn agreed(&mut self, id: OfferId, sdp: Option<Sdp>, cx: &mut Context<'_>) {
        let leg = self.id;
        match sdp {
            Some(sdp) if self.is_open() => {
                cx.out.events.push(SignalEvent::Accepted { leg, id, sdp });
            }
            Some(_) => {}
            None => self.rejected(id, Rejection::NotAcceptable, cx),
        }
    }

    pub(super) fn rejected(&mut self, id: OfferId, why: Rejection, cx: &mut Context<'_>) {
        if self.is_open() {
            let leg = self.id;
            cx.out.events.push(SignalEvent::Rejected { leg, id, why });
        }
    }

    /// This one, and those that wait behind it. They would meet the same fate at once.
    pub(super) fn all_rejected(&mut self, id: OfferId, why: Rejection, cx: &mut Context<'_>) {
        self.rejected(id, why, cx);
        for (id, ..) in std::mem::take(&mut self.rounds.waiting) {
            self.rejected(id, why, cx);
        }
    }

    /// As section 14.1 of RFC 3261 says. Whoever has named the call waits longer, so both do not
    /// meet again.
    fn wait_after_crossing(&self, random: &mut dyn Random) -> Duration {
        let mut bytes = [0; 2];
        random.fill(&mut bytes);
        let some = u64::from(u16::from_be_bytes(bytes));
        let hundredths = match self.id.maker {
            Maker::Exchange => 210 + some % 191,
            Maker::Signalling => some % 201,
        };
        Duration::from_millis(10 * hundredths)
    }
}
