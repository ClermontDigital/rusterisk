//! The thread that decides about calls.

use std::{
    io,
    sync::{
        Arc,
        mpsc::{self, SyncSender, TrySendError},
    },
    time::Duration,
};

use calls::{Exchange, Input, OnLines, Output, UsedUp};
use link::{Entry, Tried};
use tracing::{debug, error, warn};
use types::{Cause, Gone, Lane, LegId, Now, SignalEvent, SignalOrder, SoundEvent, SoundOrder};

use crate::{
    complaints::{Complaints, Discreet},
    disk::Disk,
    hours::Hours,
    journal::Journal,
    link::{Seen, Task},
    memory::Memory,
    network,
    queue::{Full, Message, Receiver, Sender},
    voicemail::Voicemail,
    wakes::Wakes,
    watchdog::{self, Pulse},
    world::Clock,
};

/// Whoever dials this stops the exchange, to test that the watchdog notices it.
#[cfg(any(test, feature = "faults"))]
pub const STALL: &str = "*993";

/// How often the disk hears how many minutes to the outside are used up. If the engine fails, the
/// next one does not know of the last ones.
const MINUTES_EVERY: Duration = Duration::from_secs(60);

const HELP: &str = "somebody calls for help";
/// There may have been a line that nobody has tried.
const NOT_CONNECTED: &str = "somebody calls for help and is not connected: no line was tried";

/// `calls::Exchange`, or what stands in for it in tests.
pub trait Rules: Send + 'static {
    fn handle(&mut self, now: Now, input: Input, out: &mut Vec<Output>);
    fn next_due(&self) -> Option<Duration>;
    fn legs(&self, lane: Lane) -> usize;
    /// How many minutes to the outside are used up, if there are more than when this was last asked.
    /// A stand-in has none.
    fn used_up(&mut self, _: Duration) -> Option<Vec<UsedUp>> {
        None
    }
    fn on_lines(&mut self, _: Duration) -> OnLines {
        OnLines::default()
    }
}

impl Rules for Exchange {
    fn handle(&mut self, now: Now, input: Input, out: &mut Vec<Output>) {
        Exchange::handle(self, now, input, out);
    }

    fn next_due(&self) -> Option<Duration> {
        Exchange::next_due(self)
    }

    fn legs(&self, lane: Lane) -> usize {
        Exchange::legs(self, lane)
    }

    fn used_up(&mut self, now: Duration) -> Option<Vec<UsedUp>> {
        Exchange::used_up(self, now)
    }

    fn on_lines(&mut self, now: Duration) -> OnLines {
        Exchange::on_lines(self, now)
    }
}

/// Wakes the exchange. A ring that nobody waits for yet is kept, and more than one counts as one.
#[derive(Clone)]
pub struct Bell(SyncSender<()>);

pub struct Rung(mpsc::Receiver<()>);

pub fn bell() -> (Bell, Rung) {
    let (bell, rung) = mpsc::sync_channel(1);
    (Bell(bell), Rung(rung))
}

impl Bell {
    pub fn ring(&self) {
        match self.0.try_send(()) {
            Ok(()) | Err(TrySendError::Full(()) | TrySendError::Disconnected(())) => {}
        }
    }
}

impl Rung {
    fn wait(&self, most: Duration) {
        // After an error there is something to do as well: a timer is due, or nobody can ring any
        // more and the queues are over.
        let _ = self.0.recv_timeout(most);
    }
}

pub struct ExchangeThread<R> {
    pub rules: R,
    pub clock: Clock,
    pub rung: Rung,
    pub from_network: Receiver<Input>,
    pub from_sound: Receiver<Input>,
    pub from_link: Receiver<Task>,
    pub from_voicemail: Receiver<Input>,
    pub to_network: Sender<network::Order>,
    pub to_sound: Sender<SoundOrder>,
    pub memory: Memory,
    pub journal: Journal,
    pub disk: Disk,
    pub hours: Hours,
    pub voicemail: Voicemail,
    /// What the server has to hear at once, if it is there.
    pub wakes: Wakes,
}

