//! All legs, their ports, and who hears whom.

use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    net::{IpAddr, SocketAddr},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
    time::Duration,
};

use sealed::{Asked, Door, Failed, Got, Identity, Words, stun};
use types::{
    Lane, LegId, Net, Now, OfferId, Random, Sdp, SoundEvent, SoundKind, SoundOrder, Unusable,
    limits::{APP_SOUND_PORT, EMERGENCY_LEGS, LEGS},
};

use crate::{
    clip::{self, Playing},
    complaints::Complaints,
    leg::{Leg, Packet, Problem, Recorded, Stray, Taken, Task, from_the_door},
    rtcp,
    sdp::Direction,
    way::Peer,
};

/// What there is to say after a step of offer and answer.
enum Done {
    Says(Sdp),
    Agrees,
    Nothing,
}

/// How old a leg is when the exchange must know it. A younger one may be newer than its list.
const KNOWN_AFTER: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The address that desk phones send their sound to.
    pub office: IpAddr,
    /// Where we are reached from outside, if that is another address. For lines and for apps.
    pub public: Option<IpAddr>,
    /// Where desk phones may be.
    pub local: Vec<Net>,
    /// The even ones. The port after each of them is for its reports (RTCP). The sound of all apps
    /// comes to `APP_SOUND_PORT` instead. They take a place here all the same, so that there are
    /// never more calls than this machine can have.
    pub ports: Vec<u16>,
    /// What apps are told in place of `APP_SOUND_PORT`. Only in tests it is another one.
    pub app_port: u16,
}

impl Settings {
    /// Of this machine.
    fn addresses(&self) -> impl Iterator<Item = IpAddr> {
        [Some(self.office), self.public].into_iter().flatten()
    }
}

/// What came of one call to `Sound`. The caller empties it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Out {
    /// The port to send from, where to, and what.
    pub packets: Vec<Packet>,
    pub events: Vec<SoundEvent>,
    /// For whoever writes messages down.
    pub recorded: Vec<Recorded>,
}

/// Every phone that is in a call, and the way between them.
///
/// Each `Open` is followed by one `Close`. Until then a leg keeps its port, even if it has failed
/// and is not in the table any more.
pub struct Sound {
    settings: Settings,
    local: Arc<[Net]>,
    /// All addresses of this machine that we have heard of beside those of the settings.
    others: Vec<IpAddr>,
    /// All together.
    ours: Arc<[IpAddr]>,
    random: Box<dyn Random>,
    /// Behind a pointer, because each packet takes two of them out and puts them back.
    legs: HashMap<LegId, Box<Leg>>,
    ports: Ports,
    /// When something is due for which leg. One for each in the table.
    timers: BTreeSet<(Duration, LegId)>,
    /// About addresses of lines that are not in their networks.
    strays: Complaints,
    /// What apps and browsers know us by. `None`: there are none.
    identity: Option<Arc<Identity>>,
    /// Which app asks for its way under which name.
    names: HashMap<String, LegId>,
    /// Whose packets come from an address outside. An app has shown there that it knows its call.
    /// A router can give the same address to the next one, so there can be more of them. The first
    /// one counts, and that is the one that was the last to answer from there.
    places: HashMap<SocketAddr, Vec<LegId>>,
}

impl Sound {
    pub fn new(settings: Settings, random: Box<dyn Random>) -> Self {
        clip::prepare();
        Self {
            local: settings.local.as_slice().into(),
            others: Vec::new(),
            ours: settings.addresses().collect(),
            ports: Ports::new(&settings.ports),
            settings,
            random,
            legs: HashMap::new(),
            timers: BTreeSet::new(),
            strays: Complaints::default(),
            identity: None,
            names: HashMap::new(),
            places: HashMap::new(),
        }
    }

    /// So that apps and browsers can take part as well.
    #[must_use]
    pub fn with_apps(mut self, identity: Arc<Identity>) -> Self {
        self.identity = Some(identity);
        self
    }

