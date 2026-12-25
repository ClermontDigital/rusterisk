//! Signs each line in at its provider, and asks those that do not sign in whether somebody is
//! there.
//!
//! It goes round by round. In each, one address after another is asked until one replies, and only
//! one thing is open at a time. A provider can say no in many ways, and none of them makes us ask
//! again without a wait: after a few wrong passwords some shut an address out, and with it the
//! calls for help.

mod tended;

use std::{collections::BTreeMap, mem, net::IpAddr, time::Duration};

use link::Trunk;
use types::{Random, TrunkId, TrunkState};

use self::tended::Tended;
use super::{Places, signature::Signer};
use crate::{
    Out, Path, Settings, dialog::tag_of_branch, leg::SignedCall, message::Response,
    provider::SeenAt,
};

/// Between the first messages of two lines.
const APART: Duration = Duration::from_millis(200);

/// All lines of the site.
#[derive(Debug, Default)]
pub struct Upkeep {
    lines: BTreeMap<TrunkId, Tended>,
    /// Those that are gone, or are another line now, and only sign out.
    leaving: Vec<Tended>,
}

/// What a step works with.
pub struct Around<'a> {
    pub now: Duration,
    pub settings: &'a Settings,
    pub places: &'a mut Places,
    pub random: &'a mut dyn Random,
    pub out: &'a mut Out,
}

/// How a line is, for the status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineLook {
    pub line: TrunkId,
    pub state: TrunkState,
    /// When it changed to this, counted from the start.
    pub since: Duration,
    pub seen_at: SeenAt,
    pub signed_in_elsewhere: bool,
    /// It would sign in, but this machine may not.
    pub held_back: bool,
    pub why_failed: Option<Box<str>>,
    /// The addresses that its name has and that its networks lack.
    pub unlisted: Vec<IpAddr>,
}

impl Upkeep {
    /// The first rounds have no time yet, because the clock has not begun. So `due` is called at
    /// once.
    pub fn new(lines: &[Trunk], random: &mut dyn Random) -> Self {
        let mut tended = |line: &Trunk| (line.id, Tended::new(line, &mut *random));
        Self {
            lines: lines.iter().map(&mut tended).collect(),
            leaving: Vec::new(),
        }
    }

    /// All lines of the site. What has not changed goes on as it was. A line that has changed is
    /// asked at once, and one that is somebody else now signs out first, as does one that is gone.
    pub fn set_lines(&mut self, lines: &[Trunk], cx: &mut Around<'_>) {
        let mut before = mem::take(&mut self.lines);
        for line in lines {
            let mut goes_on = None;
            if let Some(mut known) = before.remove(&line.id) {
                match known.changes_to(line) {
                    true => goes_on = Some(known),
                    false => self.leaves(known, cx),
                }
            }
            let tended = || Tended::new(line, &mut *cx.random);
            self.lines.insert(line.id, goes_on.unwrap_or_else(tended));
        }
        for gone in before.into_values() {
            self.leaves(gone, cx);
        }
        self.begin(cx.now);
    }

    /// The first round of each line has its time from here on, a little apart from the others.
    fn begin(&mut self, now: Duration) {
        let mut at = now;
        for line in self.lines.values_mut() {
            if line.is_new() {
                at = at.saturating_add(APART);
                line.begins(at);
            }
        }
    }

    fn leaves(&mut self, mut line: Tended, cx: &mut Around<'_>) {
        if line.sign_out(cx) {
            self.leaving.push(line);
        }
    }

    /// The engine stops. The provider hears of it, so that it can send calls somewhere else. Nothing
    /// signs in after that.
    pub fn stop(&mut self, cx: &mut Around<'_>) {
        for line in mem::take(&mut self.lines).into_values() {
            self.leaves(line, cx);
        }
    }

    /// Those that still wait for the reply to their last message.
    pub fn leaving(&self) -> impl Iterator<Item = TrunkId> {
        self.leaving.iter().map(Tended::id)
    }

    /// Our own address is another one now, so a provider that sends calls to the old one has to hear
    /// of the new one.
    pub fn moved(&mut self, now: Duration, settings: &Settings) {
        for line in self.lines.values_mut() {
            line.moved(now, settings);
        }
    }

    /// The settings say something else now about whether lines may sign in.
    pub fn may_sign_in(&mut self, now: Duration) {
        let mut at = now;
        for line in self.lines.values_mut() {
            if line.wants_to_sign_in() && !line.is_waiting() {
                at = at.saturating_add(APART);
                line.begins(at);
            }
        }
    }

    /// It is known now where the server of this line is.
    pub fn has_address(&mut self, now: Duration, line: TrunkId) {
        if let Some(line) = self.lines.get_mut(&line) {
            line.has_address(now);
        }
    }

    /// Something has come in a call on this line. That is as good as the reply to a question.
    pub fn heard(&mut self, now: Duration, line: TrunkId, out: &mut Out) {
        if let Some(line) = self.lines.get_mut(&line) {
            line.heard(now, out);
        }
    }

    /// What a call on this line signs with. `None`: nothing, or nobody knows the password.
    pub fn signer(&self, line: TrunkId) -> Option<Signer> {
        self.lines.get(&line)?.signer().cloned()
    }

    /// Whether an ordinary call may go out on this line. While the provider refuses our name and
    /// password, each one would be one more wrong password.
    pub fn takes_calls(&self, now: Duration, line: TrunkId) -> bool {
        let line = self.lines.get(&line);
        line.is_none_or(|line| line.takes_calls(now))
    }

    /// The provider has said what it thinks of the signature of a call on this line.
    pub fn has_looked(
        &mut self,
        line: TrunkId,
        signer: &Signer,
        what: SignedCall,
        cx: &mut Around<'_>,
    ) {
        if let Some(line) = self.lines.get_mut(&line) {
            line.has_looked(signer, what, cx);
        }
    }

    /// Whether this is the reply to something that was sent here.
    pub fn replied(&mut self, path: Path, response: &Response, cx: &mut Around<'_>) -> bool {
        let Some(name) = tag_of_branch(&response.branch) else {
            return false;
        };
        let mut lines = self.lines.values_mut().chain(&mut self.leaving);
        let line = lines.find(|line| line.is_named(name));
        let is_ours = line.is_some_and(|line| line.replied(path, response, cx));
        self.leaving.retain(Tended::is_waiting);
        is_ours
    }

    pub fn due(&mut self, cx: &mut Around<'_>) {
        self.begin(cx.now);
        for line in self.lines.values_mut().chain(&mut self.leaving) {
            line.due(cx);
        }
        self.leaving.retain(Tended::is_waiting);
    }

    pub fn next_due(&self) -> Option<Duration> {
        let lines = self.lines.values().map(Tended::next_due);
        let leaving = self.leaving.iter().map(Tended::next_due);
        lines.chain(leaving).min()
    }

    pub fn look(&self, settings: &Settings, places: &Places) -> Vec<LineLook> {
        let lines = self.lines.values();
        lines
            .filter_map(|line| line.look(settings, places))
            .collect()
    }
}