impl<R: Rules> ExchangeThread<R> {
    /// Ends when the network or the sound has ended, or when it is asked to stop and there is no
    /// call to end. Fails if the engine has to start again to have its memory free.
    pub fn run(mut self, pulse: &Pulse) -> io::Result<()> {
        let mut out = Vec::new();
        let mut lost = Complaints::default();
        let mut sound_first = false;
        let mut told_disk = Duration::ZERO;
        let mut result = Ok(());
        while !self.from_network.is_over() && !self.from_sound.is_over() {
            pulse.beat();
            // Before anything else, so that no call goes by what was so before.
            let now = self.clock.now();
            if let Some(closed) = self.hours.news(now) {
                self.rules.handle(now, Input::Closed(closed), &mut out);
            }
            let due = self.rules.next_due();
            let is_due = due.is_some_and(|due| self.clock.until(due).is_zero());
            if is_due {
                self.rules.handle(self.clock.now(), Input::Due, &mut out);
            }
            // Always one message as well, so that a timer that stays due cannot hold them up.
            let input = self.next_input(sound_first);
            sound_first = !sound_first;
            let task = self.from_link.next();
            let about_message = self.from_voicemail.next();
            let is_idle = input.is_none() && task.is_none() && about_message.is_none() && !is_due;
            let stops = input == Some(Input::Stop);
            if let Some(input) = input {
                #[cfg(any(test, feature = "faults"))]
                stall_if_dialled(&input);
                self.rules.handle(self.clock.now(), input, &mut out);
            }
            if stops && out.is_empty() {
                self.tell_the_disk();
                return Ok(());
            }
            if let Some(task) = task {
                self.work_on(task, &mut out);
            }
            if let Some(about_message) = about_message {
                self.rules.handle(self.clock.now(), about_message, &mut out);
            }
            self.carry_out(&mut out, &mut lost);
            let now = self.clock.now().since_start;
            if now.saturating_sub(told_disk) >= MINUTES_EVERY {
                self.tell_the_disk();
                told_disk = now;
            }
            if is_idle {
                let (legs, now) = (self.legs(), self.clock.now().since_start);
                if self.memory.has_to_end(now, legs.legs, legs.emergency_legs) {
                    // Whoever calls for help from now on gets no answer. The phone tries again until
                    // the new engine is there, which is soon.
                    result = Err(io::Error::other("memory was short, so it starts again"));
                    break;
                }
                let next = due.map(|due| self.clock.until(due));
                self.rung.wait(watchdog::wait(next));
            }
        }
        // Phones can still hear that their calls are over, unless it was the network that failed.
        self.rules.handle(self.clock.now(), Input::Stop, &mut out);
        self.carry_out(&mut out, &mut lost);
        self.tell_the_disk();
        result
    }

    fn tell_the_disk(&mut self) {
        let now = self.clock.now();
        if let Some(parts) = self.rules.used_up(now.since_start) {
            self.disk.minutes(now, parts);
        }
    }

    /// Without what only the network knows.
    fn legs(&self) -> Seen {
        Seen {
            legs: self.rules.legs(Lane::Ordinary),
            emergency_legs: self.rules.legs(Lane::Emergency),
            ..Seen::default()
        }
    }

    /// Both queues take turns, so that neither can hold up the other.
    fn next_input(&self, sound_first: bool) -> Option<Input> {
        let (first, second) = if sound_first {
            (&self.from_sound, &self.from_network)
        } else {
            (&self.from_network, &self.from_sound)
        };
        let urgent = first.next_urgent().or_else(|| second.next_urgent());
        urgent.or_else(|| first.next()).or_else(|| second.next())
    }

    fn work_on(&mut self, task: Task, out: &mut Vec<Output>) {
        match task {
            Task::ServerHere(is_here) => {
                let input = Input::ServerHere(is_here);
                self.rules.handle(self.clock.now(), input, out);
            }
            Task::Site(site, from, use_it) => {
                // First for the network. If that has no room, the old one stays here as well. And
                // what it says when it uses the new one comes only after this.
                let order = network::Order::Site(Arc::clone(&site), from, use_it.clone());
                if self.to_network.send(order).is_ok() {
                    self.hours.uses(Arc::clone(&site));
                    self.rules.handle(self.clock.now(), Input::Site(site), out);
                    let _ = use_it.try_send(());
                }
            }
            Task::Look(say) => {
                // If there is no room for it, the server gets no answer and asks again.
                let seen = Seen {
                    on_lines: self.rules.on_lines(self.clock.now().since_start),
                    ..self.legs()
                };
                let _ = self.to_network.send(network::Order::Look(seen, say));
            }
        }
    }

    fn carry_out(&mut self, out: &mut Vec<Output>, lost: &mut Complaints) {
        while !out.is_empty() {
            let orders = out.drain(..);
            let losses: Vec<_> = orders
                .filter_map(|order| match self.pass_on(order) {
                    Went::Through => None,
                    Went::Lost(loss) => Some(loss),
                })
                .collect();
            for loss in losses {
                if let Some(unsaid) = lost.add(self.clock.now().since_start) {
                    error!(
                        unsaid,
                        ?loss,
                        "a queue had no room for an order of the exchange"
                    );
                }
                // One that is about no leg is said again by the rules now and then.
                if let Some(loss) = loss {
                    self.rules.handle(self.clock.now(), *loss, out);
                }
            }
        }
    }

    /// If something about a leg gets lost, the others would not agree about it any more, so it
    /// ends. `Lost`: the order found no room, with what the rules have to hear then, if it was
    /// about a leg. For an end there is always room.
    fn pass_on(&self, output: Output) -> Went {
        match output {
            Output::Signal(order) => {
                // Of a leg that does not exist yet, there is nothing to end.
                let is_new = matches!(order, SignalOrder::Call { .. });
                let order = network::Order::Signal(order);
                let Err(Full(order)) = self.to_network.send(order) else {
                    return Went::Through;
                };
                let Some(leg) = leg_to_end(&order) else {
                    return Went::Lost(None);
                };
                if !is_new {
                    let why = Cause::Broken;
                    let end = network::Order::Signal(SignalOrder::End { leg, why });
                    let _ = self.to_network.send(end);
                }
                let why = Gone::Broken;
                Went::Lost(Some(Box::new(Input::Signal(SignalEvent::Gone {
                    leg,
                    why,
                }))))
            }
            Output::Sound(order) => {
                let Err(Full(order)) = self.to_sound.send(order) else {
                    return Went::Through;
                };
                let Some(leg) = leg_to_end(&order) else {
                    return Went::Lost(None);
                };
                // To this, the rules answer with the end for both others.
                Went::Lost(Some(Box::new(Input::Sound(SoundEvent::Failed { leg }))))
            }
            Output::Message(order) => {
                self.voicemail.order(order);
                Went::Through
            }
            Output::Journal(store, entry) => {
                if !tell_of_help(&entry) {
                    // Whom somebody has called is nobody's business who only reads the log.
                    debug!(?store, entry = ?Discreet(&entry), "for the journal");
                }
                self.journal.add(store, entry, self.clock.now().wall);
                Went::Through
            }
            Output::Tell(event) => {
                debug!(event = ?Discreet(&event), "for the server");
                self.wakes.add(event);
                Went::Through
            }
        }
    }
}

