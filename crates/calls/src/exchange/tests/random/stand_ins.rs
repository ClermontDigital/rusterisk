//! `crates/sip` and `crates/sound` as those two promise to be, with the phones behind them. They
//! stop the test when the exchange asks for something that it must not ask for.
//!
//! What a phone says about its sound is a list of codecs, the best first, each of them one digit. A
//! `?` makes it useless. Behind the `/` is who says it and how often it has said something.

use super::*;

pub type Lanes<T> = [VecDeque<T>; 2];

pub fn index(lane: Lane) -> usize {
    usize::from(lane == Lane::Ordinary)
}

pub fn lane(leg: LegId) -> usize {
    index(leg.lane)
}

/// All that anyone can do.
const ALL: &str = "809";

fn codecs(sdp: &Sdp) -> &str {
    sdp.as_str().split('/').next().unwrap()
}

/// What the first can do and the second as well.
fn both(first: &str, second: &str) -> String {
    first.chars().filter(|it| second.contains(*it)).collect()
}

/// A leg as sip has it, and what the phone thinks.
#[derive(Debug)]
pub struct SipLeg {
    pub state: State,
    /// What was said in the first message, by the phone or by us.
    offer: Option<Sdp>,
    /// What the phone has said about its sound while it rang.
    early: Option<Sdp>,
    /// The number of its next offer.
    theirs: u32,
    pub round: Option<Round>,
    waiting: VecDeque<(OfferId, Sdp)>,
    /// The last thing that both have agreed on: ours and theirs, and who has offered.
    pub agreed: Option<(Sdp, Sdp, Side)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Calls,
    IsCalled,
    Talks,
}

/// There is only one at a time.
#[derive(Debug)]
pub enum Round {
    /// The phone waits for our answer, or for our offer.
    Theirs {
        id: OfferId,
        sdp: Option<Sdp>,
    },
    /// It has got the offer that it wanted.
    Late {
        id: OfferId,
        ours: Sdp,
    },
    Ours {
        id: OfferId,
        ours: Sdp,
    },
}

impl Round {
    /// What the phone has offered.
    pub fn theirs(&self) -> Option<Sdp> {
        match self {
            Self::Theirs { sdp, .. } => sdp.clone(),
            Self::Late { .. } | Self::Ours { .. } => None,
        }
    }
}

/// How a phone answers an offer.
#[derive(Debug, Clone, Copy)]
pub enum Reply {
    Yes {
        can: &'static str,
        all: bool,
    },
    No,
    /// It has just made an offer itself.
    Cross,
    /// Nothing comes from there any more.
    Silent,
}

#[derive(Default)]
pub struct Sip {
    pub legs: BTreeMap<LegId, SipLeg>,
    pub says: Lanes<SignalEvent>,
    /// For each `Check` on its way: the legs that the exchange knew when it wrote the list.
    known: Lanes<BTreeSet<LegId>>,
    /// These make room for a call for help.
    leaves: BTreeSet<LegId>,
    /// These want to transfer their call and have heard nothing yet.
    pub transfers: BTreeSet<LegId>,
    said: u32,
}

impl Sip {
    fn say(&mut self, event: SignalEvent, leg: LegId) {
        self.says[lane(leg)].push_back(event);
    }

    /// Something that nobody has said before.
    fn text(&mut self, codecs: &str) -> Sdp {
        self.said += 1;
        sdp(&format!("{codecs}/phone {}", self.said))
    }

    /// What a phone says to the first offer. If it can do nothing of that, it says so in a way that
    /// is of no use to anyone.
    fn first_answer(&mut self, leg: LegId, can: &str) -> Sdp {
        let offered = self.legs[&leg].offer.as_ref().unwrap();
        match both(can, codecs(offered)).as_str() {
            "" => self.text("?"),
            both => self.text(both),
        }
    }

    pub fn call(&mut self, leg: LegId, from: Caller, dialled: Dialled, can: Option<&str>) {
        let offer = can.map(|can| self.text(can));
        let new = SipLeg {
            state: State::Calls,
            offer: offer.clone(),
            early: None,
            theirs: 1,
            round: None,
            waiting: VecDeque::new(),
            agreed: None,
        };
        self.legs.insert(leg, new);
        let is_at_home = matches!(from, Caller::Device(_)) && !leg.n.is_multiple_of(3);
        let event = SignalEvent::Called {
            leg,
            record: record_of(leg),
            address: whence(&from, place("101", 1).address),
            from,
            is_at_home,
            dialled,
            unknown: None,
            shown: None,
            sdp: offer,
        };
        self.say(event, leg);
    }

