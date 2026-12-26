//! The thread that speaks SIP with phones and with the providers of lines.

use std::{
    collections::BTreeMap,
    io, mem,
    net::{IpAddr, SocketAddr},
    panic::{AssertUnwindSafe, catch_unwind},
    pin::pin,
    sync::Arc,
    time::Duration,
};

use calls::{Earlier, Input};
use link::{Entry, LineStatus, PhoneStatus, Site};
use sip::{LineAt, LineLook, NewCalls, Out, Path, Sip};
use tokio::{
    net::UdpSocket,
    sync::{Notify, mpsc, oneshot, watch},
    time,
};
use tracing::{error, info, warn};
use types::{
    Caller, Cause, ContactId, DeviceId, Gone, Lane, LegId, Now, SignalEvent, SignalOrder, TrunkId,
    Where,
    limits::{self, SIP_BYTES_UDP},
};

use crate::{
    addresses::Addresses,
    apps::{Apps, Heard},
    complaints::Complaints,
    disk::{Before, Disk},
    early::Early,
    kept::Places,
    link::{ComesFrom, Seen},
    lookups::{Named, named_in},
    queue::{Crowd, Full, Message, Receiver, Sender},
    share::Shares,
    sockets::{self, Sockets, Turns},
    watchdog::{self, Pulse},
    world::Clock,
};

/// How many messages are read before orders and timers get their turn again.
const PACKETS_IN_A_ROW: usize = 64;
/// How often the disk hears where the phones are.
const PHONES_EVERY: Duration = Duration::from_secs(5);
/// How long phones have to hear that their calls have ended, when the engine stops or a part of it
/// has failed. It is enough for one repeat.
pub const GOODBYE: Duration = Duration::from_secs(1);
/// What `Sip` sends to a line only to keep a way through a router open. The next one comes soon, so
/// it takes no room that something else could need.
const KEEPS_OPEN: &[u8] = b"\r\n\r\n";

/// What the exchange wants of this thread.
#[derive(Debug)]
pub enum Order {
    Signal(SignalOrder),
    /// Says when it is in use.
    Site(Arc<Site>, ComesFrom, mpsc::Sender<()>),
    /// Adds who has signed in and who may not, and passes it on.
    Look(Seen, oneshot::Sender<Seen>),
}

impl Message for Order {
    fn leg(&self) -> Option<LegId> {
        match self {
            Self::Signal(order) => order.leg(),
            Self::Site(..) | Self::Look(..) => None,
        }
    }

    fn is_ending(&self) -> bool {
        match self {
            Self::Signal(order) => order.is_ending(),
            Self::Site(..) | Self::Look(..) => false,
        }
    }

    fn lane(&self) -> Lane {
        match self {
            Self::Signal(order) => order.lane(),
            Self::Site(..) | Self::Look(..) => Lane::Ordinary,
        }
    }
}

/// `sip::Sip`, or what stands in for it in tests.
pub trait Signalling: Send + 'static {
    fn received(&mut self, now: Now, path: Path, bytes: &[u8], out: &mut Out);
    /// An app or a page has come in, and has shown that it is this device. Whether it may stay.
    fn opened(
        &mut self,
        now: Now,
        connection: u64,
        from: (&DeviceId, IpAddr),
        out: &mut Out,
    ) -> bool;
    /// Its connection has ended, if it was still open. `has_left`: it does not come back.
    fn closed(&mut self, now: Now, connection: u64, has_left: bool, out: &mut Out);
    fn order(&mut self, now: Now, order: SignalOrder, out: &mut Out);
    fn site(&mut self, now: Now, site: Arc<Site>, from: ComesFrom, out: &mut Out);
    fn due(&mut self, now: Now, out: &mut Out);
    fn next_due(&self) -> Option<Duration>;
    /// The exchange had no room for this. If it is a call for help, it has to hear of it later.
    fn not_heard(&mut self, now: Now, event: SignalEvent, out: &mut Out);
    /// The exchange hears now of each call for help that waits for that.
    fn tell_all(&mut self, now: Now, out: &mut Out);
    /// The phones that have signed in.
    fn phones(&self, now: Now) -> Vec<PhoneStatus>;
    /// The lines that somebody was asked about. What only the exchange knows is missing.
    fn lines(&self, now: Now) -> Vec<LineStatus>;
    /// Which addresses this machine has now.
    fn machine(&mut self, addresses: Addresses);
    /// The name of the server of a line leads there now.
    fn line_is_at(&mut self, now: Now, found: &LineAt);
    /// Whether lines may sign in from this machine.
    fn may_sign_in(&mut self, now: Now, may: bool);
    /// From now on, no call comes in on a line.
    fn sign_lines_out(&mut self, now: Now, out: &mut Out);
    /// How many lines wait to hear that they are signed out.
    fn lines_leaving(&self) -> usize;
    /// All that the next engine needs, so that it can call the same phones and knows their homes.
    fn places(&self, now: Now) -> Places;
    /// What an earlier engine has said about its phones.
    fn restore(&mut self, now: Now, kept: Places, out: &mut Out);
    /// Whether the calls for help of this device from this address count as those of its home.
    fn is_at_home(&self, device: &DeviceId, address: Where) -> bool;
    /// Who has sent something from where no phone can be, and how often.
    fn dropped(&self) -> Vec<(IpAddr, u32)>;
    /// Whether phones on local networks can call for help without a sign-in, although the settings
    /// say that they cannot.
    fn strangers_may_call_anyway(&self) -> bool;
    /// Whether a phone at this address is signed in, or the other end of an open leg is there.
    fn knows(&self, address: IpAddr) -> bool;
    /// The addresses that it has known since this was last asked, and does not any more.
    fn gone(&mut self) -> Vec<IpAddr>;
    /// How many legs there are, also those that only finish their last messages.
    fn legs(&self) -> usize;
    /// Those that have not ended, the ones for help first.
    fn open(&self) -> Vec<LegId>;
    /// Which new calls to take from now on.
    fn take(&mut self, new_calls: NewCalls);
    /// Only after a panic in one of the functions that take `out`, and with the same `out`.
    fn recover(&mut self, out: &mut Out);
}

impl Signalling for Sip {
    fn received(&mut self, now: Now, path: Path, bytes: &[u8], out: &mut Out) {
        Sip::received(self, now, path, bytes, out);
    }

    fn opened(
        &mut self,
        now: Now,
        connection: u64,
        (device, address): (&DeviceId, IpAddr),
        out: &mut Out,
    ) -> bool {
        Sip::opened(self, now, connection, device, address, out)
    }

    fn closed(&mut self, now: Now, connection: u64, has_left: bool, out: &mut Out) {
        Sip::closed(self, now, connection, has_left, out);
    }

    fn order(&mut self, now: Now, order: SignalOrder, out: &mut Out) {
        Sip::order(self, now, order, out);
    }

    fn site(&mut self, now: Now, site: Arc<Site>, from: ComesFrom, out: &mut Out) {
        match from {
            ComesFrom::Server => self.site_from_server(now, site, out),
            ComesFrom::Disk => Sip::site(self, now, site, out),
        }
    }

    fn due(&mut self, now: Now, out: &mut Out) {
        Sip::due(self, now, out);
    }

    fn next_due(&self) -> Option<Duration> {
        Sip::next_due(self)
    }

    fn not_heard(&mut self, now: Now, event: SignalEvent, out: &mut Out) {
        Sip::not_heard(self, now, event, out);
    }

    fn tell_all(&mut self, now: Now, out: &mut Out) {
        Sip::tell_all(self, now, out);
    }

    fn phones(&self, now: Now) -> Vec<PhoneStatus> {
        Sip::phones(self, now)
    }

    fn lines(&self, now: Now) -> Vec<LineStatus> {
        let lines = Sip::lines(self).into_iter();
        lines.map(|line| status(line, now)).collect()
    }

    fn machine(&mut self, addresses: Addresses) {
        Sip::machine(self, addresses);
    }

    fn line_is_at(&mut self, now: Now, found: &LineAt) {
        Sip::line_is_at(self, now, found);
    }

    fn may_sign_in(&mut self, now: Now, may: bool) {
        Sip::may_sign_in(self, now, may);
    }

    fn sign_lines_out(&mut self, now: Now, out: &mut Out) {
        Sip::sign_lines_out(self, now, out);
    }

    fn lines_leaving(&self) -> usize {
        Sip::lines_leaving(self)
    }

    fn places(&self, now: Now) -> Places {
        Places {
            phones: self.registrations(now),
            homes: self.homes(now),
            lines: self.lines_at(),
        }
    }

    fn restore(&mut self, now: Now, kept: Places, out: &mut Out) {
        self.restore_lines(now, &kept.lines);
        self.restore_homes(now, kept.homes);
        Sip::restore(self, now, kept.phones, out);
    }

    fn is_at_home(&self, device: &DeviceId, address: Where) -> bool {
        Sip::is_at_home(self, device, address)
    }

    fn dropped(&self) -> Vec<(IpAddr, u32)> {
        Sip::dropped(self)
    }

    fn strangers_may_call_anyway(&self) -> bool {
        Sip::strangers_may_call_anyway(self)
    }

    fn knows(&self, address: IpAddr) -> bool {
        Sip::knows(self, address)
    }

    fn gone(&mut self) -> Vec<IpAddr> {
        Sip::gone(self)
    }

    fn legs(&self) -> usize {
        Sip::legs(self, Lane::Emergency) + Sip::legs(self, Lane::Ordinary)
    }

    fn open(&self) -> Vec<LegId> {
        Sip::open(self)
    }

    fn take(&mut self, new_calls: NewCalls) {
        Sip::take(self, new_calls);
    }

    fn recover(&mut self, out: &mut Out) {
        Sip::recover(self, out);
    }
}

fn status(line: LineLook, now: Now) -> LineStatus {
    let LineLook {
        line,
        state,
        since,
        seen_at,
        signed_in_elsewhere,
        held_back,
        why_failed,
        unlisted,
    } = line;
    let ago = now.since_start.saturating_sub(since);
    LineStatus {
        trunk: line,
        state,
        since: now.wall.checked_sub(ago).unwrap_or(now.wall),
        calls: 0,
        minutes: 0,
        seen_at: seen_at.address,
        seen_port: seen_at.port,
        unlisted,
        unknown: Vec::new(),
        // The site says it.
        lacks_password: false,
        signed_in_elsewhere,
        held_back,
        why_failed,
    }
}

pub struct NetworkThread<S> {
    pub signalling: S,
    pub clock: Clock,
    pub sockets: Sockets,
    /// The connections of apps and of pages.
    pub apps: Apps,
    /// Whether somebody that we do not know can have an answer now. `share::half_is_free`, except in
    /// tests.
    pub has_room: fn(&UdpSocket) -> bool,
    /// Rings when there is an order, or when the exchange has ended.
    pub rung: Arc<Notify>,
    pub orders: Receiver<Order>,
    pub to_exchange: Sender<Input>,
    /// Of all queues.
    pub crowd: Crowd,
    /// `GOODBYE`, except in tests.
    pub goodbye: Duration,
    /// What the last engine has left.
    pub before: Before,
    /// Those that have called before the engine began.
    pub early: Vec<Early>,
    /// Whether there is one yet. Without it, nobody knows which phones there are.
    pub has_site: bool,
    /// Those of this machine.
    pub addresses: watch::Receiver<Addresses>,
    /// Which names of the site to look up, and what comes of that.
    pub names: watch::Sender<Vec<Named>>,
    pub found: mpsc::Receiver<LineAt>,
    pub disk: Disk,
    pub state: State,
}

/// What the thread has at hand. Begins empty.
#[derive(Default)]
pub struct State {
    out: Out,
    /// The last word about each phone that has signed in or out, until the exchange has it. It would
    /// not be said again, and without it the phone would not ring.
    phones: BTreeMap<DeviceId, SignalEvent>,
    /// The same about each place where a phone is, if it is newer than the last sign-in there.
    contacts: BTreeMap<ContactId, SignalEvent>,
    /// The last word about each line that is not as it was.
    lines: BTreeMap<TrunkId, SignalEvent>,
    new_calls: NewCalls,
    /// When the disk last heard of the phones, counted from the start.
    told_disk: Duration,
    shares: Shares,
    troubles: Troubles,
}