    /// How many legs of this lane can be open at once with these ports.
    pub fn room(ports: &[u16], lane: Lane) -> usize {
        Ports::new(ports).room(lane)
    }

    /// Our address outside is another one now. Legs that are open keep the one that they have named.
    pub fn public(&mut self, address: Option<IpAddr>) {
        self.settings.public = address;
        self.update_ours();
    }

    /// Which addresses this machine has now, such as one in a VPN. The two in the settings count in
    /// any case. No line can be at one of ours, whatever it names and whatever its list says, or our
    /// sound could come to a port of another call.
    pub fn machine(&mut self, addresses: impl IntoIterator<Item = IpAddr>) {
        self.others = addresses.into_iter().collect();
        self.update_ours();
    }

    fn update_ours(&mut self) {
        let others = self.others.iter().copied();
        self.ours = self.settings.addresses().chain(others).collect();
        for leg in self.legs.values_mut() {
            leg.peer.is_not_at(&self.ours);
        }
    }

    /// `port` is ours. The packet is changed in place.
    pub fn received(
        &mut self,
        now: Now,
        port: u16,
        from: SocketAddr,
        packet: &mut [u8],
        out: &mut Out,
    ) {
        let now = now.since_start;
        if port == APP_SOUND_PORT {
            return self.received_from_app(now, from, packet, out);
        }
        // Sound comes to the even ports and reports to the odd ones.
        let is_report = port % 2 == 1;
        let Some(leg) = self.ports.leg(port & !1) else {
            return;
        };
        // Nothing of an app comes to the port that is kept for it, and what does is not sealed.
        if self.door_of(leg).is_some() {
            return;
        }
        match is_report {
            true => self.takes_report(now, leg, from, packet, out),
            false => self.takes(now, leg, from, packet, out),
        }
    }

    fn takes_report(
        &mut self,
        now: Duration,
        leg: LegId,
        from: SocketAddr,
        packet: &[u8],
        out: &mut Out,
    ) {
        self.step(leg, None, out, |leg, _, _| {
            leg.take_report(now, from, packet);
        });
    }

    /// A packet of sound.
    fn takes(
        &mut self,
        now: Duration,
        leg: LegId,
        from: SocketAddr,
        packet: &mut [u8],
        out: &mut Out,
    ) {
        let other = self.legs.get(&leg).and_then(|leg| leg.joined);
        self.step(leg, other, out, |leg, other, out| {
            let was_quiet = leg.is_quiet;
            let frame = leg.take(now, from, packet);
            // Before anything that it says, or the exchange would hear a key of somebody silent.
            if was_quiet && !leg.is_quiet {
                out.events.push(SoundEvent::FirstSound { leg: leg.id });
            }
            if let Some(frame) = frame {
                match leg.records(now, &frame, packet) {
                    Some(Taken::Sound(recorded)) => out.recorded.push(recorded),
                    Some(Taken::Key(digit)) => {
                        out.events.push(SoundEvent::Digit { leg: leg.id, digit });
                    }
                    None => {}
                }
                if let Some(other) = other {
                    out.packets.extend(other.send(now, &frame, packet));
                }
            }
        });
    }

    /// Everything of all apps comes to one port. Which call it is for says the name in a question,
    /// and after that the address.
    fn received_from_app(
        &mut self,
        now: Duration,
        from: SocketAddr,
        packet: &mut [u8],
        out: &mut Out,
    ) {
        if stun::is_stun(packet) {
            let leg = sealed::named(packet).and_then(|name| self.names.get(name));
            if let Some(leg) = leg.copied() {
                self.is_asked(now, leg, from, packet, out);
            } else if sealed::is_answer(packet) {
                self.is_answered(now, from, packet, out);
            }
            return;
        }
        let legs = self.places.get(&from);
        let Some(leg) = legs.and_then(|legs| legs.first()).copied() else {
            return;
        };
        let got = self.step(leg, None, out, |leg, _, out| {
            leg.opens(now, from, packet, &mut out.packets)
        });
        match got {
            Some(Ok(Got::Sound(length))) => {
                if let Some(packet) = packet.get_mut(..length) {
                    self.takes(now, leg, from, packet, out);
                }
            }
            Some(Ok(Got::Report(length))) => {
                if let Some(packet) = packet.get(..length) {
                    self.takes_report(now, leg, from, packet, out);
                }
            }
            Some(got) => self.is_sealed(now, leg, got, out),
            None => {}
        }
    }