/// What became of an order of the exchange.
enum Went {
    Through,
    /// It found no room. With it comes what the rules have to hear, if it was about a leg.
    Lost(Option<Box<Input>>),
}

/// What the log says of a call for help: each entry about one has a line there, and room for it also
/// when nobody reads the log. Who that was and which number the line has shown is in the entry, which
/// the ID finds. `false`: it is about something else.
fn tell_of_help(entry: &Entry) -> bool {
    let Entry::Emergency {
        record,
        address,
        tried,
        connected,
        more,
        more_tried,
        more_connected,
        waited,
        ..
    } = entry
    else {
        return false;
    };
    let Some(Tried { trunk, .. }) = tried else {
        error!(%record, ?address, more, more_tried, more_connected, waited, "{NOT_CONNECTED}");
        return true;
    };
    warn!(
        %record,
        ?address,
        line = trunk.0,
        connected,
        more,
        more_tried,
        more_connected,
        waited,
        "{HELP}"
    );
    true
}

#[cfg(any(test, feature = "faults"))]
fn stall_if_dialled(input: &Input) {
    if let Input::Signal(SignalEvent::Called { dialled, .. }) = input
        && dialled.as_str() == STALL
    {
        error!("someone has dialled {STALL}, so the exchange stalls");
        loop {
            std::thread::park();
        }
    }
}

fn leg_to_end(lost: &impl Message) -> Option<LegId> {
    lost.leg().filter(|_| !lost.is_ending())
}

#[cfg(test)]
mod tests {
    use std::{
        net::Ipv4Addr,
        sync::atomic::{AtomicUsize, Ordering},
        thread,
        time::Instant,
    };

    use link::{Budget, Store};
    use tokio::sync::oneshot;
    use tracing::Level;
    use types::{
        Caller, DeviceId, Dialled, FullNumber, RecordId, Repeatable, ScheduleId, Sdp, Timestamp,
        TrunkId, WayIn, Where,
    };

    use super::*;
    use crate::voicemail;
    use crate::{
        disk,
        files::made_up::MadeUp,
        kept::{Kept, minutes},
        link::ComesFrom,
        memory::Meter,
        queue::{Crowd, queue},
        test_support::{self, Diary, LANES, LONG, leg, log_of, log_with, record},
    };

    /// Keeps what it is told, and lets the thread end after `most` of it.
    struct StandIn {
        told: Diary<(Input, Now)>,
        most: usize,
        due: Option<Duration>,
        answers: Vec<Output>,
        other_ends: Option<(Sender<Input>, Sender<Input>)>,
        legs: usize,
        emergency_legs: usize,
        used_up: Option<Vec<UsedUp>>,
    }

    impl Rules for StandIn {
        fn handle(&mut self, now: Now, input: Input, out: &mut Vec<Output>) {
            self.told.add((input, now));
            out.append(&mut self.answers);
            self.most = self.most.saturating_sub(1);
            if self.most == 0 {
                self.other_ends = None;
            }
        }

        fn next_due(&self) -> Option<Duration> {
            self.due
        }

        fn legs(&self, lane: Lane) -> usize {
            match lane {
                Lane::Ordinary => self.legs,
                Lane::Emergency => self.emergency_legs,
            }
        }

        fn used_up(&mut self, _: Duration) -> Option<Vec<UsedUp>> {
            self.used_up.take()
        }

        fn on_lines(&mut self, _: Duration) -> OnLines {
            OnLines {
                minutes: 7,
                ..OnLines::default()
            }
        }
    }

    /// The real ones, and how much they have written down about calls for help.
    struct Counted(Exchange, Arc<AtomicUsize>);

    impl Rules for Counted {
        fn handle(&mut self, now: Now, input: Input, out: &mut Vec<Output>) {
            let mut new = Vec::new();
            self.0.handle(now, input, &mut new);
            let is_entry =
                |output: &&Output| matches!(output, Output::Journal(Store::Emergency, _));
            let count = new.iter().filter(is_entry).count();
            self.1.fetch_add(count, Ordering::Relaxed);
            out.append(&mut new);
        }

        fn next_due(&self) -> Option<Duration> {
            self.0.next_due()
        }

        fn legs(&self, lane: Lane) -> usize {
            self.0.legs(lane)
        }
    }