    fn ring(&mut self, leg: LegId, early: Option<&str>) {
        let early = early.map(|can| self.first_answer(leg, can));
        let it = self.legs.get_mut(&leg).unwrap();
        it.early = early.clone().or(it.early.take());
        self.say(SignalEvent::Rings { leg, early }, leg);
    }

    /// `None`: it says nothing about its sound now, and may have done so before.
    pub fn answer(&mut self, leg: LegId, can: Option<&str>) {
        let sdp = can.map(|can| self.first_answer(leg, can));
        let it = self.legs.get_mut(&leg).unwrap();
        it.state = State::Talks;
        let answer = sdp.clone().or(it.early.take());
        it.agreed = answer.map(|answer| (it.offer.take().unwrap(), answer, Side::Us));
        self.say(SignalEvent::Answered { leg, sdp }, leg);
    }

    pub fn end(&mut self, leg: LegId, event: SignalEvent) {
        self.legs.remove(&leg);
        self.transfers.remove(&leg);
        self.say(event, leg);
    }

    /// The phone wants something else, or our offer. It has to wait until nothing is under way.
    pub fn offer(&mut self, leg: LegId, can: Option<&str>, again: bool) {
        let last = self.legs[&leg].agreed.clone().map(|(_, theirs, _)| theirs);
        let new = can.map(|can| self.text(can));
        let sdp = last.filter(|_| again).or(new);
        let it = self.legs.get_mut(&leg).unwrap();
        let id = OfferId {
            by: Side::Them,
            n: it.theirs,
        };
        it.theirs += 1;
        it.round = Some(Round::Theirs {
            id,
            sdp: sdp.clone(),
        });
        self.say(SignalEvent::Offered { leg, id, sdp }, leg);
    }

    /// Someone does something with the phone of this leg, or at the other end of this line, if that
    /// is possible now.
    pub fn touch(&mut self, leg: LegId, does: Does) {
        let it = &self.legs[&leg];
        let is_free = it.round.is_none();
        match (does, it.state) {
            (Does::Ring { early }, State::IsCalled) => self.ring(leg, early),
            (Does::Answer { can }, State::IsCalled) => self.answer(leg, can),
            (Does::Refuse(why), State::IsCalled) => {
                let code = match why {
                    Refusal::Busy => 486,
                    Refusal::Declined => 603,
                    Refusal::NoCodec => 488,
                    Refusal::Unavailable => 503,
                    _ => 0,
                };
                self.end(leg, SignalEvent::Refused { leg, code, why });
            }
            (Does::End(why), _) => self.end(leg, SignalEvent::Gone { leg, why }),
            (Does::Offer { can, again }, State::Talks) if is_free => self.offer(leg, can, again),
            (Does::Reply(reply), State::Talks) => {
                self.reply(leg, reply);
            }
            (Does::TakeBack, State::Talks) => self.take_back(leg),
            // Nobody has this number.
            (Does::Transfer, State::Talks) => self.transfer(leg, "555", None),
            _ => {}
        }
    }

    /// Whoever is called says no more than that the call has arrived.
    pub fn has_arrived(&mut self, leg: LegId) {
        if self.legs[&leg].state == State::IsCalled {
            self.say(SignalEvent::Trying { leg }, leg);
        }
    }

    /// There is one at a time.
    pub fn transfer(&mut self, leg: LegId, to: &str, joining: Option<LegId>) {
        let is_up = self.legs[&leg].state == State::Talks;
        if is_up && self.transfers.insert(leg) {
            let to = Dialled::parse(to).unwrap();
            self.say(SignalEvent::Transfer { leg, to, joining }, leg);
        }
    }

    fn take_back(&mut self, leg: LegId) {
        let it = self.legs.get_mut(&leg).unwrap();
        if let Some(Round::Theirs { id, .. }) = it.round {
            it.round = None;
            let why = Rejection::NoReply;
            self.say(SignalEvent::Rejected { leg, id, why }, leg);
            self.go_on(leg);
        }
    }