    /// An app wants to know whether it reaches us from there. If the question is not signed with
    /// the password of this call, there is no reply.
    fn is_asked(
        &mut self,
        now: Duration,
        leg: LegId,
        from: SocketAddr,
        packet: &[u8],
        out: &mut Out,
    ) {
        let mut fresh = stun::Id::default();
        self.random.fill(&mut fresh);
        let asked = self.step(leg, None, out, |leg, _, out| {
            let mut replies = Vec::new();
            let door = leg.door_mut()?;
            let asked = door.asked(now, from, packet, fresh, &mut replies);
            out.packets.extend(replies.into_iter().map(from_the_door));
            asked
        });
        if let Some(Asked { gone }) = asked.flatten() {
            let legs = self.places.entry(from).or_default();
            if !legs.contains(&leg) {
                legs.push(leg);
            }
            if let Some(gone) = gone {
                self.is_not_at(leg, gone);
            }
        }
    }

    /// Somebody is at an address that we have asked. If the address was that of another call before,
    /// it is not any more.
    fn is_answered(&mut self, now: Duration, from: SocketAddr, packet: &[u8], out: &mut Out) {
        let legs = self.places.get(&from).cloned().unwrap_or_default();
        for (at, id) in legs.into_iter().enumerate() {
            let is_there = self.step(id, None, out, |leg, _, _| {
                let door = leg.door_mut();
                door.is_some_and(|door| door.answered(now, from, packet))
            });
            if is_there == Some(true) {
                if let Some(legs) = self.places.get_mut(&from).and_then(|it| it.get_mut(..=at)) {
                    legs.rotate_right(1);
                }
                // What it was to hear has waited for this.
                self.begins(now, id, out);
                return;
            }
        }
    }

    fn is_not_at(&mut self, leg: LegId, address: SocketAddr) {
        if let Some(legs) = self.places.get_mut(&address) {
            legs.retain(|it| *it != leg);
            if legs.is_empty() {
                self.places.remove(&address);
            }
        }
    }

    /// What has come of a step of the handshake.
    fn is_sealed(&mut self, now: Duration, leg: LegId, got: Result<Got, Failed>, out: &mut Out) {
        match got {
            // What it was to hear has waited for this.
            Ok(Got::Ready) => {
                self.begins(now, leg, out);
            }
            Ok(_) => {}
            Err(why) => {
                tracing::warn!(?leg, %why, "the sound of an app has no keys, so it ends");
                self.ends(leg, out);
            }
        }
    }

    fn door_of(&self, leg: LegId) -> Option<&Door> {
        self.legs.get(&leg)?.door()
    }

    /// An app asks for its call under the name that our SDP has told it.
    fn learns_names(&mut self, leg: LegId) {
        let Some(door) = self.legs.get(&leg).and_then(|leg| leg.door()) else {
            return;
        };
        let is_known = |name: &str| self.names.get(name) == Some(&leg);
        if door.names().all(is_known) {
            return;
        }
        let names: Vec<_> = door.names().map(str::to_owned).collect();
        self.names.retain(|_, it| *it != leg);
        self.names.extend(names.into_iter().map(|name| (name, leg)));
    }