impl<S: Signalling> NetworkThread<S> {
    /// Ends when the exchange has ended. Once `stop` has ended, the exchange ends all calls. In both
    /// cases, this goes on for a moment, so that the phones hear of the end of their calls.
    pub async fn run(mut self, stop: impl Future<Output = ()>, pulse: &Pulse) {
        let mut stop = pin!(stop);
        // When this ends, counted from the start, once it was asked to stop.
        let mut end = None;
        // One byte more than allowed, so that `Sip` sees which messages are too long.
        let mut bytes = vec![0; SIP_BYTES_UDP + 1];
        // First, because nothing that is known from before may lead back to this machine.
        self.learn_addresses();
        let before = mem::take(&mut self.before);
        if self.has_site {
            self.take_up(before);
        } else if before != Before::default() {
            // It waits for the first site, like what the disk says late.
            self.disk.comes_late(before);
        }
        for (remote, packet) in mem::take(&mut self.early) {
            self.received(0, remote, &packet);
        }
        while !self.orders.is_over() && !self.has_come(end) {
            pulse.beat();
            let next = self.signalling.next_due().into_iter().chain(end).min();
            let next = next.map(|next| self.clock.until(next));
            tokio::select! {
                biased;
                () = &mut stop, if end.is_none() => {
                    // What phones have said until now comes first: without calls, the exchange ends
                    // at once and hears nothing more.
                    self.read(&mut bytes);
                    self.hear_apps();
                    self.step(S::tell_all);
                    // If there is no room for it, the exchange hangs and cannot end calls anyway.
                    let _ = self.to_exchange.send(Input::Stop);
                    // Only here. After a failure the next engine is back in seconds, and signs in
                    // again.
                    self.step(S::sign_lines_out);
                    info!("stopping");
                    end = Some(self.clock.now().since_start.saturating_add(self.goodbye));
                }
                () = self.rung.notified() => {}
                () = time::sleep(watchdog::wait(next)) => {}
                Ok(()) = self.addresses.changed() => self.learn_addresses(),
                Some(found) = self.found.recv() => {
                    self.learn(|signalling, now| signalling.line_is_at(now, &found));
                }
                heard = self.apps.next() => self.hear(heard),
                () = self.sockets.readable() => {}
            }
            while let Some(order) = self.orders.next() {
                self.carry_out(order);
            }
            self.tell_again();
            self.read(&mut bytes);
            self.hear_apps();
            // Asked again, because what came in between can have changed it.
            if self.has_come(self.signalling.next_due()) {
                self.step(S::due);
            }
            if self.has_come(Some(self.state.told_disk.saturating_add(PHONES_EVERY))) {
                self.tell_the_disk();
            }
        }
        self.tell_the_disk();
        self.say_goodbye(end, &mut bytes, pulse).await;
    }

    fn learn_addresses(&mut self) {
        let addresses = self.addresses.borrow_and_update().clone();
        self.learn(|signalling, _| signalling.machine(addresses));
    }

    /// Tells `signalling` something that leads to no packet and no event at once. If that breaks, it
    /// is as if nobody had said it.
    fn learn(&mut self, work: impl FnOnce(&mut S, Now)) {
        let now = self.clock.now();
        let work = AssertUnwindSafe(|| work(&mut self.signalling, now));
        // What it said is in the log already.
        let _ = catch_unwind(work);
    }

    fn take_up(&mut self, before: Before) {
        let Before {
            places,
            attempts,
            minutes,
            may_sign_in,
        } = before;
        self.learn(|signalling, now| signalling.may_sign_in(now, may_sign_in));
        if places != Places::default() {
            self.step(|signalling, now, out| signalling.restore(now, places, out));
        }
        // Before anybody calls, or they would have minutes that are used up.
        if !minutes.is_empty() && self.to_exchange.send(Input::UsedUp(minutes)).is_err() {
            warn!("the minutes from before the start do not count, for want of room");
        }
        // With whom they count goes by the homes, so those have to be there.
        let earlier = |(at, entry)| Earlier {
            is_at_home: self.was_at_home(&entry),
            at,
            entry,
        };
        let attempts: Vec<_> = attempts.into_iter().map(earlier).collect();
        // All at once, because the entries of one call belong together. There are not many: the disk
        // has only so many entries.
        if !attempts.is_empty() && self.to_exchange.send(Input::Attempts(attempts)).is_err() {
            warn!("the calls for help from before the start do not count, for want of room");
        }
    }

    fn was_at_home(&self, entry: &Entry) -> bool {
        match entry {
            Entry::Emergency {
                by: Caller::Device(device),
                address,
                ..
            } => self.signalling.is_at_home(device, *address),
            _ => false,
        }
    }

    fn tell_the_disk(&mut self) {
        // Only a site says which phones there are, so it waits for the first one.
        if self.has_site
            && let Some(late) = self.disk.late()
        {
            self.take_up(late);
        }
        let now = self.clock.now();
        self.disk.phones(now, self.signalling.places(now));
        self.state.told_disk = now.since_start;
    }

    /// Nobody decides about calls any more. What phones say now is not read: they repeat it, and the
    /// next engine can work with it. What the providers of lines say is, because most of them say no
    /// to a sign-out before they take it.
    async fn say_goodbye(&mut self, end: Option<Duration>, bytes: &mut [u8], pulse: &Pulse) {
        let now = self.clock.now().since_start;
        let end = end.unwrap_or_else(|| now.saturating_add(self.goodbye));
        // If the exchange has failed or hangs, it has not ended its calls itself. Those that have
        // only just begun end as well: a phone that has our 100 waits without a limit.
        for leg in self.signalling.open() {
            let why = Cause::Broken;
            let end = SignalOrder::End { leg, why };
            self.step(|signalling, now, out| signalling.order(now, end, out));
        }
        let is_open = |it: &S| it.legs() > 0 || it.lines_leaving() > 0;
        while is_open(&self.signalling) && !self.has_come(Some(end)) {
            pulse.beat();
            let next = self.signalling.next_due().map_or(end, |due| due.min(end));
            tokio::select! {
                biased;
                () = time::sleep(watchdog::wait(Some(self.clock.until(next)))) => {}
                () = self.sockets.lines_readable() => {}
            }
            let mut turns = self.sockets.turns_of_lines();
            for _ in 0..PACKETS_IN_A_ROW {
                if !self.read_one(&mut turns, bytes) {
                    break;
                }
            }
            if self.has_come(self.signalling.next_due()) {
                self.step(S::due);
            }
        }
    }

    fn carry_out(&mut self, order: Order) {
        match order {
            Order::Signal(order) => {
                self.step(|signalling, now, out| signalling.order(now, order, out));
            }
            Order::Site(site, from, use_it) => {
                let names = self.sockets.has_lines().then(|| named_in(&site));
                let is_in_use = Arc::clone(&site);
                if self.step(|signalling, now, out| signalling.site(now, site, from, out)) {
                    self.has_site = true;
                    self.apps.uses(&is_in_use);
                    if let Some(names) = names {
                        self.names.send_if_modified(|known| {
                            let is_new = *known != names;
                            *known = names;
                            is_new
                        });
                    }
                    // With a new password a phone has to go, and the next engine must not call it.
                    self.tell_the_disk();
                    // Nobody listens any more if the server has gone in the meantime.
                    let _ = use_it.try_send(());
                }
            }
            Order::Look(mut seen, say) => {
                seen.phones = self.signalling.phones(self.clock.now());
                seen.lines = self.signalling.lines(self.clock.now());
                seen.dropped = self.signalling.dropped();
                seen.strangers_may_call_anyway = self.signalling.strangers_may_call_anyway();
                let _ = say.send(seen);
            }
        }
    }

    /// One call to `signalling`, and what comes of it. Whether it went well.
    fn step(&mut self, work: impl FnOnce(&mut S, Now, &mut Out)) -> bool {
        let is_well = self.attempt(work);
        let (mut has_broken, mut to_end) = (!is_well, Vec::new());
        loop {
            if has_broken {
                // The exchange hears of it, and its phone has to hear of it as well.
                let broken = |event: &SignalEvent| match *event {
                    SignalEvent::Gone {
                        leg,
                        why: Gone::Broken,
                    } => Some(leg),
                    _ => None,
                };
                to_end.extend(self.state.out.events.iter().filter_map(broken));
            }
            let lost = self.pass_on();
            // Without what got lost, the two sides of a leg would not agree about it any more.
            to_end.extend(lost.iter().filter_map(SignalEvent::leg));
            has_broken = false;
            for event in lost {
                has_broken |= !self.attempt(|it, now, out| it.not_heard(now, event, out));
            }
            if has_broken {
                continue;
            }
            let Some(leg) = to_end.pop() else {
                return is_well;
            };
            let why = Cause::Broken;
            let end = SignalOrder::End { leg, why };
            has_broken = !self.attempt(|signalling, now, out| signalling.order(now, end, out));
        }
    }

    /// If it breaks, one call ends and no other.
    fn attempt(&mut self, work: impl FnOnce(&mut S, Now, &mut Out)) -> bool {
        let now = self.clock.now();
        let (signalling, out) = (&mut self.signalling, &mut self.state.out);
        let work = AssertUnwindSafe(|| work(signalling, now, out));
        // What it said is in the log already.
        let is_well = catch_unwind(work).is_ok();
        if !is_well {
            self.signalling.recover(&mut self.state.out);
        }
        is_well
    }

    fn has_come(&self, time: Option<Duration>) -> bool {
        time.is_some_and(|time| self.clock.until(time).is_zero())
    }

    fn read(&mut self, bytes: &mut [u8]) {
        let mut turns = self.sockets.turns();
        for _ in 0..PACKETS_IN_A_ROW {
            // Whoever calls now is for the next engine: the phone repeats what nobody has read.
            if self.to_exchange.is_over() || !self.read_one(&mut turns, bytes) {
                return;
            }
        }
    }

    /// `false`: nothing waits anywhere.
    fn read_one(&mut self, turns: &mut Turns, bytes: &mut [u8]) -> bool {
        self.look_at_the_crowd();
        let number = turns.next();
        let Some((number, socket)) = number.and_then(|it| Some((it, self.sockets.get(it)?))) else {
            return false;
        };
        match sockets::receive(socket, bytes) {
            Ok((length, remote)) => {
                self.received(number, remote, bytes.get(..length).unwrap_or_default());
            }
            Err(error) => {
                turns.is_empty(number);
                let is_trouble = error.kind() != io::ErrorKind::WouldBlock;
                let now = self.clock.now().since_start;
                let reading = &mut self.state.troubles.reading;
                if let Some(unsaid) = is_trouble.then(|| reading.add(now)).flatten() {
                    warn!(unsaid, %error, "a message could not be read");
                }
            }
        }
        true
    }

    fn received(&mut self, socket: u16, remote: SocketAddr, packet: &[u8]) {
        let path = Path::Udp { socket, remote };
        self.step(|signalling, now, out| signalling.received(now, path, packet, out));
    }

    /// What apps and pages have said by now, as many messages in a row as from desk phones.
    fn hear_apps(&mut self) {
        for _ in 0..PACKETS_IN_A_ROW {
            if self.to_exchange.is_over() {
                return;
            }
            let Some(heard) = self.apps.read() else {
                return;
            };
            self.look_at_the_crowd();
            self.hear(heard);
        }
    }

    fn hear(&mut self, heard: Heard) {
        match heard {
            Heard::Came {
                connection,
                device,
                address,
                way,
                may,
            } => {
                // First, because what `Sip` says to it at once has to go out.
                self.apps.has(connection, way);
                let from = (&device, address);
                let mut may_stay = false;
                let is_well = self.step(|signalling, now, out| {
                    may_stay = signalling.opened(now, connection, from, out);
                });
                may_stay &= is_well;
                // If nobody waits for this any more, it says that it has left.
                let _ = may.send(may_stay);
                if !may_stay {
                    self.apps.has_not(connection);
                }
            }
            Heard::Said {
                connection,
                message,
                turn,
            } => {
                let path = Path::App { connection };
                self.step(|signalling, now, out| signalling.received(now, path, &message, out));
                // Only now the next one is read.
                drop(turn);
            }
            Heard::Left {
                connection,
                has_left,
            } => {
                self.apps.has_not(connection);
                self.step(|signalling, now, out| {
                    signalling.closed(now, connection, has_left, out);
                });
            }
        }
    }

    /// Refused before anything is kept of them, new calls cost the least.
    fn look_at_the_crowd(&mut self) {
        let new_calls = self.crowd.new_calls();
        let before = mem::replace(&mut self.state.new_calls, new_calls);
        if new_calls == before {
            return;
        }
        self.signalling.take(new_calls);
        if new_calls == NewCalls::All {
            info!("new calls are possible again");
        } else if before == NewCalls::All {
            warn!("refusing new calls, because the engine does not keep up. Not calls for help");
        }
    }