    /// Says whether there was something to reply to.
    pub fn reply(&mut self, leg: LegId, reply: Reply) -> bool {
        let it = self.legs.get_mut(&leg).unwrap();
        let (id, ours) = match &it.round {
            Some(Round::Late { id, ours } | Round::Ours { id, ours }) => (*id, ours.clone()),
            _ => return false,
        };
        let can = match reply {
            // It takes the offer, and nobody can use what it says.
            Reply::Yes { can: "?", .. } => "?".to_owned(),
            Reply::Yes { can, all } => {
                let both = both(codecs(&ours), can);
                let most = if all { both.len() } else { 1 };
                both.chars().take(most).collect()
            }
            _ => String::new(),
        };
        let why = match reply {
            Reply::Cross if id.by == Side::Us => {
                let wait = Duration::from_millis(1500);
                Rejection::Crossed { wait }
            }
            Reply::Silent if id.by == Side::Us => Rejection::NoReply,
            _ => Rejection::NotAcceptable,
        };
        it.round = None;
        if can.is_empty() {
            self.say(SignalEvent::Rejected { leg, id, why }, leg);
        } else {
            let sdp = self.text(&can);
            let it = self.legs.get_mut(&leg).unwrap();
            it.agreed = Some((ours, sdp.clone(), Side::Us));
            self.say(SignalEvent::Accepted { leg, id, sdp }, leg);
        }
        self.go_on(leg);
        true
    }

    fn go_on(&mut self, leg: LegId) {
        let it = self.legs.get_mut(&leg).unwrap();
        if it.round.is_none()
            && let Some((id, ours)) = it.waiting.pop_front()
        {
            it.round = Some(Round::Ours { id, ours });
        }
    }

    /// The order for that goes in the lane of the calls for help. Here, every lane is as fast as it
    /// likes, so a list that was written after the order can arrive before it.
    pub fn has_to_make_room(&mut self, leg: LegId) {
        self.leaves.insert(leg);
    }

    /// The exchange has written a list of the legs in this lane.
    pub fn is_checked(&mut self, which: Lane) {
        let is_new = |leg: &LegId| {
            let mut says = self.says[lane(*leg)].iter();
            says.any(|it| matches!(it, SignalEvent::Called { leg: new, .. } if new == leg))
        };
        let here = self.legs.keys().filter(|leg| leg.lane == which);
        let known = here.filter(|leg| !is_new(leg) && !self.leaves.contains(leg));
        let known = known.copied().collect();
        self.known[usize::from(which == Lane::Ordinary)].push_back(known);
    }

    pub fn does(&mut self, order: SignalOrder) {
        match order {
            SignalOrder::Call { leg, sdp, .. } => {
                let new = SipLeg {
                    state: State::IsCalled,
                    offer: Some(sdp),
                    early: None,
                    theirs: 0,
                    round: None,
                    waiting: VecDeque::new(),
                    agreed: None,
                };
                assert!(self.legs.insert(leg, new).is_none());
            }
            // Its own news about the end of this leg may be on the way.
            SignalOrder::End { leg, .. } => {
                self.legs.remove(&leg);
                self.transfers.remove(&leg);
            }
            SignalOrder::TransferResult { leg, .. } => {
                let has_asked = self.transfers.remove(&leg);
                assert!(has_asked || !self.legs.contains_key(&leg), "{leg:?}");
            }
            SignalOrder::Check { lane: which, legs } => {
                for leg in &legs {
                    if !self.legs.contains_key(leg) {
                        let (leg, why) = (*leg, Gone::Broken);
                        self.say(SignalEvent::Gone { leg, why }, leg);
                    }
                }
                let known = &mut self.known[usize::from(which == Lane::Ordinary)];
                for leg in known.pop_front().unwrap() {
                    let is_here = self.legs.contains_key(&leg);
                    assert!(
                        !is_here || legs.contains(&leg),
                        "{leg:?} is not on the list"
                    );
                }
            }
            SignalOrder::Answer { leg, sdp, .. } => {
                let Some(it) = self.legs.get_mut(&leg) else {
                    return;
                };
                assert_eq!(it.state, State::Calls);
                it.state = State::Talks;
                match it.offer.take() {
                    Some(offer) => it.agreed = Some((sdp, offer, Side::Them)),
                    None => it.round = Some(Round::Late { id: T0, ours: sdp }),
                }
                self.say(SignalEvent::Confirmed { leg }, leg);
            }
            SignalOrder::Offer { leg, id, sdp } => {
                let Some(it) = self.legs.get_mut(&leg) else {
                    return;
                };
                assert_eq!(it.state, State::Talks);
                if let Some(Round::Theirs { .. }) = it.round {
                    let wait = Duration::from_millis(2500);
                    let why = Rejection::Crossed { wait };
                    self.say(SignalEvent::Rejected { leg, id, why }, leg);
                } else {
                    it.waiting.push_back((id, sdp));
                    self.go_on(leg);
                }
            }
            SignalOrder::Accept { leg, id, sdp } => {
                if let Some(it) = self.legs.get_mut(&leg)
                    && let Some(Round::Theirs {
                        id: known,
                        sdp: said,
                    }) = &it.round
                    && *known == id
                {
                    match said.clone() {
                        Some(said) => {
                            it.agreed = Some((sdp, said, Side::Them));
                            it.round = None;
                        }
                        None => it.round = Some(Round::Late { id, ours: sdp }),
                    }
                    self.go_on(leg);
                }
            }
            SignalOrder::Reject { leg, id, .. } => {
                if let Some(it) = self.legs.get_mut(&leg)
                    && let Some(Round::Theirs { id: known, .. }) = &it.round
                    && *known == id
                {
                    it.round = None;
                    self.go_on(leg);
                }
            }
            // Whatever comes of it, that alone ends no call for help.
            SignalOrder::Ask { leg } => {
                if self.legs.contains_key(&leg) {
                    self.said += 1;
                    let phone = match self.said % 4 {
                        0 => Presence::Replied,
                        1 => Presence::Outside,
                        2 => Presence::Gone,
                        _ => Presence::Mute,
                    };
                    self.say(SignalEvent::Asked { leg, phone }, leg);
                }
            }
            SignalOrder::Progress { .. } | SignalOrder::LetThrough { .. } => {}
        }
    }
}