    /// Orders for a leg that is closed or has failed are ignored: the exchange may not know yet.
    pub fn order(&mut self, now: Now, order: SoundOrder, out: &mut Out) {
        let about = order.leg();
        self.carry_out(now, order, out);
        // Both may have agreed with it.
        if let Some(leg) = about {
            self.learns_names(leg);
            let stray = self.begins(now.since_start, leg, out);
            if let Some(stray) = stray {
                self.tell_of(now.since_start, leg, stray);
                if stray.is_used {
                    let address = stray.address;
                    out.events.push(SoundEvent::Unlisted { leg, address });
                }
            }
        }
    }

    /// Everything that waits until both have agreed, if they have.
    fn begins(&mut self, now: Duration, leg: LegId, out: &mut Out) -> Option<Stray> {
        let stray = self.step(leg, None, out, |leg, _, out| {
            leg.begins_to_listen(now);
            leg.begins_to_fill(now);
            if leg.begins_to_play(now) {
                out.events.push(SoundEvent::Ready { leg: leg.id });
            }
            leg.stray.take()
        });
        stray.flatten()
    }

    fn carry_out(&mut self, now: Now, order: SoundOrder, out: &mut Out) {
        match order {
            SoundOrder::Open { leg, kind, wait } => match self.peer(kind) {
                Some((ours, peer)) => self.open(now, leg, (ours, peer, wait), out),
                None => self.refuse(leg, "there are no apps here", out),
            },
            SoundOrder::MakeOffer { leg, id, like } => {
                self.round(leg, id, like, out, |leg, like| {
                    leg.make_offer(id, like).map(Done::Says)
                });
            }
            SoundOrder::MakeAnswer { leg, id, like } => {
                self.round(leg, id, like, out, |leg, like| {
                    let answer = leg.make_answer(id, like)?;
                    Ok(answer.map_or(Done::Nothing, Done::Says))
                });
            }
            SoundOrder::TakeOffer { leg, id, sdp } => {
                let is_app = self.door_of(leg).is_some();
                let fresh = is_app.then(|| Words::new(&mut *self.random));
                self.round(leg, id, None, out, |leg, _| {
                    leg.take_offer(id, &sdp, fresh).map(|()| Done::Nothing)
                });
            }
            SoundOrder::TakeAnswer { leg, id, sdp } => {
                self.round(leg, id, None, out, |leg, _| {
                    leg.take_answer(id, &sdp)?;
                    // The exchange connects a line by this, and a phone when it has answered.
                    Ok(match leg.is_line() {
                        true => Done::Agrees,
                        false => Done::Nothing,
                    })
                });
            }
            SoundOrder::Withdraw { leg, id } => self.round(leg, id, None, out, |leg, _| {
                leg.withdraw(id);
                Ok(Done::Nothing)
            }),
            SoundOrder::Join { a, b } => self.join(a, b, out),
            SoundOrder::Close { leg } => self.close(now, leg, out),
            // So that a test can see what a panic does. A release does not have it.
            #[cfg(any(test, feature = "faults"))]
            SoundOrder::Play { leg, clips, .. } if clips.is_empty() => {
                let other = self.legs.get(&leg).and_then(|leg| leg.joined);
                self.step::<()>(leg, other, out, |_, _, _| panic!("a fault was ordered"));
            }
            SoundOrder::Play { leg, clips, repeat } => match Playing::new(&clips, repeat) {
                Some(playing) => {
                    self.step(leg, None, out, |leg, _, _| leg.play(playing));
                }
                None => self.not_yet(leg, out),
            },
            SoundOrder::Silence { leg } => {
                self.step(leg, None, out, |leg, _, _| leg.stop_playing());
            }
            SoundOrder::TakeMessage { leg } => {
                let is_alone = self.legs.get(&leg).is_none_or(|leg| leg.joined.is_none());
                if is_alone && leg.lane == Lane::Ordinary {
                    self.step(leg, None, out, |leg, _, _| leg.takes_message());
                } else {
                    self.refuse(leg, "nobody can leave a message there", out);
                }
            }
            SoundOrder::Start { leg } => {
                self.step(leg, None, out, |leg, _, _| leg.starts());
            }
            SoundOrder::Apart { leg } => self.not_yet(leg, out),
            SoundOrder::Check { lane, legs } => self.check(now, lane, &legs, out),
        }
    }