    struct Bench<R = StandIn> {
        thread: ExchangeThread<R>,
        network: Receiver<network::Order>,
        sound: Receiver<SoundOrder>,
        link: Sender<Task>,
    }

    impl Bench {
        fn new(most: usize, due: Option<Duration>) -> Self {
            let rules = StandIn {
                told: Diary::default(),
                most,
                due,
                answers: Vec::new(),
                other_ends: None,
                legs: 0,
                emergency_legs: 0,
                used_up: None,
            };
            let (mut bench, other_ends) = Bench::with(rules);
            bench.thread.rules.other_ends = Some(other_ends);
            bench
        }

        fn signal(&self, lane: Lane, n: u64) {
            let (network, _) = self.thread.rules.other_ends.as_ref().unwrap();
            network.send(self::signal(lane, n)).unwrap();
        }

        fn sound(&self, lane: Lane, n: u64) {
            let (_, sound) = self.thread.rules.other_ends.as_ref().unwrap();
            sound.send(self::sound(lane, n)).unwrap();
        }

        /// Runs the thread to its end and gives what it was told before it had to stop.
        fn run(self) -> Vec<Input> {
            let told = self.thread.rules.told.clone();
            self.thread.run(&Pulse::default()).unwrap();
            let told = told.take().into_iter().map(|(input, _)| input);
            let mut told: Vec<_> = told.collect();
            assert_eq!(told.pop(), Some(Input::Stop));
            told
        }
    }

    impl<R: Rules> Bench<R> {
        /// With the ends of the network and of the sound.
        fn with(rules: R) -> (Self, (Sender<Input>, Sender<Input>)) {
            let (bell, rung) = bell();
            let other_bell = bell.clone();
            let crowd = Crowd::default();
            let (network_out, from_network) = queue(&crowd, move || bell.ring());
            let (sound_out, from_sound) = queue(&crowd, move || other_bell.ring());
            let (link, from_link) = queue(&crowd, || {});
            let (to_network, network) = queue(&crowd, || {});
            let (to_sound, sound) = queue(&crowd, || {});
            let thread = ExchangeThread {
                rules,
                clock: Clock::start(),
                rung,
                from_network,
                from_sound,
                from_link,
                from_voicemail: queue(&crowd, || {}).1,
                to_network,
                to_sound,
                memory: Memory::default(),
                journal: test_support::journal(&disk::begin(Duration::ZERO).0),
                disk: disk::begin(Duration::ZERO).0,
                hours: Hours::of(None),
                voicemail: voicemail::begin().0,
                wakes: Wakes::default(),
            };
            let bench = Self {
                thread,
                network,
                sound,
                link,
            };
            (bench, (network_out, sound_out))
        }
    }

    /// All that is about calls.
    fn orders(network: &Receiver<network::Order>) -> Vec<SignalOrder> {
        let orders = std::iter::from_fn(|| network.next());
        let orders = orders.filter_map(|order| match order {
            network::Order::Signal(order) => Some(order),
            network::Order::Site(..) | network::Order::Look(..) => None,
        });
        orders.collect()
    }

    fn signal(lane: Lane, n: u64) -> Input {
        let (leg, why) = (leg(lane, n), Gone::HungUp);
        Input::Signal(SignalEvent::Gone { leg, why })
    }

    fn sound(lane: Lane, n: u64) -> Input {
        let leg = leg(lane, n);
        Input::Sound(SoundEvent::Failed { leg })
    }

    #[test]
    fn emergency_calls_come_first_and_the_two_queues_take_turns() {
        let bench = Bench::new(9, None);
        for n in 0..3 {
            bench.signal(Lane::Ordinary, n);
        }
        for n in 0..3 {
            bench.sound(Lane::Ordinary, n);
        }
        bench.signal(Lane::Emergency, 7);
        bench.sound(Lane::Emergency, 7);
        bench.sound(Lane::Emergency, 8);
        let expected = [
            signal(Lane::Emergency, 7),
            sound(Lane::Emergency, 7),
            // It is the turn of the other queue, which has only ordinary ones.
            sound(Lane::Emergency, 8),
            sound(Lane::Ordinary, 0),
            signal(Lane::Ordinary, 0),
            sound(Lane::Ordinary, 1),
            signal(Lane::Ordinary, 1),
            sound(Lane::Ordinary, 2),
            signal(Lane::Ordinary, 2),
        ];
        assert_eq!(bench.run(), expected);
    }

    #[test]
    fn a_timer_that_stays_due_does_not_hold_up_messages() {
        let bench = Bench::new(6, Some(Duration::ZERO));
        for n in 0..3 {
            bench.signal(Lane::Ordinary, n);
        }
        let expected = (0..3).flat_map(|n| [Input::Due, signal(Lane::Ordinary, n)]);
        assert_eq!(bench.run(), expected.collect::<Vec<_>>());
    }

    #[test]
    fn a_timer_runs_when_it_is_due_and_not_before() {
        let due = Duration::from_millis(40);
        let bench = Bench::new(1, Some(due));
        let told = bench.thread.rules.told.clone();
        bench.thread.run(&Pulse::default()).unwrap();
        let told = told.take();
        let (input, now) = &told[0];
        assert_eq!((told.len(), input), (2, &Input::Due));
        assert!(now.since_start >= due);
        // Not only when the thread looks by itself.
        assert!(now.since_start < due + Duration::from_millis(300));
    }