#[derive(Debug, Default)]
pub struct SoundLeg {
    has_failed: bool,
    is_line: bool,
    /// The lowest numbers that a round of ours and one of theirs can have.
    next: [u32; 2],
    round: Option<Heard>,
    before: Option<Heard>,
    /// The one before that. It counts again if the phone did not get our last answer.
    earlier: Option<Heard>,
    /// The offer that nobody could use. An answer to it can be ordered before the exchange knows.
    refused: Option<OfferId>,
    pub joined: Option<LegId>,
    /// It has to play something, and has said that this can begin.
    plays: bool,
    is_ready: bool,
    /// Whoever called has our answer, which is said once.
    has_started: bool,
    /// Whether the phone sends and hears, as the exchange was told last.
    way: Option<(bool, bool)>,
}

#[derive(Debug)]
struct Heard {
    id: OfferId,
    offer_by: Side,
    ours: Option<Sdp>,
    theirs: Option<Sdp>,
    /// The phone goes by a later answer that was of no use.
    is_left: bool,
}

impl Heard {
    fn is_agreed(&self) -> bool {
        self.ours.is_some() && self.theirs.is_some()
    }

    fn answer(&self) -> Option<&Sdp> {
        match self.offer_by {
            Side::Us => self.theirs.as_ref(),
            Side::Them => self.ours.as_ref(),
        }
    }
}

impl SoundLeg {
    fn begin(&mut self, id: OfferId, offer_by: Side) -> &mut Heard {
        let next = &mut self.next[usize::from(id.by == Side::Them)];
        assert!(id.n >= *next, "{id:?} was there before");
        *next = id.n + 1;
        assert!(
            self.round.as_ref().is_none_or(Heard::is_agreed),
            "{id:?} begins before the last one is over"
        );
        assert!(id.by == Side::Them || offer_by == Side::Us);
        self.earlier = self.before.take();
        self.before = self.round.take();
        self.round.insert(Heard {
            id,
            offer_by,
            ours: None,
            theirs: None,
            is_left: false,
        })
    }

    fn go_on(&mut self, id: OfferId, offer_by: Side) -> &mut Heard {
        let round = self.round.as_mut();
        let round = round.filter(|it| (it.id, it.offer_by) == (id, offer_by));
        round.expect("this round is not open")
    }

    pub fn has_agreed(&self) -> bool {
        self.agreed_last().is_some()
    }

    fn agreed_last(&self) -> Option<&Heard> {
        let mut rounds = self.round.iter().chain(&self.before);
        rounds.find(|round| round.is_agreed())
    }