    /// The networks of a line that somebody has forgotten to write down are found by this.
    fn tell_of(&mut self, now: Duration, leg: LegId, stray: Stray) {
        let Stray { address, is_used } = stray;
        if let Some(unsaid) = self.strays.add(now) {
            tracing::warn!(
                unsaid,
                ?leg,
                %address,
                is_used,
                "a line wants its sound at an address that is not in its networks, or that no line \
                 can have"
            );
        }
    }

    pub fn due(&mut self, now: Now, out: &mut Out) {
        while let Some((at, id)) = self.timers.first().copied()
            && at <= now.since_start
        {
            // Each of them says first when it is due again, or a panic would come again at once.
            match self.legs.get(&id).map(|leg| leg.next_task().1) {
                Some(Task::Repeat) => self.repeat(now.since_start, id, out),
                Some(Task::Report) => self.report(now, id, out),
                Some(Task::Play) => self.play_on(now, id, out),
                Some(Task::Fill) => self.fill(now, id, out),
                Some(Task::Listen) => self.listen(now, id, out),
                None => {
                    self.timers.pop_first();
                }
            }
        }
    }

    fn repeat(&mut self, now: Duration, leg: LegId, out: &mut Out) {
        let got = self.step(leg, None, out, |leg, _, out| {
            leg.repeats(now, &mut out.packets)
        });
        match got {
            Some(got) => self.is_sealed(now, leg, got, out),
            // It has panicked, and would do so again at once.
            None if self.legs.contains_key(&leg) => {
                self.fail(leg, "its handshake has panicked", out);
            }
            None => {}
        }
    }

    fn report(&mut self, now: Now, leg: LegId, out: &mut Out) {
        let mut random = [0; 2];
        self.random.fill(&mut random);
        let next = now.since_start + rtcp::wait(u16::from_be_bytes(random));
        self.step(leg, None, out, |leg, _, out| {
            leg.report_at = next;
            out.packets.extend(leg.report(now, false));
        });
    }

    fn play_on(&mut self, now: Now, leg: LegId, out: &mut Out) {
        self.step(leg, None, out, |leg, _, out| {
            let (packet, is_over) = leg.play_on(now.since_start);
            out.packets.extend(packet);
            if is_over {
                out.events.push(SoundEvent::Played { leg: leg.id });
            }
        });
    }

    fn fill(&mut self, now: Now, leg: LegId, out: &mut Out) {
        self.step(leg, None, out, |leg, _, out| {
            out.packets.extend(leg.fill(now.since_start));
        });
    }

    fn listen(&mut self, now: Now, leg: LegId, out: &mut Out) {
        self.step(leg, None, out, |leg, _, out| {
            if let Some(since) = leg.listen(now.since_start) {
                out.events.push(SoundEvent::Quiet { leg: leg.id, since });
            }
        });
    }

    /// When to call `due`, counted from the start.
    pub fn next_due(&self) -> Option<Duration> {
        self.timers.first().map(|(at, _)| *at)
    }