    #[test]
    fn it_ends_all_calls_when_either_of_the_others_has_ended() {
        for network_ends in [true, false] {
            let mut bench = Bench::new(usize::MAX, None);
            let (leg, why) = (leg(Lane::Ordinary, 1), Cause::Broken);
            let end = SignalOrder::End { leg, why };
            bench.thread.rules.answers = vec![Output::Signal(end.clone())];
            let network_orders = bench.network;
            let (network, sound) = bench.thread.rules.other_ends.take().unwrap();
            let still_there: Box<dyn std::any::Any> = if network_ends {
                drop(network);
                Box::new(sound)
            } else {
                drop(sound);
                Box::new(network)
            };
            let told = bench.thread.rules.told.clone();
            bench.thread.run(&Pulse::default()).unwrap();
            assert_eq!(told.take()[0].0, Input::Stop);
            assert_eq!(orders(&network_orders), [end]);
            assert!(network_orders.is_over());
            drop(still_there);
        }
    }

    #[test]
    fn when_asked_to_stop_it_ends_at_once_only_if_there_is_no_call_to_end() {
        let stop = |answers| {
            let mut bench = Bench::new(2, None);
            bench.thread.rules.answers = answers;
            let (network, _) = bench.thread.rules.other_ends.as_ref().unwrap();
            network.send(Input::Stop).unwrap();
            bench
        };
        // The queues are not over yet, so only the thread itself can end this.
        assert_eq!(stop(Vec::new()).run(), []);

        let (leg, why) = (leg(Lane::Ordinary, 1), Cause::HungUp);
        let bench = stop(vec![Output::Signal(SignalOrder::End { leg, why })]);
        // What the phone says to that still has to be heard.
        bench.sound(Lane::Ordinary, 1);
        assert_eq!(bench.run(), [Input::Stop, sound(Lane::Ordinary, 1)]);
    }

    fn used_up() -> Vec<UsedUp> {
        let left = Duration::from_secs(4000);
        let minutes = vec![(Budget::Site, 7)];
        vec![UsedUp { left, minutes }]
    }

    /// What the next engine would know.
    fn on_disk(files: &MadeUp) -> Vec<(Budget, u32)> {
        let parts = minutes::read(files, Clock::start().now().wall).unwrap();
        parts.into_iter().flat_map(|part| part.minutes).collect()
    }

    /// However it ends, or the next engine would begin the minutes anew.
    #[test]
    fn the_disk_hears_at_the_end_what_is_used_up() {
        for is_asked in [false, true] {
            let mut bench = Bench::new(2, None);
            let files = MadeUp::default();
            let kept = Kept::open_somewhere(files.clone());
            let (disk, disk_thread) = disk::disk(kept, bench.thread.clock);
            bench.thread.disk = disk;
            bench.thread.rules.used_up = Some(used_up());
            if is_asked {
                let (network, _) = bench.thread.rules.other_ends.as_ref().unwrap();
                network.send(Input::Stop).unwrap();
            } else {
                bench.signal(Lane::Ordinary, 1);
                bench.signal(Lane::Ordinary, 2);
            }
            bench.run();
            disk_thread.run();
            assert_eq!(on_disk(&files), [(Budget::Site, 7)]);
        }
    }

    /// The engine can also end without having the time to say anything.
    #[test]
    fn the_disk_hears_each_minute_what_is_used_up() {
        let mut bench = Bench::new(9, None);
        let files = MadeUp::default();
        let kept = Kept::open_somewhere(files.clone());
        bench.thread.clock = Clock::started(MINUTES_EVERY);
        let (disk, disk_thread) = disk::disk(kept, bench.thread.clock);
        bench.thread.disk = disk;
        bench.thread.rules.used_up = Some(used_up());
        let other_ends = bench.thread.rules.other_ends.take();
        let all = [
            thread::spawn(|| disk_thread.run()),
            thread::spawn(|| bench.thread.run(&Pulse::default()).unwrap()),
        ];
        let start = Instant::now();
        while on_disk(&files).is_empty() {
            assert!(start.elapsed() < LONG);
            thread::sleep(Duration::from_millis(5));
        }
        drop(other_ends);
        for thread in all {
            thread.join().unwrap();
        }
    }

    #[test]
    fn whoever_looks_sees_what_the_exchange_knows() {
        let mut bench = Bench::new(1, None);
        let rules = &mut bench.thread.rules;
        (rules.legs, rules.emergency_legs) = (4, 2);
        let (say, _seen) = oneshot::channel();
        bench.link.send(Task::Look(say)).unwrap();
        bench.signal(Lane::Ordinary, 1);
        let network = bench.network;
        bench.thread.run(&Pulse::default()).unwrap();
        let Some(network::Order::Look(seen, _)) = network.next() else {
            panic!("nobody has asked the network");
        };
        let on_lines = OnLines {
            minutes: 7,
            ..OnLines::default()
        };
        let expected = Seen {
            legs: 4,
            emergency_legs: 2,
            on_lines,
            ..Seen::default()
        };
        assert_eq!(seen, expected);
    }