    fn withdraw(&mut self, id: OfferId) {
        let is_this = |round: &Heard| round.id == id;
        if self.round.as_ref().is_some_and(is_this) {
            self.round = self.before.take();
            self.before = self.earlier.take();
        } else if self.before.as_ref().is_some_and(is_this) {
            self.before = self.earlier.take();
        }
    }

    /// What the phone does with its sound by its last words that count. Now and then one holds the
    /// call, in one of the two ways.
    fn says_way(&self) -> Option<(bool, bool)> {
        let theirs = self.agreed_last()?.theirs.as_ref()?;
        let n = theirs
            .as_str()
            .rsplit(' ')
            .next()
            .and_then(|n| n.parse().ok());
        Some(match n.unwrap_or(0) % 5_u32 {
            1 => (true, false),
            2 => (false, false),
            _ => (true, true),
        })
    }

    /// A line that speaks while it does not listen has its own music.
    fn holds(&self) -> bool {
        self.way
            .is_some_and(|(sends, hears)| !(hears || self.is_line && sends))
    }

    /// What the phone has said last, agreed or not.
    fn can(&self) -> Option<String> {
        let mut rounds = self.round.iter().chain(&self.before);
        let theirs = rounds.find_map(|round| round.theirs.as_ref());
        theirs.map(|sdp| codecs(sdp).to_owned())
    }

    /// What both can do, as the last answer says. Before that, what the phone has said.
    fn takes(&self) -> Option<String> {
        let answer = self.agreed_last().and_then(Heard::answer);
        let answer = answer.map(|sdp| codecs(sdp).to_owned());
        answer.or_else(|| self.can())
    }

    /// Whether the phone need not hear what the other one has said.
    fn suits(&self, other: &Self) -> bool {
        let is_in = |one: &str, other: &str| one.chars().all(|it| other.contains(it));
        let agreed = self.agreed_last().filter(|round| !round.is_left);
        let (Some(_), Some(takes)) = (agreed, self.takes()) else {
            return false;
        };
        let is_waiting = other.round.as_ref().is_some_and(|it| it.ours.is_none());
        if is_waiting {
            other.can().is_some_and(|can| is_in(&takes, &can))
        } else {
            let known = other.takes();
            known.is_some_and(|known| is_in(&takes, &known) && is_in(&known, &takes))
        }
    }

    /// Ours, theirs, and who has offered.
    pub fn agreed(&self) -> Option<(Sdp, Sdp, Side)> {
        let round = self.round.as_ref()?;
        Some((round.ours.clone()?, round.theirs.clone()?, round.offer_by))
    }
}

#[derive(Default)]
pub struct Sound {
    pub legs: BTreeMap<LegId, SoundLeg>,
    pub says: Lanes<SoundEvent>,
    pub said: u32,
    /// It tells the exchange who holds a call.
    pub tells_who_holds: bool,
}

impl Sound {
    /// Of two who talk, one hears music if the other one holds the call, and only then.
    pub fn check_music(&self, call: &Call) {
        if !call.is_joined() {
            return;
        }
        let is_ordinary = call.lane() == Lane::Ordinary;
        let legs: Vec<_> = call.parties().map(|it| &self.legs[&it.leg.id]).collect();
        let [one, other] = legs[..] else {
            panic!("{legs:?}");
        };
        for (one, other) in [(one, other), (other, one)] {
            let hears_music = is_ordinary && other.holds() && !one.holds();
            assert_eq!(one.plays, hears_music, "{one:?} {other:?}");
        }
    }

    pub fn fails(&mut self, leg: LegId) {
        let it = self.legs.get_mut(&leg).unwrap();
        if !it.has_failed {
            it.has_failed = true;
            self.says[lane(leg)].push_back(SoundEvent::Failed { leg });
        }
    }

    fn text(&mut self, codecs: &str) -> Sdp {
        self.said += 1;
        sdp(&format!("{codecs}/ours {}", self.said))
    }