    /// Gives what got lost, because the exchange had no room for it.
    fn pass_on(&mut self) -> Vec<SignalEvent> {
        let events = mem::take(&mut self.state.out.events);
        let lost = events.into_iter().filter_map(|event| self.tell(event));
        let lost: Vec<_> = lost.collect();
        let now = self.clock.now().since_start;
        // Whoever has just been refused, or has signed out, still has to hear so.
        let gone = self.signalling.gone();
        let is_known = |it: IpAddr| self.signalling.knows(it) || gone.contains(&it.to_canonical());
        let State {
            out,
            shares,
            troubles,
            ..
        } = &mut self.state;
        for (path, packet) in out.packets.drain(..) {
            let (socket, remote) = match path {
                Path::Udp { socket, remote } => (socket, remote),
                Path::App { connection } => {
                    if let Err(error) = self.apps.send(connection, packet)
                        && let Some(unsaid) = troubles.apps.add(now)
                    {
                        warn!(unsaid, %error, "a message for an app or a page is lost");
                    }
                    continue;
                }
            };
            // Whoever we talk with or `Sip` repeats what gets lost, so nothing waits here. This step
            // can have opened a leg or signed a phone in, and then we know that address already.
            let way = self.sockets.get(socket).zip(Some(remote));
            let may_take = |remote: IpAddr| packet != KEEPS_OPEN && is_known(remote);
            if let Some((socket, remote)) = way
                && !(may_take(remote.ip()) && shares.takes(now, remote.ip(), &packet))
                && !(self.has_room)(socket)
            {
                if let Some(unsaid) = troubles.room.add(now) {
                    warn!(
                        unsaid,
                        "half of a send buffer is in use, the rest is for known phones and for calls"
                    );
                }
                continue;
            }
            let sent = match way {
                Some((socket, remote)) => sockets::send(socket, remote, &packet),
                None => Err(io::Error::other("there is no such way")),
            };
            if let Err(error) = sent
                && let Some(unsaid) = troubles.sending.add(now)
            {
                warn!(unsaid, %error, "a message could not be sent");
            }
        }
        for (connection, why) in out.close.drain(..) {
            self.apps.close(connection, why);
        }
        lost
    }

    /// Gives it back if it got lost.
    fn tell(&mut self, event: SignalEvent) -> Option<SignalEvent> {
        let State {
            phones,
            contacts,
            lines,
            ..
        } = &mut self.state;
        match &event {
            SignalEvent::Registered {
                device, contact, ..
            } => {
                contacts.remove(contact);
                phones.insert(device.clone(), event);
            }
            SignalEvent::Unregistered { device } => {
                phones.insert(device.clone(), event);
            }
            SignalEvent::Contact { contact, .. } => {
                contacts.insert(*contact, event);
                // More of them the exchange does not know either. The oldest place has the lowest
                // number.
                if contacts.len() > limits::PHONES_SIGNED_IN {
                    contacts.pop_first();
                }
            }
            SignalEvent::Trunk { trunk, .. } => {
                lines.insert(*trunk, event);
            }
            _ => return self.tell_of_a_leg(event),
        }
        self.tell_again();
        None
    }

    fn tell_of_a_leg(&mut self, event: SignalEvent) -> Option<SignalEvent> {
        let event = self.send_event(event).filter(|it| !it.is_ending())?;
        // The exchange has never heard of a call that got lost itself. For an end there is room.
        if let Some(leg) = event.leg()
            && !matches!(event, SignalEvent::Called { .. })
        {
            let why = Gone::Broken;
            let _ = self.send_event(SignalEvent::Gone { leg, why });
        }
        Some(event)
    }

    /// First who is where, because the exchange knows no other places.
    fn tell_again(&mut self) {
        while let Some((device, event)) = self.state.phones.pop_first() {
            if let Some(event) = self.send_event(event) {
                self.state.phones.insert(device, event);
                return;
            }
        }
        while let Some((contact, event)) = self.state.contacts.pop_first() {
            if let Some(event) = self.send_event(event) {
                self.state.contacts.insert(contact, event);
                return;
            }
        }
        while let Some((line, event)) = self.state.lines.pop_first() {
            if let Some(event) = self.send_event(event) {
                self.state.lines.insert(line, event);
                return;
            }
        }
    }

    /// Gives it back if there is no room for it.
    fn send_event(&mut self, event: SignalEvent) -> Option<SignalEvent> {
        match self.to_exchange.send(Input::Signal(event)) {
            Err(Full(Input::Signal(event))) => {
                let now = self.clock.now().since_start;
                if let Some(unsaid) = self.state.troubles.queue.add(now) {
                    error!(unsaid, "the queue to the exchange has no room for an event");
                }
                Some(event)
            }
            _ => None,
        }
    }
}

#[derive(Default)]
struct Troubles {
    queue: Complaints,
    room: Complaints,
    reading: Complaints,
    sending: Complaints,
    apps: Complaints,
}

#[cfg(test)]
mod tests {
    use std::{
        future::{pending, ready},
        os::fd::AsFd,
        time::Instant,
    };

    use calls::UsedUp;
    use link::Budget;
    use rustix::net::{RecvFlags, recvfrom};
    use sip::{Closing, Home, SeenAt};
    use tempfile::TempDir;
    use tokio::{io::Interest, sync::Semaphore};
    use types::{
        ContactState, Dialled, DigestSum, Registration, SipDigest, Timestamp, TrunkState, WayIn,
    };
    use webs::Got;

    use super::*;
    use crate::{
        apps::{self, AppsThread, Entrance, Tickets},
        disk::{DiskThread, disk},
        files::made_up::MadeUp,
        kept::Kept,
        queue::queue,
        test_support::{
            Diary, Far, HERE, LANES, LONG, desk_phone_was_here, hear, leg, new_sip, own_user,
            phone, record, signed_in, site,
        },
    };

    #[derive(Debug, PartialEq, Eq)]
    enum Told {
        Received(Path, usize),
        /// Which connection, and what it was told.
        Opened(u64, bool),
        /// Whether it has said goodbye.
        Closed(u64, bool),
        Order(u64),
        Due,
        /// With how many packets and events there were by then.
        Recovered(usize, usize),
        Take(NewCalls),
        /// With its revision.
        Site(u64, ComesFrom),
        /// How many phones, and how many homes.
        Restored(usize, usize),
    }

    /// What it hears about lines.
    #[derive(Debug, PartialEq, Eq)]
    enum OfLines {
        /// How many addresses this machine has.
        Machine(usize),
        IsAt(LineAt),
        MaySignIn(bool),
        SignOut,
    }

    /// Answers each message with its length and an event, and then breaks if it began with `BROKEN`.
    /// At the first one, it gives itself an order and a timer.
    struct StandIn {
        told: Diary<Told>,
        of_lines: Diary<OfLines>,
        /// Each message ends one, once they are asked to go.
        lines: usize,
        leaving: usize,
        order_itself: Option<Sender<Order>>,
        due: Option<Duration>,
        /// Each timer ends one.
        legs: usize,
        open: Vec<LegId>,
        homes: Vec<Home>,
        /// The calls for help that the exchange has not heard of.
        in_vain: Vec<SignalEvent>,
        breaks_for_one_in_vain: bool,
        flood: Option<Flood>,
        known: Vec<IpAddr>,
        /// Whoever says `000` is known from then on, until this call ends.
        knows_callers: bool,
        caller: Option<Path>,
        gone: Vec<IpAddr>,
        refuses_apps: bool,
    }

    /// Whoever sends a new packet for each one that was read.
    struct Flood {
        from: std::net::UdpSocket,
        to: SocketAddr,
        left: usize,
        /// Calls once, when half of it is over.
        caller: std::net::UdpSocket,
    }

    impl Flood {
        const PACKETS: usize = 2_000;

        fn go_on(&mut self) {
            if let Some(left) = self.left.checked_sub(1) {
                self.left = left;
                let _ = self.from.send_to(b"x", self.to);
                if left == Self::PACKETS / 2 {
                    self.caller.send_to(b"call", self.to).unwrap();
                }
            }
        }
    }

    impl Signalling for StandIn {
        fn received(&mut self, now: Now, path: Path, bytes: &[u8], out: &mut Out) {
            self.told.add(Told::Received(path, bytes.len()));
            self.leaving = self.leaving.saturating_sub(1);
            if let Some(flood) = &mut self.flood {
                flood.go_on();
            }
            let answer = match bytes {
                b"keep open" => String::from_utf8_lossy(KEEPS_OPEN).into(),
                [b'?', which @ ..] => format!("OPTIONS sip:phone{} SIP/2.0", which.escape_ascii()),
                _ => bytes.len().to_string(),
            };
            out.packets.push((path, answer.into()));
            if let (b"000", true, Path::Udp { remote, .. }) = (bytes, self.knows_callers, path) {
                self.known.push(remote.ip());
                self.caller = Some(path);
            }
            if bytes == b"000" {
                let call = calls(leg(Lane::Emergency, 1), STRANGER, false);
                out.events.push(call);
            }
            if let (b"another page is here", Path::App { connection }) = (bytes, path) {
                out.close.push((connection, Closing::Replaced));
            }
            let (leg, why) = (leg(Lane::Ordinary, 1), Gone::HungUp);
            out.events.push(SignalEvent::Gone { leg, why });
            if let Some(orders) = self.order_itself.take() {
                orders.send(order(Lane::Ordinary, 1)).unwrap();
                orders.send(order(Lane::Emergency, 2)).unwrap();
                self.due = Some(now.since_start);
            }
            assert!(bytes.first() != Some(&BROKEN), "on purpose");
        }

        /// Says something to it at once.
        fn opened(
            &mut self,
            _: Now,
            connection: u64,
            (device, address): (&DeviceId, IpAddr),
            out: &mut Out,
        ) -> bool {
            assert_eq!(address.to_string(), "192.0.2.1");
            let is_well = !self.refuses_apps;
            self.told.add(Told::Opened(connection, is_well));
            let hello = format!("hello {device}");
            let path = Path::App { connection };
            out.packets.push((path, hello.into()));
            is_well
        }

        fn closed(&mut self, _: Now, connection: u64, has_left: bool, _: &mut Out) {
            self.told.add(Told::Closed(connection, has_left));
        }

        fn order(&mut self, _: Now, order: SignalOrder, out: &mut Out) {
            let SignalOrder::End { leg, .. } = order else {
                unreachable!();
            };
            self.told.add(Told::Order(leg.n));
            if let Some(path) = self.caller.take() {
                self.gone.extend(self.known.pop());
                out.packets.push((path, b"503".into()));
            }
            if leg.n == RINGS_ANOTHER {
                let (n, early) = (leg.n + 1, None);
                let leg = LegId { n, ..leg };
                out.events.push(SignalEvent::Rings { leg, early });
            }
            if leg.n == u64::from(BROKEN) {
                let why = Gone::Lost;
                out.events.push(SignalEvent::Gone { leg, why });
                panic!("on purpose");
            }
        }

        /// Breaks if it has a revision like `BROKEN`.
        fn site(&mut self, _: Now, site: Arc<Site>, from: ComesFrom, _: &mut Out) {
            self.told.add(Told::Site(site.revision, from));
            assert!(site.revision != u64::from(BROKEN), "on purpose");
        }

        fn phones(&self, _: Now) -> Vec<PhoneStatus> {
            vec![signed_in(device(1))]
        }

        fn lines(&self, _: Now) -> Vec<LineStatus> {
            vec![line_status()]
        }

        fn machine(&mut self, addresses: Addresses) {
            self.of_lines.add(OfLines::Machine(addresses.len()));
        }

        /// Breaks if it has no address.
        fn line_is_at(&mut self, _: Now, found: &LineAt) {
            self.of_lines.add(OfLines::IsAt(found.clone()));
            assert!(!found.addresses.is_empty(), "on purpose");
        }

        fn may_sign_in(&mut self, _: Now, may: bool) {
            self.of_lines.add(OfLines::MaySignIn(may));
        }

        fn sign_lines_out(&mut self, _: Now, _: &mut Out) {
            self.of_lines.add(OfLines::SignOut);
            self.leaving = mem::take(&mut self.lines);
        }

        fn lines_leaving(&self) -> usize {
            self.leaving
        }

        fn places(&self, _: Now) -> Places {
            Places {
                phones: vec![was_here(1)],
                homes: vec![home(1)],
                lines: vec![line_at(1)],
            }
        }

        /// Breaks if there are two phones.
        fn restore(&mut self, _: Now, kept: Places, _: &mut Out) {
            let (phones, homes) = (kept.phones.len(), kept.homes.len());
            self.told.add(Told::Restored(phones, homes));
            self.homes = kept.homes;
            assert!(phones != 2, "on purpose");
        }