    #[test]
    fn orders_reach_the_right_thread() {
        let mut bench = Bench::new(1, None);
        let leg = leg(Lane::Ordinary, 1);
        let close = SoundOrder::Close { leg };
        let why = Cause::HungUp;
        let end = SignalOrder::End { leg, why };
        bench.thread.rules.answers =
            vec![Output::Sound(close.clone()), Output::Signal(end.clone())];
        bench.signal(Lane::Ordinary, 1);
        let (network, sound) = (bench.network, bench.sound);
        bench.thread.run(&Pulse::default()).unwrap();
        assert_eq!(orders(&network), [end]);
        assert_eq!((sound.next(), sound.next()), (Some(close), None));
        assert!(network.is_over() && sound.is_over());
    }

    /// Also when it speaks for others, who have none. If there was no line, it is an error. What was
    /// dialled and which number the line has shown is not said.
    #[test]
    fn each_entry_about_a_call_for_help_has_its_line_in_the_log() {
        let line = Tried {
            trunk: TrunkId(3),
            shown: FullNumber::parse("+61733334444").unwrap(),
        };
        let entries = [
            (None, false, 0),
            (None, false, 6),
            (Some(line.clone()), false, 7),
            (Some(line), true, 0),
        ];
        let entries = entries.map(|(tried, connected, more)| {
            let entry = Entry::Emergency {
                record: record(),
                by: Caller::Stranger(WayIn::LocalNetwork),
                address: Where::Direct(Ipv4Addr::LOCALHOST.into()),
                dialled: Dialled::parse("000").unwrap(),
                office: None,
                tried,
                connected,
                more,
                more_tried: 4,
                more_connected: 2,
                waited: 9,
            };
            Output::Journal(Store::Emergency, entry)
        });
        let mut bench = Bench::new(1, None);
        bench.thread.rules.answers = entries.into();
        bench.signal(Lane::Emergency, 1);
        let log = log_of(|| {
            bench.run();
        });
        let lines = log.lines();
        let lines = lines.filter(|line| line.contains(HELP));
        let lines: Vec<_> = lines.collect();
        assert_eq!(lines.len(), 4, "{log}");
        let expected = [
            ("ERROR", NOT_CONNECTED, "more=0 "),
            ("ERROR", NOT_CONNECTED, "more=6 "),
            (" WARN", "line=3 connected=false ", "more=7 "),
            (" WARN", "line=3 connected=true ", "more=0 "),
        ];
        for (line, (level, says, more)) in lines.iter().zip(expected) {
            let record = format!("record={} ", record());
            let others = ["127.0.0.1", "more_tried=4 more_connected=2 waited=9"];
            for part in [level, says, more, &record].into_iter().chain(others) {
                assert!(line.contains(part), "{part}: {line}");
            }
            let (_, said) = line.split_once(HELP).unwrap();
            let said = said.replace(&record, "");
            for part in ["+61", "000", "Stranger"] {
                assert!(!said.contains(part), "{part}: {line}");
            }
        }
    }

    /// Somebody can dial it so often that the log would have nothing else.
    #[test]
    fn many_calls_for_help_have_only_as_many_lines_as_entries() {
        const CALLS: u64 = 20_000;
        let entries = Arc::new(AtomicUsize::new(0));
        let random = Box::new(Repeatable::new(1));
        let site = Arc::new(test_support::site());
        let rules = Exchange::new(calls::Settings::default(), site, random);
        let (bench, (network, sound)) = Bench::with(Counted(rules, Arc::clone(&entries)));
        let phone = DeviceId::parse("d3f9c2a81b7e4d605").unwrap();
        let called = move |n| {
            Input::Signal(SignalEvent::Called {
                leg: leg(Lane::Emergency, n),
                record: RecordId::generate(&mut Repeatable::new(n)),
                from: Caller::Device(phone.clone()),
                address: Where::Direct([192, 168, 1, 5].into()),
                is_at_home: true,
                dialled: Dialled::parse("000").unwrap(),
                unknown: None,
                shown: None,
                sdp: Sdp::new("an offer"),
            })
        };
        let (orders, sounds) = (bench.network, bench.sound);
        // What the network says to each of them, until the exchange has nothing more to end.
        let calls = thread::spawn(move || {
            for n in 0..CALLS {
                while network.send(called(n)).is_err() {
                    thread::yield_now();
                }
                while sounds.next().is_some() {}
                while let Some(order) = orders.next() {
                    if let network::Order::Signal(SignalOrder::End { leg, .. }) = order {
                        let why = Gone::HungUp;
                        let _ = network.send(Input::Signal(SignalEvent::Gone { leg, why }));
                    }
                }
            }
            drop(sound);
        });
        let log = log_with(Level::DEBUG, || {
            bench.thread.run(&Pulse::default()).unwrap();
        });
        calls.join().unwrap();
        let entries = entries.load(Ordering::Relaxed);
        assert!((1..500).contains(&entries), "{entries}");
        let lines = log.lines().filter(|line| line.contains("calls for help"));
        assert_eq!(lines.count(), entries);
        assert!(log.lines().count() < 2 * entries + 100, "{log}");
    }

