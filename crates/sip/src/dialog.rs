//! What the two ends of a call know of each other, as in section 12 of RFC 3261.

use std::{net::SocketAddr, time::Duration};

use crate::{
    host,
    message::{Draft, Method, Response},
};

/// How we write to the other end of a call.
#[derive(Debug, Clone)]
pub struct Dialog {
    pub call_id: Box<str>,
    /// Our `From`, with our tag.
    pub ours: Box<str>,
    /// Our `To`, which has their tag in it if they called us.
    pub theirs: Box<str>,
    pub their_tag: Option<Box<str>>,
    /// The tag of who answered, if we called them.
    pub answer_tag: Option<Box<str>>,
    /// Whom our requests name. They are sent to where the phone has signed in, or to the server of
    /// the line, all the same.
    pub target: Box<str>,
    pub routes: Vec<Box<str>>,
    /// The number of our last request.
    pub cseq: u32,
}

/// Our `ACK` for a 200. It goes out again when the 200 does.
#[derive(Debug, Clone)]
pub struct Ack {
    /// After that, the phone does not repeat its 200 any more.
    pub until: Duration,
    /// The number of the `INVITE`.
    pub cseq: u32,
    /// Who sent the 200.
    pub tag: Option<Box<str>>,
    pub message: Box<[u8]>,
}

impl Dialog {
    /// For a question to somebody outside of every call. `name` stands in it for us, and nothing
    /// else may have it.
    pub fn outside(name: &str, uri: &str, cseq: u32, us: SocketAddr) -> Self {
        let host = host(us);
        Self {
            call_id: format!("{name}@{host}").into(),
            ours: format!("<sip:rusterisk@{host}>;tag={name}").into(),
            theirs: format!("<{uri}>").into(),
            their_tag: None,
            answer_tag: None,
            target: uri.into(),
            routes: Vec::new(),
            cseq,
        }
    }

    /// Whether somebody is there. For one outside of every call (RFC 3261, 11.1).
    pub fn question(&self, branch: &str, us: SocketAddr) -> Draft {
        self.draft(&Method::Options, branch, self.cseq, us)
            .header("Contact", contact(us))
            .header("Accept", "application/sdp")
    }

    pub fn bytes(&self) -> usize {
        let tags = [&self.their_tag, &self.answer_tag].into_iter().flatten();
        let texts = [&self.call_id, &self.ours, &self.theirs, &self.target];
        let texts = texts.into_iter().chain(tags).map(|text| text.len());
        let routes = self.routes.iter();
        let routes = routes.map(|route| size_of::<Box<str>>() + route.len());
        texts.chain(routes).sum()
    }

    /// `us`: our address, as the other end knows it.
    pub fn draft(&self, method: &Method, branch: &str, cseq: u32, us: SocketAddr) -> Draft {
        let via = format_args!("SIP/2.0/UDP {us};rport;branch={branch}");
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

    pub fn with_tag_of(&self, response: &Response) -> Self {
        Self {
            their_tag: response.to_tag.clone(),
            answer_tag: response.to_tag.clone(),
            ..self.clone()
        }
    }

    /// What the call is from now on with the phone that sent this 200.
    pub fn answered_by(&self, response: &Response) -> Self {
        let mut dialog = self.with_tag_of(response);
        dialog.move_to(response.contact.as_deref());
        dialog.routes = response.record_route.iter().rev().cloned().collect();
        dialog
    }

    /// With every round, a phone can say anew where it is.
    pub fn move_to(&mut self, contact: Option<&str>) {
        if let Some(contact) = contact {
            self.target = contact.into();
        }
    }
}

/// Every branch of RFC 3261 begins with this.
const BRANCH: &str = "z9hG4bK";

/// Names the leg, so that a reply finds its way back.
pub fn branch(tag: &str, n: u32) -> String {
    format!("{BRANCH}{tag}-{n}")
}

/// The tag of the leg that made this branch.
pub fn tag_of_branch(branch: &str) -> Option<&str> {
    let (tag, _) = branch.strip_prefix(BRANCH)?.rsplit_once('-')?;
    Some(tag)
}

/// Where the other end sends the later requests of a call.
pub fn contact(us: SocketAddr) -> String {
    format!("<sip:rusterisk@{us}>")
}