        fn is_at_home(&self, device: &DeviceId, address: Where) -> bool {
            let is_there = |home: &Home| home.device == *device && home.address == address;
            self.homes.iter().any(is_there)
        }

        fn dropped(&self) -> Vec<(IpAddr, u32)> {
            vec![(HERE.into(), 5)]
        }

        fn strangers_may_call_anyway(&self) -> bool {
            true
        }

        fn knows(&self, address: IpAddr) -> bool {
            self.known.contains(&address)
        }

        fn gone(&mut self) -> Vec<IpAddr> {
            mem::take(&mut self.gone)
        }

        fn legs(&self) -> usize {
            self.legs
        }

        fn open(&self) -> Vec<LegId> {
            self.open.clone()
        }

        fn not_heard(&mut self, _: Now, event: SignalEvent, _: &mut Out) {
            assert!(!self.breaks_for_one_in_vain, "on purpose");
            self.in_vain.extend(event.in_vain());
        }

        fn tell_all(&mut self, _: Now, out: &mut Out) {
            out.events.append(&mut self.in_vain);
        }

        fn due(&mut self, now: Now, out: &mut Out) {
            self.tell_all(now, out);
            let breaks = self.due.take() == Some(Duration::ZERO);
            self.legs = self.legs.saturating_sub(1);
            self.told.add(Told::Due);
            assert!(!breaks, "on purpose");
        }

        fn next_due(&self) -> Option<Duration> {
            self.due
        }

        fn take(&mut self, new_calls: NewCalls) {
            self.told.add(Told::Take(new_calls));
        }

        /// Nothing stays of what broke, and one leg is gone.
        fn recover(&mut self, out: &mut Out) {
            let (packets, events) = (out.packets.len(), out.events.len());
            self.told.add(Told::Recovered(packets, events));
            *out = Out::default();
            out.events.push(broken());
        }
    }

    const BROKEN: u8 = b'!';
    /// What is gone after each fault.
    const BROKEN_LEG: u64 = 99;
    /// The end of this leg says something about the next one.
    const RINGS_ANOTHER: u64 = 8;

    fn broken() -> SignalEvent {
        let (leg, why) = (leg(Lane::Ordinary, BROKEN_LEG), Gone::Broken);
        SignalEvent::Gone { leg, why }
    }

    fn order(lane: Lane, n: u64) -> Order {
        let (leg, why) = (leg(lane, n), Cause::HungUp);
        Order::Signal(SignalOrder::End { leg, why })
    }

    fn device(n: u8) -> DeviceId {
        DeviceId::parse(&format!("d{n:016x}")).unwrap()
    }

    fn was_here(n: u8) -> Registration {
        Registration {
            device: device(n),
            contact: "sip:phone@192.168.1.5".into(),
            address: ([192, 168, 1, 5], 5060).into(),
            seconds_left: 60,
            signed_with: None,
        }
    }

    fn home(n: u8) -> Home {
        Home {
            device: device(n),
            address: Where::Direct([192, 168, 1, 5].into()),
            missing: Duration::ZERO,
        }
    }

    fn line_at(n: u32) -> LineAt {
        LineAt {
            line: TrunkId(n),
            server: "sip.example".into(),
            port: None,
            addresses: vec![([203, 0, 113, 5], 5060).into()],
        }
    }

    /// It is as it is since 20 s after the start, and 30 s have gone by.
    fn line_status() -> LineStatus {
        let look = LineLook {
            line: TrunkId(1),
            state: TrunkState::SignInFailed,
            since: Duration::from_secs(20),
            seen_at: SeenAt {
                address: Some(HERE.into()),
                port: Some(5061),
            },
            signed_in_elsewhere: true,
            held_back: true,
            why_failed: Some("The provider says no.".into()),
            unlisted: vec![[203, 0, 113, 6].into()],
        };
        let now = Now {
            since_start: Duration::from_secs(30),
            wall: Timestamp::UNIX_EPOCH + Duration::from_secs(100),
        };
        status(look, now)
    }

    /// A call for help, and how the exchange has to hear of it: from a phone at home, from the same
    /// one elsewhere, also if only its way here is another one, and from somebody who has not signed
    /// in.
    fn attempts() -> [((Timestamp, Entry), Earlier); 4] {
        let there = Where::Direct([192, 168, 1, 6].into());
        let from = [
            (Caller::Device(device(1)), home(1).address, true),
            (Caller::Device(device(1)), there, false),
            (
                Caller::Device(device(1)),
                Where::Front(home(1).address.ip()),
                false,
            ),
            (Caller::Stranger(WayIn::LocalNetwork), there, false),
        ];
        from.map(|(by, address, is_at_home)| {
            let entry = Entry::Emergency {
                record: record(),
                by,
                address,
                dialled: Dialled::parse("000").unwrap(),
                office: None,
                tried: None,
                connected: false,
                more: 0,
                more_tried: 0,
                more_connected: 0,
                waited: 0,
            };
            let at = Timestamp::UNIX_EPOCH;
            let earlier = Earlier {
                at,
                entry: entry.clone(),
                is_at_home,
            };
            ((at, entry), earlier)
        })
    }

    struct Bench {
        told: Diary<Told>,
        of_lines: Diary<OfLines>,
        address: SocketAddr,
        machine: watch::Sender<Addresses>,
        names: watch::Receiver<Vec<Named>>,
        found: mpsc::Sender<LineAt>,
        events: Receiver<Input>,
        files: MadeUp,
        disk: DiskThread<MadeUp>,
        apps: AppsThread,
        folder: TempDir,
        thread: NetworkThread<StandIn>,
    }

    /// With `orders`, the test keeps the exchange's end. Without, the stand-in has it until the
    /// first message comes.
    async fn bench(gives_itself_orders: bool) -> (Bench, Option<Sender<Order>>) {
        let rung = Arc::new(Notify::new());
        let ring = Arc::clone(&rung);
        let crowd = Crowd::default();
        let (order, orders) = queue(&crowd, move || ring.notify_one());
        let (to_exchange, events) = queue(&crowd, || {});
        let socket = UdpSocket::bind((HERE, 0)).await.unwrap();
        let address = socket.local_addr().unwrap();
        let (told, of_lines) = (Diary::default(), Diary::default());
        let (machine, addresses) = watch::channel(Addresses::from([HERE.into()]));
        let (say_names, names) = watch::channel(Vec::new());
        let (say_found, found) = mpsc::channel(limits::TRUNKS);
        let files = MadeUp::default();
        let (disk, disk_thread) = disk(Kept::open_somewhere(files.clone()), Clock::start());
        let folder = TempDir::new().unwrap();
        let entrance = Entrance {
            path: folder.path().join("ws.sock"),
            user: own_user(),
        };
        let times = (Clock::start(), apps::TIMES);
        let site = Some(Arc::new(site()));
        let (apps, apps_thread) = apps::begin(entrance, times, Tickets::default(), site);
        let (inside, outside) = if gives_itself_orders {
            (Some(order), None)
        } else {
            (None, Some(order))
        };
        let thread = NetworkThread {
            signalling: StandIn {
                told: told.clone(),
                of_lines: of_lines.clone(),
                lines: 0,
                leaving: 0,
                order_itself: inside,
                due: None,
                legs: 0,
                open: Vec::new(),
                homes: Vec::new(),
                in_vain: Vec::new(),
                breaks_for_one_in_vain: false,
                flood: None,
                known: Vec::new(),
                knows_callers: false,
                caller: None,
                gone: Vec::new(),
                refuses_apps: false,
            },
            clock: Clock::start(),
            sockets: Sockets {
                phones: socket,
                lines: Vec::new(),
            },
            apps,
            has_room: |_| true,
            rung,
            orders,
            to_exchange,
            crowd,
            goodbye: Duration::from_millis(40),
            before: Before::default(),
            early: Vec::new(),
            has_site: true,
            addresses,
            names: say_names,
            found,
            disk,
            state: State::default(),
        };
        let bench = Bench {
            told,
            of_lines,
            address,
            machine,
            names,
            found: say_found,
            events,
            files,
            disk: disk_thread,
            apps: apps_thread,
            folder,
            thread,
        };
        (bench, outside)
    }

    /// The key of the app in that site.
    const SHOWS: &str = "app example-key";
    const HELLO: &str = "hello d0a1b2c3d4e5f6071";
    const ANOTHER_PAGE: &str = "another page is here";

    fn said(text: &str) -> Option<Got> {
        Some(Got::Message(text.into()))
    }

    /// The other thread is a real one here.
    #[tokio::test]
    async fn an_app_talks_like_a_phone_until_it_goes() {
        let pulse = Pulse::default();
        let (bench, orders) = bench(false).await;
        let path = bench.folder.path().join("ws.sock");
        let apps = std::thread::spawn(move || {
            let runtime = crate::new_runtime().unwrap();
            bench.apps.run(&runtime, &Pulse::default());
        });
        let told = bench.told.clone();
        let far = tokio::task::spawn_blocking(move || {
            let mut far = Far::knocks(&path, SHOWS);
            assert_eq!(far.answer(), "ok");
            assert_eq!(far.hears(), said(HELLO));
            // Longer than any packet of a desk phone.
            far.message(&"x".repeat(20_000));
            assert_eq!(far.hears(), said("20000"));
            // This one breaks something. The next one comes in all the same.
            far.message("!");
            far.message("xx");
            assert_eq!(far.hears(), said("2"));
            far.message(ANOTHER_PAGE);
            assert_eq!(far.hears(), said("20"));
            assert_eq!(far.hears(), Some(Got::Close(Some(4001))));
            assert_eq!(far.hears(), None);

            let mut second = Far::knocks(&path, SHOWS);
            assert_eq!(second.answer(), "ok");
            assert_eq!(second.hears(), said(HELLO));
            second.says(&webs::browser::close(4000, "", [1, 2, 3, 4]));
            assert_eq!(second.hears(), Some(Got::Close(Some(4000))));
            let start = Instant::now();
            while !told.0.lock().unwrap().contains(&Told::Closed(2, true)) {
                assert!(start.elapsed() < LONG);
                std::thread::sleep(Duration::from_millis(1));
            }
            drop(orders);
        });
        let run = bench.thread.run(pending(), &pulse);
        time::timeout(LONG, run).await.unwrap();
        far.await.unwrap();
        // It ends with this one.
        apps.join().unwrap();
        let path = Path::App { connection: 1 };
        let expected = [
            Told::Opened(1, true),
            Told::Received(path, 20_000),
            Told::Received(path, 1),
            Told::Recovered(1, 1),
            Told::Order(BROKEN_LEG),
            Told::Received(path, 2),
            Told::Received(path, 20),
            Told::Closed(1, false),
            Told::Opened(2, true),
            Told::Closed(2, true),
        ];
        assert_eq!(bench.told.take(), expected);
    }

    #[tokio::test]
    async fn an_app_that_is_not_in_the_site_any_more_does_not_come_in() {
        let pulse = Pulse::default();
        let (mut bench, orders) = bench(false).await;
        bench.thread.signalling.refuses_apps = true;
        let path = bench.folder.path().join("ws.sock");
        let apps = std::thread::spawn(move || {
            let runtime = crate::new_runtime().unwrap();
            bench.apps.run(&runtime, &Pulse::default());
        });
        let far = tokio::task::spawn_blocking(move || {
            let answer = Far::knocks(&path, SHOWS).answer();
            drop(orders);
            answer
        });
        let run = bench.thread.run(pending(), &pulse);
        time::timeout(LONG, run).await.unwrap();
        assert_eq!(far.await.unwrap(), "401");
        apps.join().unwrap();
        assert_eq!(bench.told.take()[0], Told::Opened(1, false));
    }

    #[tokio::test]
    async fn what_an_app_has_said_before_a_stop_is_heard() {
        let pulse = Pulse::default();
        let (bench, _orders) = bench(false).await;
        let turn = Arc::new(Semaphore::new(1)).acquire_owned().await.unwrap();
        let said = Heard::Said {
            connection: 5,
            message: b"000".into(),
            turn,
        };
        bench.apps.say().send(said).unwrap();
        let events = bench.events;
        let run = bench.thread.run(ready(()), &pulse);
        time::timeout(LONG, run).await.unwrap();
        let path = Path::App { connection: 5 };
        assert_eq!(bench.told.take(), [Told::Received(path, 3)]);
        let urgent: Vec<_> = std::iter::from_fn(|| events.next_urgent()).collect();
        assert!(matches!(urgent[..], [Input::Signal(_), Input::Stop]));
    }