    /// Also not on `debug`. The journal has it.
    #[test]
    fn no_line_about_a_call_has_the_whole_name_of_a_phone() {
        const PHONE: &str = "d3f9c2a81b7e4d605";
        let device = || DeviceId::parse(PHONE).unwrap();
        let line = Tried {
            trunk: TrunkId(1),
            shown: FullNumber::parse("+61733334444").unwrap(),
        };
        let help = |tried| Entry::Emergency {
            record: record(),
            by: Caller::Device(device()),
            address: Where::Direct(Ipv4Addr::LOCALHOST.into()),
            dialled: Dialled::parse("000").unwrap(),
            office: None,
            tried,
            connected: false,
            more: 0,
            more_tried: 0,
            more_connected: 0,
            waited: 0,
        };
        let limit = || Entry::LimitReached {
            limit: "calls".into(),
            device: Some(device()),
        };
        let mut bench = Bench::new(1, None);
        bench.thread.rules.answers = vec![
            Output::Journal(Store::Emergency, help(None)),
            Output::Journal(Store::Emergency, help(Some(line))),
            Output::Journal(Store::Calls, limit()),
            Output::Tell(link::Event::Journal {
                store: Store::Lines,
                seq: 1,
                at: Timestamp::UNIX_EPOCH,
                entry: limit(),
            }),
        ];
        bench.signal(Lane::Emergency, 1);
        let log = log_with(Level::DEBUG, || {
            bench.run();
        });
        assert!(!log.contains(PHONE), "{log}");
        assert!(
            log.contains(NOT_CONNECTED) && log.contains("line=1 "),
            "{log}"
        );
        for said in ["for the journal", "for the server"] {
            let mut lines = log.lines().filter(|line| line.contains(said));
            assert!(lines.any(|line| line.contains("d3f9...")), "{said}: {log}");
        }
    }

    /// The thread that talks to the server takes it from there.
    #[test]
    fn what_the_rules_have_for_the_server_waits_for_the_link() {
        let call = types::CallId::parse("0b7e5f1c-3f5e-4c3f-9a51-6f0a1d2c3b4e").unwrap();
        let extension = types::ExtensionId::parse(&"7".repeat(32)).unwrap();
        let told = [
            link::Event::Ring { call, extension },
            link::Event::RingOver {
                call,
                answered: false,
            },
        ];
        let mut bench = Bench::new(1, None);
        bench.thread.rules.answers = told.iter().cloned().map(Output::Tell).collect();
        bench.signal(Lane::Ordinary, 1);
        let wakes = bench.thread.wakes.clone();
        bench.run();
        let waits: Vec<_> = std::iter::from_fn(|| wakes.next()).collect();
        assert_eq!(waits, told);
    }

    #[test]
    fn a_new_site_is_used_by_both_or_by_neither() {
        let [server, disk] = [ComesFrom::Server, ComesFrom::Disk];
        for (has_room, from) in [(true, server), (true, disk), (false, server)] {
            let mut bench = Bench::new(usize::MAX, None);
            if !has_room {
                let leg = leg(Lane::Ordinary, 0);
                let fill = || network::Order::Signal(SignalOrder::Progress { leg, early: None });
                while bench.thread.to_network.send(fill()).is_ok() {}
            }
            let site = Arc::new(crate::test_support::site());
            let (use_it, mut in_use) = tokio::sync::mpsc::channel(2);
            let task = Task::Site(Arc::clone(&site), from, use_it);
            bench.thread.work_on(task, &mut Vec::new());
            let told = bench.thread.rules.told.take();
            let told: Vec<_> = told.into_iter().map(|(input, _)| input).collect();
            // This side says that it uses it, and the other one can say so as well.
            let says = [in_use.try_recv().is_ok(), in_use.is_closed()];
            let passed_on = std::iter::from_fn(|| bench.network.next());
            let passed_on = passed_on.filter_map(|order| match order {
                network::Order::Site(site, from, _) => Some((site, from)),
                _ => None,
            });
            let passed_on: Vec<_> = passed_on.collect();
            if has_room {
                assert_eq!(told, [Input::Site(Arc::clone(&site))]);
                assert_eq!((says, passed_on), ([true, false], vec![(site, from)]));
            } else {
                assert_eq!(told, []);
                assert_eq!((says, passed_on), ([false, true], vec![]));
            }
        }
    }

    /// A call that waits already goes by the hours of now, and not by those of before.
    #[test]
    fn the_rules_hear_which_schedules_are_closed_before_the_next_call() {
        let never_open = |schedules: u32| {
            let mut site = test_support::site();
            let mut schedule = site.schedules.remove(0);
            schedule.week.clear();
            schedule.special.clear();
            let all = (1..=schedules).map(|n| link::Schedule {
                id: ScheduleId(n),
                ..schedule.clone()
            });
            site.schedules = all.collect();
            Arc::new(site)
        };
        let mut bench = Bench::new(5, None);
        bench.thread.hours = Hours::of(Some(never_open(1)));
        let site = never_open(2);
        let (use_it, _in_use) = tokio::sync::mpsc::channel(2);
        let task = Task::Site(Arc::clone(&site), ComesFrom::Server, use_it);
        bench.link.send(task).unwrap();
        bench.signal(Lane::Ordinary, 1);
        bench.signal(Lane::Ordinary, 2);
        let expected = [
            Input::Closed(vec![ScheduleId(1)]),
            signal(Lane::Ordinary, 1),
            Input::Site(site),
            Input::Closed(vec![ScheduleId(1), ScheduleId(2)]),
            signal(Lane::Ordinary, 2),
        ];
        assert_eq!(bench.run(), expected);
    }