    /// Who that is, and which address of ours it is told. `None` for an app if there are none.
    fn peer(&mut self, kind: SoundKind) -> Option<(IpAddr, Peer)> {
        let (office, local) = (self.settings.office, Arc::clone(&self.local));
        let public = self.settings.public.unwrap_or(office);
        match kind {
            SoundKind::Desk { signed_in_from } => {
                let signed_in_from = signed_in_from.to_canonical();
                let peer = Peer::Desk {
                    signed_in_from,
                    local,
                };
                Some((office, peer))
            }
            SoundKind::Trunk {
                networks,
                emergency,
                inside,
            } => {
                let peer = Peer::Line {
                    networks,
                    is_emergency: emergency,
                    ours: Arc::clone(&self.ours),
                    local,
                };
                Some((if inside { office } else { public }, peer))
            }
            SoundKind::App { browser_at } => {
                let door = Door::new(self.identity.as_ref()?, Words::new(&mut *self.random));
                let is_here = |at: IpAddr| self.local.iter().any(|net| net.contains(at));
                let (ours, also) = match browser_at.map(|at| at.to_canonical()) {
                    // Its page has come to it on the same way.
                    Some(at) if is_here(at) => (office, None),
                    Some(_) => (public, None),
                    // An app can be anywhere, and tries both.
                    None => (public, (office != public).then_some(office)),
                };
                let door = Box::new(door);
                Some((ours, Peer::App { door, also }))
            }
        }
    }

    fn open(
        &mut self,
        now: Now,
        id: LegId,
        (ours, peer, waits): (IpAddr, Peer, bool),
        out: &mut Out,
    ) {
        if self.ports.legs().any(|leg| leg == id) {
            return self.refuse(id, "it is open already", out);
        }
        let as_urgent = self.ports.legs().filter(|leg| leg.lane == id.lane);
        if as_urgent.count() >= self.ports.room(id.lane) {
            return self.fail(id, "there are too many", out);
        }
        let Some(port) = self.ports.take(id, now.since_start) else {
            return self.fail(id, "no port is free", out);
        };
        let port = match &peer {
            Peer::App { .. } => self.settings.app_port,
            Peer::Desk { .. } | Peer::Line { .. } => port,
        };
        let mut leg = Leg::new(now.since_start, id, (ours, port), peer, &mut *self.random);
        if waits {
            leg.waits();
        }
        self.timers.insert((leg.next_task().0, id));
        self.legs.insert(id, Box::new(leg));
    }

    fn close(&mut self, now: Now, leg: LegId, out: &mut Out) {
        self.step(leg, None, out, |leg, _, out| {
            out.packets.extend(leg.report(now, true));
        });
        self.remove(leg);
        self.ports.give_back(leg);
    }

    /// Compares our legs with those of the exchange, because an order or an event can get lost. A
    /// leg that it does not know ends, in every kind of call: nobody else could close it.
    fn check(&mut self, now: Now, lane: Lane, known: &[LegId], out: &mut Out) {
        for leg in known {
            if !self.legs.contains_key(leg) {
                out.events.push(SoundEvent::Failed { leg: *leg });
            }
        }
        let known: HashSet<&LegId> = known.iter().collect();
        let forgotten = self.ports.used.values().filter(|(leg, since)| {
            let age = now.since_start.saturating_sub(*since);
            leg.lane == lane && age > KNOWN_AFTER && !known.contains(leg)
        });
        let forgotten: Vec<LegId> = forgotten.map(|(leg, _)| *leg).collect();
        for leg in forgotten {
            tracing::error!(?leg, "the exchange does not know this leg, so it ends");
            self.close(now, leg, out);
        }
    }