    /// Says whether it could do that.
    pub fn does(&mut self, order: SoundOrder) -> bool {
        let leg = order.leg();
        let is_good = self.carry_out(order);
        if let Some(leg) = leg.filter(|_| self.tells_who_holds)
            && let Some(it) = self.legs.get_mut(&leg)
            && !it.has_failed
            && let Some(way) = it.says_way()
            && it.way.replace(way).unwrap_or((true, true)) != way
        {
            let (sends, hears) = way;
            self.says[lane(leg)].push_back(SoundEvent::Direction { leg, sends, hears });
        }
        if let Some(leg) = leg
            && let Some(it) = self.legs.get_mut(&leg)
            && it.plays
            && !it.has_failed
        {
            // A phone hears nothing before both have agreed.
            let has_agreed = it.has_agreed();
            let was_ready = std::mem::replace(&mut it.is_ready, has_agreed);
            if it.is_ready && !was_ready {
                self.says[lane(leg)].push_back(SoundEvent::Ready { leg });
            }
        }
        is_good
    }

    fn carry_out(&mut self, order: SoundOrder) -> bool {
        let (leg, id, done) = match order {
            SoundOrder::Open { leg, kind, .. } => {
                let new = SoundLeg {
                    is_line: matches!(kind, SoundKind::Trunk { .. }),
                    ..SoundLeg::default()
                };
                assert!(self.legs.insert(leg, new).is_none());
                return true;
            }
            SoundOrder::Close { leg } => {
                assert!(self.legs.remove(&leg).is_some());
                for it in self.legs.values_mut() {
                    if it.joined == Some(leg) {
                        it.joined = None;
                    }
                }
                return true;
            }
            SoundOrder::Check { lane: which, legs } => {
                let here = self.legs.keys().filter(|leg| leg.lane == which);
                assert!(here.eq(&legs), "the list is wrong: {legs:?}");
                for leg in legs {
                    if self.legs[&leg].has_failed {
                        self.says[lane(leg)].push_back(SoundEvent::Failed { leg });
                    }
                }
                return true;
            }
            SoundOrder::Join { a, b } => {
                for (one, other) in [(a, b), (b, a)] {
                    let it = self.legs.get_mut(&one).unwrap();
                    it.joined = Some(other);
                    it.plays = false;
                }
                return true;
            }
            SoundOrder::Withdraw { leg, id } => {
                self.legs.get_mut(&leg).unwrap().withdraw(id);
                return true;
            }
            SoundOrder::Play { leg, .. } | SoundOrder::TakeMessage { leg } => {
                let it = self.legs.get_mut(&leg).unwrap();
                it.plays = true;
                it.is_ready = false;
                return true;
            }
            SoundOrder::Silence { leg } => {
                self.legs.get_mut(&leg).unwrap().plays = false;
                return true;
            }
            SoundOrder::Start { leg } => {
                let it = self.legs.get_mut(&leg).unwrap();
                assert!(!it.has_started, "{leg:?} has started before");
                it.has_started = true;
                return true;
            }
            SoundOrder::MakeAnswer { leg, id, .. } if self.legs[&leg].refused == Some(id) => {
                return true;
            }
            order => {
                let (SoundOrder::MakeOffer { leg, id, .. }
                | SoundOrder::MakeAnswer { leg, id, .. }
                | SoundOrder::TakeOffer { leg, id, .. }
                | SoundOrder::TakeAnswer { leg, id, .. }) = &order
                else {
                    panic!("{order:?}");
                };
                let (leg, id) = (*leg, *id);
                if self.legs[&leg].has_failed {
                    return true;
                }
                if let SoundOrder::TakeAnswer { sdp, .. } = &order
                    && self.legs[&leg].is_line
                {
                    return self.takes_from_line(leg, id, sdp.clone());
                }
                (leg, id, self.round(leg, id, order))
            }
        };
        let is_good = done.is_ok();
        let event = match done {
            Ok(None) => return true,
            Ok(Some(sdp)) => SoundEvent::Ours { leg, id, sdp },
            Err(why) => {
                self.legs.get_mut(&leg).unwrap().withdraw(id);
                match why {
                    Some(why) => SoundEvent::Unusable { leg, id, why },
                    None => SoundEvent::NoNews { leg, id },
                }
            }
        };
        self.says[lane(leg)].push_back(event);
        is_good
    }