    /// The keys that count are those of the site that `Sip` has.
    #[tokio::test]
    async fn the_other_thread_goes_by_the_site_that_is_in_use() {
        let (mut bench, _orders) = bench(false).await;
        let revision = |bench: &Bench| bench.apps.site().map(|site| site.revision);
        assert_eq!(revision(&bench), Some(7));
        for (new, expected) in [(8, 8), (u64::from(BROKEN), 8), (9, 9)] {
            let site = Arc::new(Site {
                revision: new,
                ..site()
            });
            let (use_it, _in_use) = mpsc::channel(1);
            let order = Order::Site(site, ComesFrom::Server, use_it);
            bench.thread.carry_out(order);
            assert_eq!(revision(&bench), Some(expected));
        }
    }

    #[tokio::test]
    async fn messages_come_in_whole_and_answers_go_back() {
        let pulse = Pulse::default();
        let (bench, orders) = bench(false).await;
        let (phone, from) = phone();
        // The last two are too long, and `Sip` has to see that.
        let sent = [0, 1, SIP_BYTES_UDP, SIP_BYTES_UDP + 1, SIP_BYTES_UDP + 500];
        for length in sent {
            phone.send_to(&vec![b'x'; length], bench.address).unwrap();
        }
        let answers = tokio::task::spawn_blocking(move || {
            let answers = sent.map(|_| hear(&phone));
            drop(orders);
            answers
        });
        bench.thread.run(pending(), &pulse).await;
        let expected = [0, 1, SIP_BYTES_UDP, SIP_BYTES_UDP + 1, SIP_BYTES_UDP + 1];
        let remote = from;
        let path = Path::Udp { socket: 0, remote };
        let told = expected.map(|length| Told::Received(path, length));
        assert_eq!(bench.told.take(), told);
        let answers = answers.await.unwrap();
        assert_eq!(
            answers,
            expected.map(|n| (n.to_string().into(), bench.address))
        );
        assert_eq!(std::iter::from_fn(|| bench.events.next()).count(), 5);
        assert!(bench.events.is_over());
    }

    #[tokio::test]
    async fn a_flood_of_messages_holds_up_neither_orders_nor_timers() {
        let pulse = Pulse::default();
        let (bench, _) = bench(true).await;
        let (phone, _) = phone();
        for _ in 0..150 {
            phone.send_to(b"x", bench.address).unwrap();
        }
        // The queue is over once both orders are taken, so the thread ends by itself.
        let run = bench.thread.run(pending(), &pulse);
        time::timeout(LONG, run).await.unwrap();
        let told = bench.told.take();
        let place = |entry| told.iter().position(|told| *told == entry).unwrap();
        assert_eq!(place(Told::Order(2)) + 1, place(Told::Order(1)));
        assert!(place(Told::Order(1)) <= PACKETS_IN_A_ROW + 2);
        assert!(place(Told::Due) <= 2 * PACKETS_IN_A_ROW + 3);
    }

    /// From now on, the last thing that the runtime knows is that a packet found no room.
    async fn had_no_room(socket: &UdpSocket) {
        socket.readable().await.unwrap();
        socket.writable().await.unwrap();
        let send = || Err::<(), _>(io::ErrorKind::WouldBlock.into());
        socket.try_io(Interest::WRITABLE, send).unwrap_err();
    }

    #[tokio::test]
    async fn after_a_packet_that_found_no_room_the_next_one_goes_out() {
        let (mut bench, _orders) = bench(false).await;
        let (phone, _) = phone();
        phone.send_to(b"call", bench.address).unwrap();
        had_no_room(&bench.thread.sockets.phones).await;
        bench.thread.read(&mut [0; 9]);
        let answer = tokio::task::spawn_blocking(move || hear(&phone).0);
        assert_eq!(answer.await.unwrap(), b"4");
    }

    /// Otherwise the thread would never rest again.
    #[tokio::test]
    async fn once_everything_is_read_the_runtime_waits_for_the_next_message() {
        let (mut bench, _orders) = bench(false).await;
        let (phone, remote) = phone();
        let path = Path::Udp { socket: 0, remote };
        for _ in 0..2 {
            phone.send_to(b"x", bench.address).unwrap();
            let comes = time::timeout(LONG, bench.thread.sockets.phones.readable());
            comes.await.unwrap().unwrap();
            bench.thread.read(&mut [0; 9]);
            assert_eq!(bench.told.take(), [Told::Received(path, 1)]);
            let comes = time::timeout(
                Duration::from_millis(10),
                bench.thread.sockets.phones.readable(),
            );
            assert!(comes.await.is_err());
        }
    }

    /// The thread never waits meanwhile, so the runtime does not look at the socket.
    #[tokio::test]
    async fn whoever_calls_in_a_flood_gets_an_answer() {
        let pulse = Pulse::default();
        let (mut bench, orders) = bench(false).await;
        let [(from, _), (phone, _)] = [phone(), phone()];
        // So many are on their way at once, so that there is always one to read.
        for _ in 0..PACKETS_IN_A_ROW {
            from.send_to(b"x", bench.address).unwrap();
        }
        bench.thread.signalling.flood = Some(Flood {
            from,
            to: bench.address,
            left: Flood::PACKETS,
            caller: phone.try_clone().unwrap(),
        });
        had_no_room(&bench.thread.sockets.phones).await;
        let answer = tokio::task::spawn_blocking(move || {
            let answer = hear(&phone).0;
            drop(orders);
            answer
        });
        let run = bench.thread.run(pending(), &pulse);
        time::timeout(LONG * 2, run).await.unwrap();
        assert_eq!(answer.await.unwrap(), b"4");
    }

    /// In place of a message: the exchange ends the call.
    const REFUSED: &[u8] = b"refused";

    /// Which of these messages of one phone have an answer, while more than half of the send buffer
    /// is in use.
    async fn answers_without_room(
        change: impl FnOnce(&mut StandIn),
        messages: &[&[u8]],
    ) -> Vec<Vec<u8>> {
        let (mut bench, _orders) = bench(false).await;
        change(&mut bench.thread.signalling);
        bench.thread.has_room = |_| false;
        let (phone, _) = phone();
        for message in messages {
            if *message == REFUSED {
                bench.thread.carry_out(order(Lane::Emergency, 1));
                continue;
            }
            phone.send_to(message, bench.address).unwrap();
            wait_for_a_packet(&bench.thread.sockets.phones);
            bench.thread.read(&mut [0; 9]);
        }
        // Everything has left before this, and comes in order.
        bench.thread.has_room = |_| true;
        phone.send_to(b"the end", bench.address).unwrap();
        wait_for_a_packet(&bench.thread.sockets.phones);
        bench.thread.read(&mut [0; 9]);
        let answers = tokio::task::spawn_blocking(move || {
            let answers = std::iter::from_fn(|| Some(hear(&phone).0));
            answers.take_while(|answer| answer != b"7").collect()
        });
        answers.await.unwrap()
    }

    fn knows_the_phone(signalling: &mut StandIn) {
        signalling.known.push(HERE.into());
    }

    #[tokio::test]
    async fn without_room_only_known_phones_get_an_answer() {
        let messages = [&b"x"[..], b"xx"];
        let answers = answers_without_room(|_| {}, &messages).await;
        assert!(answers.is_empty(), "{answers:?}");
        let answers = answers_without_room(knows_the_phone, &messages).await;
        assert_eq!(answers, [b"1", b"2"]);
        let elsewhere = |it: &mut StandIn| it.known.push([192, 168, 1, 5].into());
        let answers = answers_without_room(elsewhere, &messages).await;
        assert!(answers.is_empty(), "{answers:?}");
    }

    /// The first answer asks for a signature, and waits for room like all others. This is the one
    /// after it, and the leg is open by the time when it leaves.
    #[tokio::test]
    async fn a_stranger_whose_call_for_help_has_begun_gets_an_answer_without_room() {
        let answers = answers_without_room(|it| it.knows_callers = true, &[b"xx", b"000"]).await;
        assert_eq!(answers, [b"3"]);
    }

    /// Nobody is there any more when the last answer leaves. That is so only for this one.
    #[tokio::test]
    async fn a_stranger_who_is_refused_hears_so_without_room() {
        let messages = [&b"000"[..], REFUSED, b"xx"];
        let answers = answers_without_room(|it| it.knows_callers = true, &messages).await;
        assert_eq!(answers, [&b"3"[..], b"503"]);
    }

    /// The stand-in asks the same each time.
    #[tokio::test]
    async fn without_room_a_known_phone_is_asked_once() {
        let answers = answers_without_room(knows_the_phone, &[b"?", b"?", b"xx"]).await;
        assert_eq!(answers, [&b"OPTIONS sip:phone SIP/2.0"[..], b"2"]);
        let answers = answers_without_room(|_| {}, &[b"?"]).await;
        assert!(answers.is_empty(), "{answers:?}");
    }

    /// Such as an adapter with eight phones, when one of them calls for help.
    #[tokio::test]
    async fn without_room_eight_questions_and_ten_other_packets_leave() {
        let questions: [&[u8]; 8] = [b"?1", b"?2", b"?3", b"?4", b"?5", b"?6", b"?7", b"?8"];
        let messages = [&questions[..], &[&b"x"[..]; 10]].concat();
        let answers = answers_without_room(knows_the_phone, &messages).await;
        assert_eq!(answers.len(), 18, "{answers:?}");
    }

    #[tokio::test]
    async fn a_known_phone_that_says_very_much_waits_for_room_as_well() {
        let answers = answers_without_room(knows_the_phone, &[&b"x"[..]; 15]).await;
        assert_eq!(answers, [b"1"; 10]);
        // With room, there is an answer to everything.
        let (mut bench, _orders) = bench(false).await;
        knows_the_phone(&mut bench.thread.signalling);
        let (phone, _) = phone();
        for _ in 0..15 {
            phone.send_to(b"x", bench.address).unwrap();
            wait_for_a_packet(&bench.thread.sockets.phones);
            bench.thread.read(&mut [0; 9]);
        }
        let answers = tokio::task::spawn_blocking(move || (0..15).all(|_| hear(&phone).0 == b"1"));
        assert!(answers.await.unwrap());
    }

    /// The first thing that `Sip` hears, so that the first call finds its phone.
    #[tokio::test]
    async fn phones_are_where_the_last_engine_has_seen_them() {
        // With two, it breaks. Then they have to sign in again, and everything else goes on.
        let pulse = Pulse::default();
        for (phones, homes) in [(1, 0), (0, 1), (2, 1)] {
            let (mut bench, orders) = bench(false).await;
            bench.thread.before.places = Places {
                phones: vec![was_here(1); phones],
                homes: vec![home(1); homes],
                lines: Vec::new(),
            };
            let orders = orders.unwrap();
            orders.send(order(Lane::Ordinary, 1)).unwrap();
            drop(orders);
            let run = bench.thread.run(pending(), &pulse);
            time::timeout(LONG, run).await.unwrap();
            let told = bench.told.take();
            assert_eq!(told[0], Told::Restored(phones, homes));
            assert_eq!(*told.last().unwrap(), Told::Order(1));
        }
    }

    #[tokio::test]
    async fn whoever_has_called_before_the_start_comes_before_all_others() {
        let pulse = Pulse::default();
        let (mut bench, orders) = bench(false).await;
        bench.thread.before.places.homes = vec![home(1)];
        let [(early, there), (phone, remote)] = [phone(), phone()];
        bench.thread.early = vec![(there, [b'x'; 3].into()), (there, [b'x'; 2].into())];
        phone.send_to(b"x", bench.address).unwrap();
        let answers = tokio::task::spawn_blocking(move || {
            hear(&phone);
            drop(orders);
            [hear(&early).0, hear(&early).0]
        });
        let run = bench.thread.run(pending(), &pulse);
        time::timeout(LONG, run).await.unwrap();
        assert_eq!(answers.await.unwrap(), [b"3", b"2"]);
        let received = |remote, length| Told::Received(Path::Udp { socket: 0, remote }, length);
        let expected = [
            Told::Restored(0, 1),
            received(there, 3),
            received(there, 2),
            received(remote, 1),
        ];
        assert_eq!(bench.told.take(), expected);
    }