    /// Does one step of offer and answer, which may give something to say. If it fails, the round
    /// is over, and what was agreed before the step stays, also in this round. A step that does not
    /// fit changes nothing.
    fn round(
        &mut self,
        leg: LegId,
        id: OfferId,
        like: Option<LegId>,
        out: &mut Out,
        work: impl FnOnce(&mut Leg, Option<&Leg>) -> Result<Done, Problem>,
    ) {
        let known = self.legs.get(&leg);
        let is_agreed = known.is_some_and(|leg| leg.has_agreed_in(id));
        let done = self.step(leg, like, out, |leg, like, _| {
            let done = work(leg, like.as_deref());
            let has_failed = matches!(done, Err(Problem::Unusable(_) | Problem::NoNews));
            if has_failed && !is_agreed {
                leg.give_up(id);
            }
            leg.follow();
            (done, leg.turned())
        });
        let Some((done, turned)) = done else {
            // After a panic, only legs of an emergency call are still here. For them it is a step
            // that has failed.
            let stays = self.step(leg, None, out, |leg, _, _| {
                if !is_agreed {
                    leg.give_up(id);
                }
                leg.follow();
            });
            if stays.is_some() {
                let why = Unusable::Malformed;
                out.events.push(SoundEvent::Unusable { leg, id, why });
            }
            return;
        };
        match done {
            Ok(Done::Says(sdp)) => out.events.push(SoundEvent::Ours { leg, id, sdp }),
            Ok(Done::Agrees) => out.events.push(SoundEvent::Agreed { leg, id }),
            Ok(Done::Nothing) => {}
            Err(Problem::NoNews) => out.events.push(SoundEvent::NoNews { leg, id }),
            Err(Problem::Unusable(why)) => out.events.push(SoundEvent::Unusable { leg, id, why }),
            Err(Problem::OutOfOrder) => {
                self.refuse(leg, "the round does not fit", out);
                if self.legs.contains_key(&leg) {
                    let why = Unusable::Malformed;
                    out.events.push(SoundEvent::Unusable { leg, id, why });
                }
            }
        }
        if let Some(Direction { sends, hears }) = turned {
            out.events.push(SoundEvent::Direction { leg, sends, hears });
        }
    }

    /// From here on they hear each other, and no clip any more.
    fn join(&mut self, a: LegId, b: LegId, out: &mut Out) {
        let (Some(first), Some(second)) = (self.legs.get(&a), self.legs.get(&b)) else {
            return;
        };
        if a == b {
            return;
        }
        let old = [first.joined, second.joined];
        let is_new = old != [Some(b), Some(a)];
        for old in old.into_iter().flatten().filter(|_| is_new) {
            self.leave(old);
        }
        for (one, other) in [(a, b), (b, a)] {
            self.step(one, None, out, |leg, _, _| {
                leg.stop_playing();
                if is_new {
                    leg.join(other);
                }
            });
        }
    }

    fn leave(&mut self, id: LegId) {
        if let Some(leg) = self.legs.get_mut(&id) {
            leg.joined = None;
        }
    }

    /// From here on it hears nothing and says nothing. After a panic it is out of the table
    /// already, and nobody can know what was in it.
    fn remove(&mut self, id: LegId) {
        self.legs.remove(&id);
        self.timers.retain(|(_, leg)| *leg != id);
        self.names.retain(|_, leg| *leg != id);
        self.places.retain(|_, legs| {
            legs.retain(|leg| *leg != id);
            !legs.is_empty()
        });
        let mut legs = self.legs.values_mut();
        if let Some(other) = legs.find(|leg| leg.joined == Some(id)) {
            other.joined = None;
        }
    }

    fn not_yet(&mut self, leg: LegId, out: &mut Out) {
        if self.legs.contains_key(&leg) {
            self.refuse(leg, "this cannot be done yet", out);
        }
    }

    /// For an order that cannot be done. It ends the leg, because the exchange goes by something
    /// that is not so. But in an emergency call, sound that both have agreed on goes on.
    fn refuse(&mut self, leg: LegId, why: &str, out: &mut Out) {
        let known = self.legs.get(&leg);
        if leg.lane == Lane::Emergency && known.is_some_and(|leg| leg.has_agreed()) {
            tracing::error!(?leg, "an order is left out, and the sound goes on: {why}");
        } else {
            self.fail(leg, why, out);
        }
    }

    fn fail(&mut self, leg: LegId, why: &str, out: &mut Out) {
        tracing::error!(?leg, "the sound of a phone ends: {why}");
        self.ends(leg, out);
    }

    fn ends(&mut self, leg: LegId, out: &mut Out) {
        self.remove(leg);
        out.events.push(SoundEvent::Failed { leg });
    }

