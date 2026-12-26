//! A provider can want to have any request of ours signed. The same one goes out once more then,
//! as a new one with a signature (RFC 3261, 22.2). For the exchange nothing begins anew.
//!
//! A leg signs with what its line had when it began, and sends that to where the call went. So a
//! line that has another password or another server by now changes nothing for it, and above all
//! its `BYE` still ends the call. Otherwise that would stay up at the provider, and cost money.

use types::{Lane, limits};

use crate::{
    leg::{Cancel, Context, Invite, Leg},
    lines::signature::{Asked, NotSigned, Signed},
    message::{Draft, Method, Response, Written},
    transaction::RequestSent,
};

/// What a provider thinks of our name and password, as far as a call has shown it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignedCall {
    /// It goes on with a call that had our signature.
    Taken,
    /// It has said this code to our signature.
    Refused(u16),
    /// We could not sign what it wants. The text is ours, so it is safe in a log.
    Impossible(&'static str),
}

/// The branch and the number of a request, and the request itself.
type Again = (Box<str>, u32, Signed);

fn is_challenge(response: &Response) -> bool {
    matches!(response.code, 401 | 407)
}

impl Leg {
    /// The same request with all that the provider wants to have signed. It has not gone out yet.
    fn sign(
        &mut self,
        request: &[u8],
        asked: &mut Asked,
        response: &Response,
        cx: &mut Context<'_>,
    ) -> Result<Again, NotSigned> {
        let branch = self.next_branch();
        let (Some(request), Some(signer)) = (Written::read(request), &mut self.signer) else {
            return Err(NotSigned::Impossible("we have nothing to sign it with"));
        };
        // Higher than all before it, whichever answer it is about.
        let cseq = self.dialog.cseq.max(request.cseq).saturating_add(1);
        let signed = signer.once_more(asked, response, &request, (&branch, cseq), cx.random)?;
        self.dialog.cseq = cseq;
        Ok((branch, cseq, signed))
    }

    /// Sends this request again if the provider only wants to have it signed. Otherwise it comes
    /// back, and the reply means what it says. Nobody may want that of a `CANCEL`.
    pub(super) fn sign_request(
        &mut self,
        mut sent: RequestSent,
        response: &Response,
        cx: &mut Context<'_>,
    ) -> Option<RequestSent> {
        if !is_challenge(response) || sent.method == Method::Cancel {
            return Some(sent);
        }
        let mut asked = std::mem::take(&mut sent.asked);
        let Ok((branch, _, signed)) = self.sign(sent.request(), &mut asked, response, cx) else {
            return Some(sent);
        };
        sent.asked = asked;
        let sent = sent.signed(cx.now, branch, self.path, signed, cx.out);
        self.requests.push(sent);
        None
    }

    /// The same for our last `INVITE`: whether it went out again. The provider has got its `ACK`
    /// already.
    pub(super) fn sign_invite(&mut self, response: &Response, cx: &mut Context<'_>) -> bool {
        let is_wanted = self.is_open() && self.cancel == Cancel::No;
        if !is_challenge(response) || !is_wanted || self.signer.is_none() {
            return false;
        }
        let Invite::Sent(invite) = &mut self.invite else {
            return false;
        };
        // Once it has rung, there is nothing left to sign.
        let Some(request) = invite.request().map(<[u8]>::to_vec) else {
            return false;
        };
        let mut asked = std::mem::take(&mut invite.asked);
        let signed = self.sign(&request, &mut asked, response, cx);
        let signed = signed.and_then(|again| self.short_enough(again));
        let Invite::Sent(invite) = &mut self.invite else {
            return false;
        };
        invite.asked = asked;
        let why = match signed {
            Ok((branch, cseq, signed)) => {
                invite.signed(cx.now, (branch, cseq), self.path, signed, cx.out);
                return true;
            }
            Err(NotSigned::Refused) => SignedCall::Refused(response.code),
            Err(NotSigned::Impossible(why)) => SignedCall::Impossible(why),
        };
        self.signed_call = Some(why).filter(|_| self.rounds.now.is_none());
        false
    }

    /// Most networks carry a longer one as well, if need be in two pieces. That is worth a try only
    /// for a call for help, and for what is about a call that is up.
    fn short_enough(&self, again: Again) -> Result<Again, NotSigned> {
        let is_worth_a_try = self.id.lane == Lane::Emergency || self.rounds.now.is_some();
        match is_worth_a_try || again.2.request.len() <= limits::OWN_REQUEST_BYTES {
            true => Ok(again),
            false => Err(NotSigned::Impossible("that would be too long")),
        }
    }

    /// What the reply to our last `INVITE` says about its signature. A number that nobody may call
    /// can be a 403 as well, so whoever counts this has to look at more than that.
    pub(super) fn look_at_signature(&mut self, code: u16) {
        let Invite::Sent(invite) = &self.invite else {
            return;
        };
        if self.rounds.now.is_some() || invite.is_done() || !invite.asked.is_signed() {
            return;
        }
        self.signed_call = match code {
            // The last two are looked at when it is signed again.
            100 | 401 | 407 => None,
            403 => Some(SignedCall::Refused(code)),
            _ => Some(SignedCall::Taken),
        };
    }

    /// What was signed can be long. After the end only our `BYE` matters, and that has all it needs
    /// in itself. The parts that go last could still help if the provider asks once more.
    pub(super) fn forget_signed(&mut self) {
        let is_small = |leg: &Self| leg.bytes() <= limits::ENDED_BYTES;
        if !is_small(self)
            && let Invite::Sent(invite) = &mut self.invite
        {
            invite.forget_signatures();
        }
        for nonces in [1, 0] {
            if !is_small(self)
                && let Some(signer) = &mut self.signer
            {
                signer.keep_nonces(nonces);
            }
            if !is_small(self) {
                self.requests.iter_mut().for_each(|it| it.asked.forget());
            }
        }
    }

    /// An `ACK` has the signatures of its `INVITE` (RFC 3261, 22.1).
    pub(super) fn with_signatures(&self, mut ack: Draft) -> Draft {
        if let Invite::Sent(invite) = &self.invite {
            for signature in invite.signatures() {
                let (name, value) = signature.header();
                ack = ack.header(name, value);
            }
        }
        ack
    }

    /// Somebody has said yes to our `INVITE` from before it was signed. That would be a second call,
    /// unless it is the one that we are talking to.
    pub(super) fn answered_unsigned(&mut self, response: &Response, cx: &mut Context<'_>) {
        let is_ours = self.is_connected() && self.dialog.their_tag == response.to_tag;
        let mut dialog = self.dialog.answered_by(response);
        self.acknowledge(&dialog, response, cx);
        if !is_ours {
            self.dialog.cseq = self.dialog.cseq.saturating_add(1);
            dialog.cseq = self.dialog.cseq;
            self.send_bye(&dialog, cx);
        }
    }
}