    #[test]
    fn it_ends_for_want_of_memory_only_when_no_call_is_in_the_way() {
        const MB: usize = 1024 * 1024;
        let run = |used, legs, emergency_legs| {
            let mut bench = Bench::new(1, None);
            bench.thread.clock = Clock::started(Duration::from_secs(60 * 60));
            let meter = Meter {
                memory: bench.thread.memory.clone(),
                crowd: Crowd::default(),
                clock: bench.thread.clock,
                used,
            };
            meter.look();
            let rules = &mut bench.thread.rules;
            (rules.legs, rules.emergency_legs) = (legs, emergency_legs);
            let other_ends = rules.other_ends.take();
            let told = rules.told.clone();
            // If it does not end by itself, this ends it.
            let end = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                drop(other_ends);
            });
            let is_well = bench.thread.run(&Pulse::default()).is_ok();
            end.join().unwrap();
            // Either way, phones hear of it.
            let told = told.take();
            assert_eq!((told.len(), &told[0].0), (1, &Input::Stop));
            is_well
        };
        assert!(!run(|| Some(381 * MB), 0, 0));
        assert!(run(|| Some(381 * MB), 1, 0));
        assert!(run(|| Some(381 * MB), 0, 1));
        assert!(run(|| Some(379 * MB), 0, 0));
    }

    #[test]
    fn it_works_on_what_the_server_wants_between_calls() {
        let bench = Bench::new(3, None);
        bench.link.send(Task::ServerHere(true)).unwrap();
        bench.link.send(Task::ServerHere(false)).unwrap();
        bench.signal(Lane::Ordinary, 1);
        let expected = [
            signal(Lane::Ordinary, 1),
            Input::ServerHere(true),
            Input::ServerHere(false),
        ];
        assert_eq!(bench.run(), expected);
    }

    #[test]
    fn what_does_not_fit_ends_its_leg_everywhere() {
        for lane in LANES {
            let mut bench = Bench::new(usize::MAX, None);
            let sdp = types::Sdp::new("").unwrap();
            let quiet = SoundOrder::Silence { leg: leg(lane, 0) };
            let rings = SignalOrder::Progress {
                leg: leg(lane, 0),
                early: None,
            };
            let fill = || network::Order::Signal(rings.clone());
            while bench.thread.to_network.send(fill()).is_ok() {}
            while bench.thread.to_sound.send(quiet.clone()).is_ok() {}

            let [answered, called, silenced, ended] = [5, 6, 7, 8].map(|n| leg(lane, n));
            let why = Cause::HungUp;
            let end = SignalOrder::End { leg: ended, why };
            let close = SoundOrder::Close { leg: ended };
            let mut out = vec![
                Output::Signal(SignalOrder::Answer {
                    leg: answered,
                    shown: None,
                    sdp: sdp.clone(),
                }),
                Output::Signal(SignalOrder::Call {
                    leg: called,
                    record: record(),
                    to: types::Destination::Contact {
                        device: types::DeviceId::parse("d00000000000000a1").unwrap(),
                        contact: types::ContactId(1),
                    },
                    shown: types::Shown {
                        number: None,
                        name: None,
                    },
                    call: None,
                    may_be_help: false,
                    sdp,
                }),
                Output::Sound(SoundOrder::Silence { leg: silenced }),
                Output::Signal(end.clone()),
                Output::Sound(close.clone()),
                // About no leg, so nothing ends with it.
                Output::Signal(SignalOrder::Check {
                    lane,
                    legs: Vec::new(),
                }),
            ];
            // What the rules want then is carried out as well.
            let more = SoundOrder::Close { leg: answered };
            bench.thread.rules.answers = vec![Output::Sound(more.clone())];
            let mut lost = Complaints::default();
            bench.thread.carry_out(&mut out, &mut lost);
            // The log hears of the first of the four that found no room, and counts the others.
            assert_eq!(lost.add(std::time::Duration::MAX), Some(3));

            let why = Gone::Broken;
            let told = bench.thread.rules.told.take();
            let told: Vec<_> = told.into_iter().map(|(input, _)| input).collect();
            assert_eq!(
                told,
                [
                    Input::Signal(SignalEvent::Gone { leg: answered, why }),
                    Input::Signal(SignalEvent::Gone { leg: called, why }),
                    Input::Sound(SoundEvent::Failed { leg: silenced }),
                ]
            );
            let why = Cause::Broken;
            let broken = SignalOrder::End { leg: answered, why };
            let mut orders = orders(&bench.network);
            orders.retain(|order| *order != rings);
            assert_eq!(orders, [broken, end]);
            let orders = std::iter::from_fn(|| bench.sound.next());
            let orders: Vec<_> = orders.filter(|order| *order != quiet).collect();
            assert_eq!(orders, [close, more]);
        }
    }
}