    /// Takes the legs that this is about out of the table, works on them and puts them back. `None`
    /// if `id` is gone or the work has panicked. After a panic nothing is sent or said of what the
    /// work had to send or say, its legs have failed, and no other call is touched.
    ///
    /// If one of them is in an emergency call, they go back even then: disturbed sound is better
    /// than none.
    fn step<T>(
        &mut self,
        id: LegId,
        other: Option<LegId>,
        out: &mut Out,
        work: impl FnOnce(&mut Leg, Option<&mut Leg>, &mut Out) -> T,
    ) -> Option<T> {
        let mut leg = self.legs.remove(&id)?;
        let mut other = other.and_then(|other| self.legs.remove(&other));
        let timer = |leg: &Leg| (leg.next_task().0, leg.id);
        let timers = [Some(timer(&leg)), other.as_deref().map(timer)];
        let mut legs = timers.iter().flatten().map(|(_, leg)| *leg);
        let is_emergency = legs.any(|leg| leg.lane == Lane::Emergency);
        let (packets, events) = (out.packets.len(), out.events.len());
        let recorded = out.recorded.len();
        let work = || work(&mut leg, other.as_deref_mut(), out);
        let result = catch_unwind(AssertUnwindSafe(work)).ok();
        if result.is_none() {
            out.packets.truncate(packets);
            out.events.truncate(events);
            out.recorded.truncate(recorded);
        }
        if result.is_some() || is_emergency {
            let legs = [Some(leg), other].into_iter().flatten();
            for (leg, before) in legs.zip(timers.into_iter().flatten()) {
                let after = timer(&leg);
                if after != before {
                    self.timers.remove(&before);
                    self.timers.insert(after);
                }
                self.legs.insert(leg.id, leg);
            }
        } else {
            for (_, leg) in timers.into_iter().flatten() {
                self.fail(leg, "one of its steps has panicked", out);
            }
        }
        result
    }
}

/// Which ports are free, and which leg has which. A port that comes back is used again only after
/// all others, because sound of the last call may still be on its way.
struct Ports {
    free: VecDeque<u16>,
    /// With the time when the leg was opened.
    used: HashMap<u16, (LegId, Duration)>,
}

impl Ports {
    fn new(ports: &[u16]) -> Self {
        let even = ports
            .iter()
            .copied()
            .filter(|port| *port != 0 && port % 2 == 0);
        // Each of them once.
        let ports: BTreeSet<u16> = even.collect();
        Self {
            free: ports.into_iter().collect(),
            used: HashMap::new(),
        }
    }

    /// So many legs of this lane can have one. What ordinary calls leave is for emergency calls.
    fn room(&self, lane: Lane) -> usize {
        let all = self.free.len().saturating_add(self.used.len());
        match (lane, all.saturating_sub(EMERGENCY_LEGS)) {
            (Lane::Emergency, _) => all.min(EMERGENCY_LEGS),
            // Only tests have so few. There, all calls share them.
            (Lane::Ordinary, 0) => all,
            (Lane::Ordinary, others) => others.min(LEGS),
        }
    }

    fn take(&mut self, leg: LegId, now: Duration) -> Option<u16> {
        let port = self.free.pop_front()?;
        self.used.insert(port, (leg, now));
        Some(port)
    }

    fn give_back(&mut self, leg: LegId) {
        let mut used = self.used.iter();
        let port = used.find_map(|(port, (user, _))| (*user == leg).then_some(*port));
        if let Some(port) = port {
            self.used.remove(&port);
            self.free.push_back(port);
        }
    }

    fn leg(&self, port: u16) -> Option<LegId> {
        self.used.get(&port).map(|(leg, _)| *leg)
    }

    /// All that were opened and not closed yet.
    fn legs(&self) -> impl Iterator<Item = LegId> {
        self.used.values().map(|(leg, _)| *leg)
    }
}

#[cfg(test)]
mod tests;