    /// A line can say something before it answers, and something else when it does. What is of no
    /// use changes nothing: our first offer stays open, and what was agreed still counts. If it was
    /// they who began, nothing more comes, and that is the end of it.
    fn takes_from_line(&mut self, leg: LegId, id: OfferId, sdp: Sdp) -> bool {
        let it = self.legs.get_mut(&leg).unwrap();
        let has_agreed = it.has_agreed();
        let round = it.round.as_mut().filter(|round| round.id == id);
        let Some(round) = round else {
            self.fails(leg);
            return false;
        };
        let ours = round.ours.as_ref().expect("we have offered nothing");
        let is_good = !both(codecs(&sdp), codecs(ours)).is_empty();
        let event = if is_good {
            round.theirs = Some(sdp);
            round.is_left = false;
            SoundEvent::Agreed { leg, id }
        } else {
            if round.theirs.is_some() {
                round.is_left = true;
            } else if has_agreed || id.by == Side::Them {
                it.withdraw(id);
                if let Some(last) = &mut it.round {
                    last.is_left = true;
                }
            }
            let why = Unusable::Malformed;
            SoundEvent::Unusable { leg, id, why }
        };
        self.says[lane(leg)].push_back(event);
        is_good
    }

    /// `Err`: the round is over. Without a reason, there was no need for it.
    fn round(
        &mut self,
        leg: LegId,
        id: OfferId,
        order: SoundOrder,
    ) -> Result<Option<Sdp>, Option<Unusable>> {
        let other = |like: Option<LegId>| {
            let like = self.legs.get(&like?);
            like.filter(|it| !it.has_failed)
        };
        let is_useless = |sdp: &Sdp| codecs(sdp).contains('?');
        match order {
            SoundOrder::MakeOffer { like, .. } => {
                let like = other(like);
                let is_idle = like.is_some_and(|like| self.legs[&leg].suits(like));
                let text = like.and_then(SoundLeg::can);
                let text = self.text(&text.unwrap_or_else(|| ALL.to_owned()));
                let it = self.legs.get_mut(&leg).unwrap();
                let round = it.begin(id, Side::Us);
                if is_idle && id.by == Side::Us {
                    return Err(None);
                }
                round.ours = Some(text.clone());
                Ok(Some(text))
            }
            SoundOrder::TakeOffer { sdp, .. } => {
                let it = self.legs.get_mut(&leg).unwrap();
                let round = it.begin(id, Side::Them);
                if is_useless(&sdp) {
                    it.refused = Some(id);
                    return Err(Some(Unusable::Malformed));
                }
                round.theirs = Some(sdp);
                Ok(None)
            }
            SoundOrder::MakeAnswer { like, .. } => {
                let like = other(like).and_then(SoundLeg::takes);
                let it = self.legs.get_mut(&leg).unwrap();
                let round = it.go_on(id, Side::Them);
                let offered = codecs(round.theirs.as_ref().unwrap()).to_owned();
                let like = like.unwrap_or_else(|| offered.clone());
                let mut before = round.ours.clone();
                if before.is_none()
                    && let Some(last) = &it.before
                {
                    before = last.answer().cloned();
                }
                let before = before.map_or(String::new(), |sdp| codecs(&sdp).to_owned());
                // All that both can do, and first what they do already.
                let both = both(&both(&before, &like), &offered) + &both(&like, &offered);
                let mut text = String::new();
                for codec in both.chars() {
                    if !text.contains(codec) {
                        text.push(codec);
                    }
                }
                if text.is_empty() {
                    return Err(Some(Unusable::NoCommonCodec));
                }
                let text = self.text(&text);
                let it = self.legs.get_mut(&leg).unwrap();
                it.go_on(id, Side::Them).ours = Some(text.clone());
                Ok(Some(text))
            }
            SoundOrder::TakeAnswer { sdp, .. } => {
                let it = self.legs.get_mut(&leg).unwrap();
                let round = it.go_on(id, Side::Us);
                let ours = round.ours.as_ref().expect("we have offered nothing");
                assert!(round.theirs.is_none(), "it has answered {id:?} before");
                if is_useless(&sdp) || both(codecs(&sdp), codecs(ours)).is_empty() {
                    if let Some(before) = &mut it.before {
                        before.is_left = true;
                    }
                    return Err(Some(Unusable::Malformed));
                }
                round.theirs = Some(sdp);
                Ok(None)
            }
            other => panic!("{other:?}"),
        }
    }
}

/// The codecs that a phone may send, which are also all that it has to understand.
pub fn speaks((ours, theirs, offer_by): &(Sdp, Sdp, Side)) -> BTreeSet<char> {
    let answer = match offer_by {
        Side::Us => theirs,
        Side::Them => ours,
    };
    codecs(answer).chars().collect()
}