    /// Until a packet is there. It stays there, and the runtime does not hear of it.
    fn wait_for_a_packet(socket: impl AsFd) {
        let start = Instant::now();
        while recvfrom(&socket, &mut [0; 1], RecvFlags::PEEK).is_err() {
            assert!(start.elapsed() < LONG, "it does not come");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[tokio::test]
    async fn what_phones_have_said_before_the_stop_is_still_heard() {
        let pulse = Pulse::default();
        let (bench, orders) = bench(false).await;
        let (phone, remote) = phone();
        let socket = bench.thread.sockets.phones.as_fd();
        let socket = socket.try_clone_to_owned().unwrap();
        // As when the thread was busy: the runtime has not looked since this came, and the exchange
        // ends at once.
        let stop = async {
            phone.send_to(b"000", bench.address).unwrap();
            wait_for_a_packet(&socket);
            drop(orders);
        };
        let run = bench.thread.run(stop, &pulse);
        time::timeout(LONG, run).await.unwrap();
        let path = Path::Udp { socket: 0, remote };
        assert_eq!(bench.told.take(), [Told::Received(path, 3)]);
        // In this order, or the exchange could have ended before the call.
        let call = calls(leg(Lane::Emergency, 1), STRANGER, false);
        let urgent = std::iter::from_fn(|| bench.events.next_urgent());
        assert!(urgent.eq([Input::Signal(call), Input::Stop]));
    }

    #[tokio::test]
    async fn once_the_exchange_has_ended_calls_are_left_for_the_next_engine() {
        let pulse = Pulse::default();
        let (bench, _orders) = bench(false).await;
        let (phone, _) = phone();
        phone.send_to(b"000", bench.address).unwrap();
        wait_for_a_packet(&bench.thread.sockets.phones);
        drop(bench.events);
        let run = bench.thread.run(ready(()), &pulse);
        time::timeout(LONG, run).await.unwrap();
        assert_eq!(bench.told.take(), []);
    }

    #[tokio::test]
    async fn the_disk_hears_where_the_phones_are() {
        let found = |files: &MadeUp| {
            let copy = files.power_cut(&mut types::Repeatable::new(1));
            let now = Clock::start().now().wall;
            let Places {
                phones,
                homes,
                lines,
            } = Kept::open_somewhere(copy).read_phones(now);
            assert_eq!((homes.len(), lines.len()), (phones.len(), phones.len()));
            phones.len()
        };
        let pulse = Pulse::default();
        // At the end, whoever has asked for it.
        let (bench, orders) = bench(false).await;
        drop(orders);
        bench.thread.run(pending(), &pulse).await;
        assert_eq!(found(&bench.files), 0);
        bench.disk.run();
        assert_eq!(found(&bench.files), 1);

        // And in the middle, because nobody asks before a fault.
        let (mut bench, orders) = self::bench(false).await;
        bench.thread.clock = Clock::started(PHONES_EVERY);
        let disk = std::thread::spawn(|| bench.disk.run());
        let files = bench.files;
        let is_known = async {
            while found(&files) == 0 {
                time::sleep(Duration::from_millis(1)).await;
            }
        };
        tokio::select! {
            () = bench.thread.run(pending(), &pulse) => panic!("it has ended"),
            known = time::timeout(LONG, is_known) => known.unwrap(),
        }
        drop(orders);
        disk.join().unwrap();

        // And at once when there is another site.
        let (mut bench, _orders) = self::bench(false).await;
        let (use_it, _in_use) = mpsc::channel(1);
        let site = Arc::new(crate::test_support::site());
        let order = Order::Site(site, ComesFrom::Server, use_it);
        bench.thread.carry_out(order);
        drop(bench.thread);
        bench.disk.run();
        assert_eq!(found(&bench.files), 1);
    }

    /// Each of the three ways in breaks once, after it has given something.
    #[tokio::test]
    async fn after_a_panic_only_what_recovering_gives_goes_out_and_all_else_goes_on() {
        let pulse = Pulse::default();
        let (mut bench, orders) = bench(false).await;
        bench.thread.signalling.due = Some(Duration::ZERO);
        let orders = orders.unwrap();
        orders.send(order(Lane::Ordinary, BROKEN.into())).unwrap();
        orders.send(order(Lane::Ordinary, 1)).unwrap();
        let (phone, remote) = phone();
        phone.send_to(&[BROKEN], bench.address).unwrap();
        phone.send_to(b"ok", bench.address).unwrap();
        let answer = tokio::task::spawn_blocking(move || {
            let answer = hear(&phone).0;
            drop(orders);
            answer
        });
        let run = bench.thread.run(pending(), &pulse);
        time::timeout(LONG, run).await.unwrap();
        // The answer to the message that broke never came.
        assert_eq!(answer.await.unwrap(), b"2");
        let path = Path::Udp { socket: 0, remote };
        let mut told = bench.told.take();
        let due = told.iter().position(|told| *told == Told::Due).unwrap();
        let after_due = told.drain(due..due + 3).collect::<Vec<_>>();
        // The phone of the leg that broke has to hear of it.
        let end = || Told::Order(BROKEN_LEG);
        assert_eq!(after_due, [Told::Due, Told::Recovered(0, 0), end()]);
        assert_eq!(
            told,
            [
                Told::Order(BROKEN.into()),
                Told::Recovered(0, 1),
                end(),
                Told::Order(1),
                Told::Received(path, 1),
                Told::Recovered(1, 1),
                end(),
                Told::Received(path, 2),
            ]
        );
        let events: Vec<_> = std::iter::from_fn(|| bench.events.next()).collect();
        let broken = events.iter().filter(|e| **e == Input::Signal(broken()));
        // One for each that broke, and the one of the message that did not.
        assert_eq!((broken.count(), events.len()), (3, 4));
    }

    fn quiet(lane: Lane) -> Input {
        let leg = leg(lane, 0);
        Input::Signal(SignalEvent::Confirmed { leg })
    }

    impl Bench {
        /// Until only the ends of calls fit.
        fn fill(&self, lane: Lane) {
            while self.thread.to_exchange.send(quiet(lane)).is_ok() {}
        }

        /// What else there is, and leaves nothing.
        fn heard(&self) -> Vec<Input> {
            let all = std::iter::from_fn(|| self.events.next());
            let others = all.filter(|e| LANES.iter().all(|lane| *e != quiet(*lane)));
            others.collect()
        }

        fn says(&mut self, event: SignalEvent) {
            self.thread.step(|_, _, out| out.events.push(event));
        }
    }

    const STRANGER: Caller = Caller::Stranger(WayIn::LocalNetwork);

    fn calls(leg: LegId, from: Caller, is_at_home: bool) -> SignalEvent {
        SignalEvent::Called {
            leg,
            record: record(),
            from,
            address: Where::Direct(HERE.into()),
            is_at_home,
            dialled: Dialled::parse("000").unwrap(),
            unknown: None,
            shown: None,
            sdp: None,
        }
    }

    fn in_vain(from: Caller, is_at_home: bool, count: u32) -> SignalEvent {
        SignalEvent::InVain {
            record: record(),
            from,
            address: Where::Direct(HERE.into()),
            is_at_home,
            dialled: Dialled::parse("000").unwrap(),
            count,
        }
    }

    #[tokio::test]
    async fn what_does_not_fit_ends_its_leg_on_both_sides() {
        let (mut bench, _orders) = bench(false).await;
        for lane in LANES {
            bench.fill(lane);
            let (rings, called, gone) = (leg(lane, 5), leg(lane, 6), leg(lane, 7));
            let early = None;
            bench.says(SignalEvent::Rings { leg: rings, early });
            assert_eq!(bench.told.take(), [Told::Order(5)]);
            bench.says(calls(called, STRANGER, false));
            assert_eq!(bench.told.take(), [Told::Order(6)]);
            let why = Gone::HungUp;
            let hung_up = SignalEvent::Gone { leg: gone, why };
            bench.says(hung_up.clone());
            assert_eq!(bench.told.take(), []);
            // What does not fit while a leg is ended counts as well.
            let [first, second] = [RINGS_ANOTHER, RINGS_ANOTHER + 1].map(|n| leg(lane, n));
            bench.says(SignalEvent::Rings {
                leg: first,
                early: None,
            });
            assert_eq!(
                bench.told.take(),
                [first, second].map(|leg| Told::Order(leg.n))
            );
            // The exchange never heard of the call that did not fit itself, and never has to.
            let broken = |leg| {
                let why = Gone::Broken;
                SignalEvent::Gone { leg, why }
            };
            let expected = [broken(rings), hung_up, broken(first), broken(second)];
            assert_eq!(bench.heard(), expected.map(Input::Signal));
        }
    }

    #[tokio::test]
    async fn signalling_gets_back_each_call_for_help_that_found_no_room() {
        let (mut bench, _orders) = bench(false).await;
        for lane in LANES {
            bench.fill(lane);
        }
        let phone = || Caller::Device(device(1));
        // Signalling itself has refused these three.
        let refused = in_vain(phone(), false, 3);
        for event in [
            calls(leg(Lane::Emergency, 1), phone(), true),
            refused.clone(),
            calls(leg(Lane::Ordinary, 2), phone(), true),
            calls(leg(Lane::Emergency, 3), STRANGER, false),
        ] {
            bench.says(event);
        }
        assert_eq!(bench.told.take(), [1, 2, 3].map(Told::Order));
        let expected = [
            in_vain(phone(), true, 1),
            refused,
            in_vain(STRANGER, false, 1),
        ];
        assert_eq!(bench.thread.signalling.in_vain, expected);

        // A fault there does not keep the call.
        bench.thread.signalling.breaks_for_one_in_vain = true;
        bench.says(calls(leg(Lane::Emergency, 4), phone(), true));
        let expected = [
            Told::Recovered(0, 0),
            Told::Order(BROKEN_LEG),
            Told::Order(4),
        ];
        assert_eq!(bench.told.take(), expected);
        assert_eq!(bench.heard(), [Input::Signal(broken())]);
    }

    #[tokio::test]
    async fn the_last_places_are_for_calls_for_help_and_not_for_those_in_vain() {
        let (mut bench, _orders) = bench(false).await;
        bench.fill(Lane::Emergency);
        bench.says(calls(leg(Lane::Emergency, 1), STRANGER, false));
        assert_eq!(bench.events.next(), Some(quiet(Lane::Emergency)));
        bench.thread.step(StandIn::due);
        let call = calls(leg(Lane::Emergency, 2), STRANGER, false);
        bench.says(call.clone());
        assert_eq!(bench.heard(), [Input::Signal(call)]);
        bench.thread.step(StandIn::due);
        let expected = Input::Signal(in_vain(STRANGER, false, 1));
        assert_eq!(bench.heard(), [expected]);
    }

    /// It can end as soon as it hears that. Without room, the engine ends all the same.
    #[tokio::test]
    async fn the_exchange_hears_of_all_calls_for_help_before_it_has_to_stop() {
        let pulse = Pulse::default();
        for has_room in [true, false] {
            let (mut bench, _orders) = bench(false).await;
            bench.fill(Lane::Emergency);
            for (n, from) in [(1, STRANGER), (2, Caller::Device(device(1)))] {
                bench.says(calls(leg(Lane::Emergency, n), from, false));
            }
            if has_room {
                assert_eq!(bench.heard(), []);
            }
            let events = bench.events;
            let run = bench.thread.run(ready(()), &pulse);
            time::timeout(LONG, run).await.unwrap();
            let all = std::iter::from_fn(|| events.next());
            let events: Vec<_> = all.filter(|it| *it != quiet(Lane::Emergency)).collect();
            let calls = [STRANGER, Caller::Device(device(1))];
            let calls = calls.map(|from| Input::Signal(in_vain(from, false, 1)));
            let calls = calls.into_iter().filter(|_| has_room);
            let expected: Vec<_> = calls.chain([Input::Stop]).collect();
            assert_eq!(events, expected);
        }
    }

    /// The real one, and nothing else happens meanwhile.
    #[tokio::test]
    async fn later_the_exchange_hears_of_a_call_that_found_no_room() {
        let pulse = Pulse::default();
        let (bench, orders) = bench(false).await;
        bench.fill(Lane::Emergency);
        let old = bench.thread;
        let mut thread = NetworkThread {
            signalling: new_sip(Arc::new(crate::test_support::site())),
            clock: old.clock,
            sockets: old.sockets,
            apps: old.apps,
            has_room: old.has_room,
            rung: old.rung,
            orders: old.orders,
            to_exchange: old.to_exchange,
            crowd: old.crowd,
            goodbye: old.goodbye,
            before: old.before,
            early: old.early,
            has_site: old.has_site,
            addresses: old.addresses,
            names: old.names,
            found: old.found,
            disk: old.disk,
            state: old.state,
        };
        let call = calls(leg(Lane::Emergency, 1), STRANGER, false);
        thread.step(|_, _, out| out.events.push(call));
        let events = bench.events;
        while events.next().is_some() {}
        let run = thread.run(pending(), &pulse);
        let exchange = async {
            let comes = async {
                loop {
                    match events.next() {
                        Some(event) => break event,
                        None => time::sleep(Duration::from_millis(1)).await,
                    }
                }
            };
            let event = time::timeout(LONG, comes).await;
            drop(orders);
            event.unwrap()
        };
        let ((), event) = tokio::join!(run, exchange);
        assert_eq!(event, Input::Signal(in_vain(STRANGER, false, 1)));
    }

    #[tokio::test]
    async fn a_leg_that_breaks_while_another_is_ended_is_ended_as_well() {
        let (mut bench, _orders) = bench(false).await;
        bench.fill(Lane::Ordinary);
        let (leg, early) = (leg(Lane::Ordinary, BROKEN.into()), None);
        bench.says(SignalEvent::Rings { leg, early });
        let expected = [
            Told::Order(BROKEN.into()),
            Told::Recovered(0, 1),
            Told::Order(BROKEN_LEG),
        ];
        assert_eq!(bench.told.take(), expected);
    }

    fn here(n: u8, contact: u64) -> SignalEvent {
        SignalEvent::Registered {
            device: device(n),
            contact: ContactId(contact),
            address: HERE.into(),
        }
    }

    /// `Sip` says it once, and a phone that the exchange does not know never rings.
    #[tokio::test]
    async fn no_phone_is_forgotten_while_there_is_no_room() {
        let pulse = Pulse::default();
        let (mut bench, _orders) = bench(false).await;
        bench.fill(Lane::Ordinary);
        let left = SignalEvent::Unregistered { device: device(2) };
        for event in [here(1, 1), here(2, 2), left.clone(), here(1, 3)] {
            bench.says(event);
        }
        assert_eq!(bench.heard(), []);
        // Only the last word about each phone counts.
        let events = bench.events;
        bench.thread.run(ready(()), &pulse).await;
        let events: Vec<_> = std::iter::from_fn(|| events.next()).collect();
        let expected = [Input::Stop, Input::Signal(here(1, 3)), Input::Signal(left)];
        assert_eq!(events, expected);
    }

    /// `Sip` says this once as well.
    #[tokio::test]
    async fn the_last_word_about_each_place_waits_for_room() {
        use ContactState::{Alive, Closed, Failed};
        let pulse = Pulse::default();
        let (mut bench, _orders) = bench(false).await;
        bench.fill(Lane::Ordinary);
        let is = |contact, state| {
            let contact = ContactId(contact);
            SignalEvent::Contact { contact, state }
        };
        for (contact, state) in [(1, Failed), (2, Failed), (3, Failed), (1, Alive)] {
            bench.says(is(contact, state));
        }
        // Two phones sign in again, and one of them is gone right after that.
        for event in [here(5, 3), here(6, 2), is(2, Closed)] {
            bench.says(event);
        }
        assert_eq!(bench.heard(), []);
        let events = bench.events;
        bench.thread.run(ready(()), &pulse).await;
        let events: Vec<_> = std::iter::from_fn(|| events.next()).collect();
        let expected = [here(5, 3), here(6, 2), is(1, Alive), is(2, Closed)];
        let expected = expected.map(Input::Signal).into_iter();
        let expected: Vec<_> = std::iter::once(Input::Stop).chain(expected).collect();
        assert_eq!(events, expected);
    }

    #[tokio::test]
    async fn what_waits_for_room_does_not_grow_without_a_limit() {
        let (mut bench, _orders) = bench(false).await;
        bench.fill(Lane::Ordinary);
        let most = limits::PHONES_SIGNED_IN;
        for contact in (0..).map(ContactId).take(most + 5) {
            let state = ContactState::Failed;
            bench.says(SignalEvent::Contact { contact, state });
        }
        let first = bench.thread.state.contacts.first_key_value();
        assert_eq!(first.map(|(contact, _)| *contact), Some(ContactId(5)));
        assert_eq!(bench.thread.state.contacts.len(), most);
    }

    #[tokio::test]
    async fn new_calls_are_refused_while_too_much_is_waiting() {
        let (mut bench, _orders) = bench(false).await;
        let (phone, remote) = phone();
        let path = Path::Udp { socket: 0, remote };
        // Also while it is the lane for calls for help that is full.
        for lane in LANES {
            for new_calls in [NewCalls::CallsBack, NewCalls::All] {
                match new_calls {
                    NewCalls::All => drop(bench.heard()),
                    _ => bench.fill(lane),
                }
                phone.send_to(b"x", bench.address).unwrap();
                bench.thread.sockets.phones.readable().await.unwrap();
                bench.thread.read(&mut [0; 9]);
                let expected = [Told::Take(new_calls), Told::Received(path, 1)];
                assert_eq!(bench.told.take(), expected);
            }
        }
    }

    #[tokio::test]
    async fn a_new_site_is_in_use_before_it_says_so() {
        let (mut bench, _orders) = bench(false).await;
        let mut use_site = |revision, from| {
            let site = Site {
                revision,
                ..crate::test_support::site()
            };
            let (use_it, mut in_use) = mpsc::channel(1);
            let order = Order::Site(Arc::new(site), from, use_it);
            bench.thread.carry_out(order);
            let told = bench.told.take();
            assert_eq!(told.first(), Some(&Told::Site(revision, from)));
            in_use.try_recv().is_ok()
        };
        assert!(use_site(3, ComesFrom::Server));
        assert!(use_site(4, ComesFrom::Disk));
        // One that breaks something is not in use.
        assert!(!use_site(BROKEN.into(), ComesFrom::Server));
    }

    /// Also if the disk was so slow that the engine has begun without them.
    fn used_up() -> UsedUp {
        UsedUp {
            left: Duration::from_secs(4000),
            minutes: vec![(Budget::Site, 7)],
        }
    }

    #[tokio::test]
    async fn the_exchange_hears_of_earlier_calls_for_help_and_who_was_at_home() {
        for is_late in [false, true] {
            let (mut bench, orders) = bench(false).await;
            let (attempts, expected): (Vec<_>, Vec<_>) = attempts().into_iter().unzip();
            let places = Places {
                phones: vec![was_here(1)],
                homes: vec![home(1); 3],
                lines: Vec::new(),
            };
            let minutes = vec![used_up()];
            let before = Before {
                places,
                attempts,
                minutes: minutes.clone(),
                may_sign_in: true,
            };
            if is_late {
                bench.thread.tell_the_disk();
                assert_eq!((bench.told.take(), bench.events.next()), (vec![], None));
                bench.thread.disk.comes_late(before);
                bench.thread.tell_the_disk();
                bench.thread.tell_the_disk();
            } else {
                bench.thread.before = before;
                // It comes before all that a phone says.
                let (phone, _) = phone();
                phone.send_to(b"x", bench.address).unwrap();
                let calls = async {
                    while bench.told.0.lock().unwrap().len() < 2 {
                        time::sleep(Duration::from_millis(1)).await;
                    }
                    drop(orders);
                };
                let pulse = Pulse::default();
                tokio::join!(bench.thread.run(pending(), &pulse), calls);
            }
            assert_eq!(bench.told.take()[0], Told::Restored(1, 3));
            let events: Vec<_> = std::iter::from_fn(|| bench.events.next()).collect();
            // Calls for help are urgent, and the minutes only have to come before what phones say.
            let [Input::Attempts(earlier), Input::UsedUp(heard), rest @ ..] = &events[..] else {
                panic!("{events:?}");
            };
            assert_eq!(*earlier, expected);
            // They have gone on for a moment.
            assert_eq!(heard[0].minutes, minutes[0].minutes);
            assert_eq!(rest.len(), if is_late { 0 } else { 1 });
        }
    }

    /// The disk has none, or it is so slow that the engine has begun without what is on it.
    #[tokio::test]
    async fn where_the_phones_were_waits_for_the_first_site() {
        for is_late in [false, true] {
            let (mut bench, orders) = bench(false).await;
            bench.thread.has_site = false;
            let (attempts, expected): (Vec<_>, Vec<_>) = attempts().into_iter().unzip();
            let places = Places {
                phones: vec![was_here(1)],
                homes: vec![home(1)],
                lines: Vec::new(),
            };
            let before = Before {
                places,
                attempts,
                minutes: Vec::new(),
                may_sign_in: true,
            };
            if is_late {
                bench.thread.disk.comes_late(before);
            } else {
                bench.thread.before = before;
            }
            let (phone, remote) = phone();
            phone.send_to(b"x", bench.address).unwrap();
            let told = bench.told.clone();
            let site = Arc::new(crate::test_support::site());
            let comes = Told::Site(site.revision, ComesFrom::Server);
            let server = async {
                while told.0.lock().unwrap().is_empty() {
                    time::sleep(Duration::from_millis(1)).await;
                }
                let without_a_site = told.take();
                let (use_it, _in_use) = mpsc::channel(1);
                let order = Order::Site(site, ComesFrom::Server, use_it);
                orders.unwrap().send(order).unwrap();
                without_a_site
            };
            let pulse = Pulse::default();
            let run = bench.thread.run(pending(), &pulse);
            let both = async { tokio::join!(run, server) };
            let ((), without_a_site) = time::timeout(LONG, both).await.unwrap();
            let path = Path::Udp { socket: 0, remote };
            assert_eq!(without_a_site, [Told::Received(path, 1)]);
            assert_eq!(bench.told.take(), [comes, Told::Restored(1, 1)]);
            let events: Vec<_> = std::iter::from_fn(|| bench.events.next()).collect();
            // It is urgent, so it comes before what the phone has said in the meantime.
            assert_eq!(events.first(), Some(&Input::Attempts(expected)));
        }
    }

    /// The real one, with a phone that is signed in away from home.
    #[test]
    fn the_next_engine_knows_the_homes_and_ends_none_for_a_site_from_the_disk() {
        let phone = DeviceId::parse("d3f9c2a81b7e4d605").unwrap();
        let without = || Site {
            extensions: Vec::new(),
            groups: Vec::new(),
            ..crate::test_support::site()
        };
        let mut sip = new_sip(Arc::new(crate::test_support::site()));
        let (now, mut out) = (Clock::start().now(), Out::default());
        let [there, at_home] =
            [[192, 168, 1, 5], [192, 168, 1, 9]].map(|it| Where::Direct(it.into()));
        let kept = Places {
            phones: vec![desk_phone_was_here()],
            homes: vec![Home {
                device: phone.clone(),
                address: at_home,
                missing: Duration::from_secs(7),
            }],
            lines: Vec::new(),
        };
        // The places are of an engine that did not write down with which password, or the phone has
        // another one by now.
        let digest = SipDigest::parse(&"0".repeat(32)).unwrap();
        for signed_with in [None, Some(DigestSum::of(&digest))] {
            let mut others = kept.clone();
            others.phones[0].signed_with = signed_with;
            Signalling::restore(&mut sip, now, others.clone(), &mut out);
            others.phones.clear();
            assert_eq!(sip.places(now), others);
        }
        Signalling::restore(&mut sip, now, kept.clone(), &mut out);
        assert_eq!(sip.places(now), kept);
        for (from, stays) in [(ComesFrom::Disk, true), (ComesFrom::Server, false)] {
            Signalling::site(&mut sip, now, Arc::new(without()), from, &mut out);
            assert!(!sip.is_at_home(&phone, there));
            assert_eq!(sip.is_at_home(&phone, at_home), stays, "{from:?}");
        }
    }

    #[tokio::test]
    async fn it_says_who_has_signed_in_and_who_may_not() {
        let (mut bench, _orders) = bench(false).await;
        let (say, seen) = oneshot::channel();
        let before = Seen {
            legs: 3,
            ..Seen::default()
        };
        bench.thread.carry_out(Order::Look(before, say));
        let expected = Seen {
            legs: 3,
            emergency_legs: 0,
            phones: vec![signed_in(device(1))],
            lines: vec![line_status()],
            dropped: vec![(HERE.into(), 5)],
            strangers_may_call_anyway: true,
            ..Seen::default()
        };
        assert_eq!(seen.await, Ok(expected));
    }

    #[test]
    fn a_line_is_as_it_is_since_a_time_of_day() {
        let LineStatus { trunk, since, .. } = line_status();
        assert_eq!(trunk, TrunkId(1));
        assert_eq!(since, Timestamp::UNIX_EPOCH + Duration::from_secs(90));
    }

    impl Bench {
        /// Opens ports for so many lines.
        async fn with_lines(mut self, count: u16) -> (Self, Vec<SocketAddr>) {
            let mut addresses = Vec::new();
            for _ in 0..count {
                let socket = UdpSocket::bind((HERE, 0)).await.unwrap();
                addresses.push(socket.local_addr().unwrap());
                self.thread.sockets.lines.push(socket);
            }
            (self, addresses)
        }
    }

    /// Half of the buffer of one socket is in use, and that is the one with this time to live.
    const IS_FULL: u32 = 7;

    fn is_not_full(socket: &UdpSocket) -> bool {
        socket.ttl().unwrap() != IS_FULL
    }

    /// Otherwise a flood that comes to one of them would keep all others from being called.
    #[tokio::test]
    async fn each_port_answers_for_itself_however_full_another_one_is() {
        let (bench, _orders) = bench(false).await;
        let (mut bench, lines) = bench.with_lines(2).await;
        bench.thread.has_room = is_not_full;
        let ports = [bench.address, lines[0], lines[1]];
        for full in 0..3 {
            for number in 0..3 {
                let socket = bench.thread.sockets.get(number).unwrap();
                let ttl = if number == full { IS_FULL } else { 64 };
                socket.set_ttl(ttl).unwrap();
            }
            let (provider, remote) = phone();
            for port in ports {
                provider.send_to(b"x", port).unwrap();
            }
            for number in 0..3 {
                wait_for_a_packet(bench.thread.sockets.get(number).unwrap());
            }
            bench.thread.read(&mut [0; 9]);
            let told = [0, 1, 2].map(|socket| Told::Received(Path::Udp { socket, remote }, 1));
            assert_eq!(bench.told.take(), told);
            let answers = tokio::task::spawn_blocking(move || [hear(&provider), hear(&provider)]);
            let expected = ports.into_iter().zip(0..).filter(|port| port.1 != full);
            let expected: Vec<_> = expected.map(|port| (b"1".to_vec(), port.0)).collect();
            assert_eq!(answers.await.unwrap(), expected[..]);
        }
    }

    /// Nobody else can take what keeps a way open, because it goes to each line every few seconds.
    #[tokio::test]
    async fn without_room_no_way_through_a_router_is_kept_open() {
        let answers = answers_without_room(knows_the_phone, &[b"keep open", b"xx"]).await;
        assert_eq!(answers, [b"2"]);
    }

    /// Whoever says something at a port that there is not cannot be answered, and nothing breaks.
    #[tokio::test]
    async fn a_packet_for_a_port_that_is_not_there_is_lost() {
        let (bench, _orders) = bench(false).await;
        let (mut bench, _) = bench.with_lines(1).await;
        let (phone, remote) = phone();
        for socket in [2, 1] {
            let path = Path::Udp { socket, remote };
            bench.thread.step(|_, _, out| {
                let packet = socket.to_string();
                out.packets.push((path, packet.into()));
            });
        }
        let first = tokio::task::spawn_blocking(move || hear(&phone).0);
        assert_eq!(first.await.unwrap(), b"1");
    }

    /// In this order: nothing that is known from before may lead back to this machine.
    #[tokio::test]
    async fn at_the_start_lines_hear_of_this_machine_first() {
        for may in [true, false] {
            let pulse = Pulse::default();
            let (mut bench, orders) = bench(false).await;
            bench.thread.before.may_sign_in = may;
            bench.thread.before.places.lines = vec![line_at(1)];
            let (of_lines, told) = (bench.of_lines.clone(), bench.told.clone());
            let watch = async {
                while told.0.lock().unwrap().is_empty() {
                    time::sleep(Duration::from_millis(1)).await;
                }
                let at_start = of_lines.take();
                // Such as one in a VPN.
                let more = Addresses::from([HERE.into(), [10, 8, 0, 1].into()]);
                bench.machine.send(more).unwrap();
                while of_lines.0.lock().unwrap().is_empty() {
                    time::sleep(Duration::from_millis(1)).await;
                }
                drop(orders);
                at_start
            };
            let run = bench.thread.run(pending(), &pulse);
            let both = async { tokio::join!(run, watch) };
            let ((), at_start) = time::timeout(LONG, both).await.unwrap();
            assert_eq!(at_start, [OfLines::Machine(1), OfLines::MaySignIn(may)]);
            assert_eq!(bench.of_lines.take(), [OfLines::Machine(2)]);
            assert_eq!(bench.told.take(), [Told::Restored(0, 0)]);
        }
    }

    /// One that breaks `Sip` does not end the thread.
    #[tokio::test]
    async fn a_line_hears_where_its_server_is() {
        let pulse = Pulse::default();
        let (bench, orders) = bench(false).await;
        let nowhere = LineAt {
            addresses: Vec::new(),
            ..line_at(1)
        };
        let all = [nowhere, line_at(1), line_at(2)];
        for found in &all {
            bench.found.try_send(found.clone()).unwrap();
        }
        let of_lines = bench.of_lines.clone();
        let watch = async {
            while of_lines.0.lock().unwrap().len() < 2 + all.len() {
                time::sleep(Duration::from_millis(1)).await;
            }
            drop(orders);
        };
        let run = bench.thread.run(pending(), &pulse);
        let both = async { tokio::join!(run, watch) };
        time::timeout(LONG, both).await.unwrap();
        let expected = [OfLines::Machine(1), OfLines::MaySignIn(false)].into_iter();
        let expected: Vec<_> = expected.chain(all.map(OfLines::IsAt)).collect();
        assert_eq!(bench.of_lines.take(), expected);
    }

    /// Without a port for them, no line can be used, and no name server hears of them.
    #[tokio::test]
    async fn names_are_looked_up_for_the_site_that_is_in_use() {
        for (ports, lines) in [(1, 1), (0, 0)] {
            let (bench, _orders) = bench(false).await;
            let (mut bench, _) = bench.with_lines(ports).await;
            let mut use_site = |revision: u64| {
                let mut site = crate::test_support::site();
                site.revision = revision;
                site.trunks[0].server = "sip.example".into();
                let (use_it, _in_use) = mpsc::channel(1);
                let order = Order::Site(Arc::new(site), ComesFrom::Server, use_it);
                bench.thread.carry_out(order);
                let is_new = bench.names.has_changed().unwrap();
                (is_new, bench.names.borrow_and_update().len())
            };
            // One that breaks something is not in use.
            assert_eq!(use_site(BROKEN.into()), (false, 0));
            assert_eq!(use_site(3), (lines > 0, lines));
            // Whoever changes a phone does not make anybody look up a name.
            assert_eq!(use_site(4), (false, lines));
        }
    }

    /// Most providers say no to a sign-out before they take it.
    #[tokio::test]
    async fn at_the_stop_lines_are_signed_out_and_what_they_say_is_read() {
        let pulse = Pulse::default();
        // After a failure the next engine is back at once, and signs in again.
        for is_asked in [true, false] {
            let (bench, orders) = bench(false).await;
            let (mut bench, lines) = bench.with_lines(2).await;
            bench.thread.signalling.lines = 2;
            bench.thread.goodbye = LONG;
            let clock = bench.thread.clock;
            let ((phone, _), (provider, remote)) = (phone(), phone());
            let events = bench.events;
            let run = async {
                match is_asked {
                    true => bench.thread.run(ready(()), &pulse).await,
                    false => bench.thread.run(pending(), &pulse).await,
                }
            };
            let others = async {
                while is_asked && events.next() != Some(Input::Stop) {
                    time::sleep(Duration::from_millis(1)).await;
                }
                drop(orders);
                // The thread notices that, and from then on no phone is read.
                time::sleep(Duration::from_millis(50)).await;
                phone.send_to(b"call", bench.address).unwrap();
                for line in &lines {
                    // Whoever serves this port has ended by itself without a line.
                    let _ = provider.send_to(b"no", line);
                }
            };
            time::timeout(LONG, async { tokio::join!(run, others) })
                .await
                .unwrap();
            assert!(clock.now().since_start < LONG);
            let answers = [1, 2].map(|socket| Told::Received(Path::Udp { socket, remote }, 2));
            let answers = answers.into_iter().filter(|_| is_asked);
            assert_eq!(bench.told.take(), answers.collect::<Vec<_>>());
            let of_lines = bench.of_lines.take();
            assert_eq!(of_lines.contains(&OfLines::SignOut), is_asked);
        }
    }

    /// `Sip` says it once, and the exchange would go on calling over a line that is gone.
    #[tokio::test]
    async fn the_last_word_about_each_line_waits_for_room() {
        use TrunkState::{NoReply, Ready, SignInFailed};
        let pulse = Pulse::default();
        let (mut bench, _orders) = bench(false).await;
        bench.fill(Lane::Ordinary);
        let is = |n, state| {
            let trunk = TrunkId(n);
            SignalEvent::Trunk { trunk, state }
        };
        for (n, state) in [(1, Ready), (2, SignInFailed), (1, NoReply), (2, Ready)] {
            bench.says(is(n, state));
        }
        assert_eq!(bench.heard(), []);
        let events = bench.events;
        bench.thread.run(ready(()), &pulse).await;
        let events: Vec<_> = std::iter::from_fn(|| events.next()).collect();
        let expected = [
            Input::Stop,
            Input::Signal(is(1, NoReply)),
            Input::Signal(is(2, Ready)),
        ];
        assert_eq!(events, expected);
    }

    #[tokio::test]
    async fn a_timer_runs_without_any_message() {
        let pulse = Pulse::default();
        let (mut bench, orders) = bench(false).await;
        let due = Duration::from_millis(40);
        bench.thread.signalling.due = Some(due);
        let clock = bench.thread.clock;
        let run = bench.thread.run(pending(), &pulse);
        let told = bench.told.clone();
        let watch = async move {
            while told.0.lock().unwrap().is_empty() {
                time::sleep(Duration::from_millis(1)).await;
            }
            let time = clock.now().since_start;
            assert!(time >= due);
            // Not only when the thread looks by itself.
            assert!(time < due + Duration::from_millis(300), "{time:?}");
            drop(orders);
        };
        time::timeout(LONG, async { tokio::join!(run, watch) })
            .await
            .unwrap();
        assert_eq!(bench.told.take(), [Told::Due]);
    }

    #[tokio::test]
    async fn it_ends_when_the_exchange_has_ended() {
        let pulse = Pulse::default();
        let (bench, orders) = bench(false).await;
        let end = async { drop(orders) };
        let run = bench.thread.run(pending(), &pulse);
        time::timeout(LONG, async { tokio::join!(run, end) })
            .await
            .unwrap();
        assert!(bench.events.is_over());
    }

    /// The first goodbye can get lost, and then a timer repeats it.
    #[tokio::test]
    async fn after_the_exchange_has_ended_it_goes_on_until_the_phones_know() {
        // It waits for no longer than it has to, and never longer than it may.
        for (legs, goodbye) in [(1, LONG), (2, Duration::from_millis(40))] {
            let pulse = Pulse::default();
            let (mut bench, orders) = bench(false).await;
            drop(orders);
            bench.thread.goodbye = goodbye;
            bench.thread.signalling.legs = legs;
            // One that breaks does not keep the others from hearing of their end.
            let open = [
                leg(Lane::Emergency, 1),
                leg(Lane::Ordinary, BROKEN.into()),
                leg(Lane::Ordinary, 2),
            ];
            bench.thread.signalling.open = open.into();
            bench.thread.signalling.due = Some(Duration::from_millis(10));
            // It must not begin a call that nobody can answer any more.
            let (phone, _) = phone();
            phone.send_to(b"x", bench.address).unwrap();
            let clock = bench.thread.clock;
            bench.thread.run(pending(), &pulse).await;
            let time = clock.now().since_start;
            assert!(time < LONG, "{time:?}");
            assert!(legs == 1 || time >= goodbye, "{time:?}");
            let expected = [
                Told::Order(1),
                Told::Order(BROKEN.into()),
                Told::Recovered(0, 1),
                Told::Order(BROKEN_LEG),
                Told::Order(2),
                Told::Due,
            ];
            assert_eq!(bench.told.take(), expected);
        }
    }

    #[tokio::test]
    async fn when_asked_to_stop_it_tells_the_exchange_and_goes_on_for_a_moment() {
        let pulse = Pulse::default();
        let (bench, orders) = bench(false).await;
        let (clock, goodbye) = (bench.thread.clock, bench.thread.goodbye);
        let (phone, _) = phone();
        let (address, told, events) = (bench.address, bench.told, bench.events);
        let run = bench.thread.run(ready(()), &pulse);
        let exchange = async {
            while events.next() != Some(Input::Stop) {
                time::sleep(Duration::from_millis(1)).await;
            }
            // The end of a call, and the answer of the phone to it.
            orders
                .as_ref()
                .unwrap()
                .send(order(Lane::Ordinary, 1))
                .unwrap();
            phone.send_to(b"x", address).unwrap();
        };
        time::timeout(LONG, async { tokio::join!(run, exchange) })
            .await
            .unwrap();
        assert!(clock.now().since_start >= goodbye);
        let told = told.take();
        assert_eq!(told.first(), Some(&Told::Order(1)));
        assert!(
            matches!(told.get(1..), Some([Told::Received(..)])),
            "{told:?}"
        );
    }
}
