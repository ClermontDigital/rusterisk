//! What one thread sends to another.
//!
//! Each queue has two lanes: one for calls to emergency services, which is emptied first, and one
//! for everything else. Both have a limit and keep their order. The last places are only for
//! messages that end a leg. So whatever else gets lost, its leg can still be ended. What can come
//! again later gets only half of the places, so that it keeps out no new call.
//!
//! When one end is dropped, also by a panic, the other end notices. That is how the engine stops:
//! each thread ends when a queue that it reads is over.

use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use calls::Input;
use sip::NewCalls;
use types::{
    Lane, LegId, MessageEvent, SignalEvent, SignalOrder, SoundEvent, SoundOrder,
    limits::{EMERGENCY_LEGS, EMERGENCY_QUEUE_MESSAGES, LEGS, QUEUE_MESSAGES},
};

/// How many messages that end it there can be room for, for each leg.
const ENDINGS: usize = 2;

pub trait Message {
    /// `None` if it belongs to no leg. Of two legs, the one that ends if this gets lost.
    fn leg(&self) -> Option<LegId>;

    /// Nothing comes for this leg any more after it.
    fn is_ending(&self) -> bool;

    /// Whoever sends it keeps it while half of the lane is full, and sends it again.
    fn can_wait(&self) -> bool {
        false
    }

    /// A leg stays in the lane it began in, except for an end that makes room for a call to
    /// emergency services. What belongs to no leg says itself where it goes.
    fn lane(&self) -> Lane;
}

/// How many reasons there are not to begin new ordinary calls. Each lane that is crowded is one, of
/// all queues that have a copy of this, and memory that is short is another.
///
/// A lane is crowded from three quarters full until it is half empty again. The distance keeps new
/// calls from being refused and accepted in turns.
#[derive(Clone, Default)]
pub struct Crowd(Arc<Reasons>);

#[derive(Default)]
struct Reasons {
    count: AtomicUsize,
    /// Memory is so short that not even emergency services may call back.
    is_last: AtomicBool,
}

impl Crowd {
    pub fn new_calls(&self) -> NewCalls {
        if self.0.is_last.load(Ordering::Relaxed) {
            NewCalls::OnlyForHelp
        } else if self.0.count.load(Ordering::Relaxed) > 0 {
            NewCalls::CallsBack
        } else {
            NewCalls::All
        }
    }

    pub fn begin(&self) {
        self.0.count.fetch_add(1, Ordering::Relaxed);
    }

    /// Once for each `begin`.
    pub fn end(&self) {
        self.0.count.fetch_sub(1, Ordering::Relaxed);
    }

    pub fn is_last(&self, is_last: bool) {
        self.0.is_last.store(is_last, Ordering::Relaxed);
    }

    #[cfg(test)]
    pub fn is_here(&self) -> bool {
        self.new_calls() != NewCalls::All
    }
}

struct Waiting<T> {
    messages: VecDeque<T>,
    most: usize,
    for_endings: usize,
    is_crowded: bool,
    crowd: Crowd,
}

impl<T: Message> Waiting<T> {
    fn new(most: usize, legs: usize, crowd: Crowd) -> Self {
        Self {
            messages: VecDeque::new(),
            most,
            for_endings: ENDINGS * legs,
            is_crowded: false,
            crowd,
        }
    }

    fn add(&mut self, message: T) -> Result<(), Full<T>> {
        let count = self.messages.len();
        // The rest is for new calls. And nothing that waits makes the lane crowded by itself.
        if count >= self.most / 2 && message.can_wait() {
            return Err(Full(message));
        }
        if count.saturating_add(self.for_endings) >= self.most {
            if !message.is_ending() {
                return Err(Full(message));
            }
            // A second one for a leg says nothing new, and would take the place of another.
            let leg = message.leg();
            let mut endings = self.messages.iter().filter(|m| m.is_ending());
            if leg.is_some() && endings.any(|m| m.leg() == leg) {
                return Ok(());
            }
            if count >= self.most {
                return Err(Full(message));
            }
        }
        self.messages.push_back(message);
        self.look();
        Ok(())
    }
}

impl<T> Waiting<T> {
    fn take(&mut self) -> Option<T> {
        let message = self.messages.pop_front();
        self.look();
        message
    }

    fn look(&mut self) {
        let count = self.messages.len();
        if !self.is_crowded && count >= self.most / 4 * 3 {
            self.is_crowded = true;
            self.crowd.begin();
        } else if self.is_crowded && count <= self.most / 2 {
            self.is_crowded = false;
            self.crowd.end();
        }
    }

    fn clear(&mut self) {
        self.messages.clear();
        self.look();
    }
}

struct Lanes<T> {
    emergency: Waiting<T>,
    ordinary: Waiting<T>,
    sender_is_gone: bool,
    receiver_is_gone: bool,
}

type Shared<T> = Arc<Mutex<Lanes<T>>>;

pub struct Sender<T> {
    lanes: Shared<T>,
    wake: Box<dyn Fn() + Send + Sync>,
}

pub struct Receiver<T> {
    lanes: Shared<T>,
}

/// There was no place for this message.
#[derive(Debug, PartialEq, Eq)]
pub struct Full<T>(pub T);

/// `wake` is called after each message and when the sender is gone. It has to wake the receiving
/// thread, or keep it from falling asleep.
pub fn queue<T: Message>(
    crowd: &Crowd,
    wake: impl Fn() + Send + Sync + 'static,
) -> (Sender<T>, Receiver<T>) {
    let lanes = Arc::new(Mutex::new(Lanes {
        emergency: Waiting::new(EMERGENCY_QUEUE_MESSAGES, EMERGENCY_LEGS, crowd.clone()),
        ordinary: Waiting::new(QUEUE_MESSAGES, LEGS, crowd.clone()),
        sender_is_gone: false,
        receiver_is_gone: false,
    }));
    let sender = Sender {
        lanes: Arc::clone(&lanes),
        wake: Box::new(wake),
    };
    (sender, Receiver { lanes })
}

fn lock<T>(lanes: &Shared<T>) -> MutexGuard<'_, Lanes<T>> {
    // Nothing that holds it can stop halfway, so what a panic leaves behind is whole.
    lanes.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<T: Message> Sender<T> {
    pub fn send(&self, message: T) -> Result<(), Full<T>> {
        let mut lanes = lock(&self.lanes);
        if lanes.receiver_is_gone {
            // The engine is stopping, and nobody is interested any more.
            return Ok(());
        }
        match message.lane() {
            Lane::Emergency => lanes.emergency.add(message)?,
            Lane::Ordinary => lanes.ordinary.add(message)?,
        }
        drop(lanes);
        (self.wake)();
        Ok(())
    }

    /// The receiver is gone, and nobody takes anything any more.
    pub fn is_over(&self) -> bool {
        lock(&self.lanes).receiver_is_gone
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        lock(&self.lanes).sender_is_gone = true;
        (self.wake)();
    }
}

impl<T> Receiver<T> {
    /// The oldest message of the emergency lane, else of the other one. It looks into both under one
    /// lock, so an ordinary message never comes before an urgent one that was sent before it.
    pub fn next(&self) -> Option<T> {
        let mut lanes = lock(&self.lanes);
        lanes.emergency.take().or_else(|| lanes.ordinary.take())
    }

    /// Nothing if only ordinary messages wait. For those there is only `next`, because an urgent one
    /// may have come since anyone looked.
    pub fn next_urgent(&self) -> Option<T> {
        lock(&self.lanes).emergency.take()
    }

    /// The sender is gone, and everything it sent was taken.
    pub fn is_over(&self) -> bool {
        let lanes = lock(&self.lanes);
        let waiting = [&lanes.emergency, &lanes.ordinary];
        lanes.sender_is_gone && waiting.iter().all(|lane| lane.messages.is_empty())
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        let mut lanes = lock(&self.lanes);
        lanes.receiver_is_gone = true;
        lanes.emergency.clear();
        lanes.ordinary.clear();
    }
}

impl Message for Input {
    fn leg(&self) -> Option<LegId> {
        match self {
            Self::Signal(event) => event.leg(),
            Self::Sound(event) => event.leg(),
            Self::Message(MessageEvent::Go { leg } | MessageEvent::No { leg }) => Some(*leg),
            Self::Message(MessageEvent::Left { .. })
            | Self::Due
            | Self::Site(_)
            | Self::Closed(_)
            | Self::ServerHere(_)
            | Self::UsedUp(_)
            | Self::Attempts(_)
            | Self::Drain(_)
            | Self::Stop => None,
        }
    }

    fn is_ending(&self) -> bool {
        match self {
            Self::Signal(event) => event.is_ending(),
            Self::Sound(event) => event.is_ending(),
            Self::Message(event) => matches!(event, MessageEvent::No { .. }),
            Self::Stop => true,
            _ => false,
        }
    }

    fn can_wait(&self) -> bool {
        matches!(self, Self::Signal(SignalEvent::InVain { .. }))
    }

    fn lane(&self) -> Lane {
        match self {
            Self::Signal(event) => event.lane(),
            Self::Sound(event) => event.lane(),
            // Nothing that waits is worth beginning any more.
            Self::Stop => Lane::Emergency,
            // The next call for help counts after these.
            Self::Attempts(_) => Lane::Emergency,
            // Nobody leaves a message in a call for help.
            Self::Message(_)
            | Self::Due
            | Self::Site(_)
            | Self::Closed(_)
            | Self::ServerHere(_)
            | Self::UsedUp(_)
            | Self::Drain(_) => Lane::Ordinary,
        }
    }
}

impl Message for SignalEvent {
    fn leg(&self) -> Option<LegId> {
        self.leg()
    }

    fn is_ending(&self) -> bool {
        matches!(self, Self::Gone { .. } | Self::Refused { .. })
    }

    fn lane(&self) -> Lane {
        self.lane()
    }
}

impl Message for SignalOrder {
    fn leg(&self) -> Option<LegId> {
        self.leg()
    }

    fn is_ending(&self) -> bool {
        matches!(self, Self::End { .. })
    }

    fn lane(&self) -> Lane {
        self.lane()
    }
}

impl Message for SoundOrder {
    fn leg(&self) -> Option<LegId> {
        self.leg()
    }

    fn is_ending(&self) -> bool {
        matches!(self, Self::Close { .. })
    }

    fn lane(&self) -> Lane {
        self.lane()
    }
}

impl Message for SoundEvent {
    fn leg(&self) -> Option<LegId> {
        self.leg()
    }

    fn is_ending(&self) -> bool {
        matches!(self, Self::Failed { .. })
    }

    fn lane(&self) -> Lane {
        self.lane()
    }
}

#[cfg(test)]
mod tests {
    use types::{Caller, Dialled, Gone, OfferId, Side, WayIn, Where};

    use super::*;
    use crate::{
        network::Order,
        test_support::{HERE, leg, record},
    };

    const LANES: [(Lane, usize, usize); 2] = [
        (Lane::Ordinary, QUEUE_MESSAGES, LEGS),
        (Lane::Emergency, EMERGENCY_QUEUE_MESSAGES, EMERGENCY_LEGS),
    ];

    struct Bench {
        sender: Sender<SoundEvent>,
        receiver: Receiver<SoundEvent>,
        woken: Arc<AtomicUsize>,
        crowd: Crowd,
    }

    fn bench() -> Bench {
        let woken = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&woken);
        let crowd = Crowd::default();
        let (sender, receiver) = queue(&crowd, move || {
            count.fetch_add(1, Ordering::SeqCst);
        });
        Bench {
            sender,
            receiver,
            woken,
            crowd,
        }
    }

    /// Something about a leg that goes on, and its end.
    fn ready(lane: Lane, n: usize) -> SoundEvent {
        let leg = leg(lane, n.try_into().unwrap());
        SoundEvent::Ready { leg }
    }

    fn failed(lane: Lane, n: usize) -> SoundEvent {
        let leg = leg(lane, n.try_into().unwrap());
        SoundEvent::Failed { leg }
    }

    impl Bench {
        /// Until only endings fit.
        fn fill(&self, lane: Lane) -> usize {
            (0..)
                .find(|n| self.sender.send(ready(lane, *n)).is_err())
                .unwrap()
        }
    }

    #[test]
    fn emergency_calls_come_first_and_each_lane_keeps_its_order() {
        let bench = bench();
        for n in 0..3 {
            bench.sender.send(ready(Lane::Ordinary, n)).unwrap();
            bench.sender.send(ready(Lane::Emergency, n)).unwrap();
        }
        let all: Vec<_> = std::iter::from_fn(|| bench.receiver.next()).collect();
        let lane = |lane| (0..3).map(move |n| ready(lane, n));
        let expected: Vec<_> = lane(Lane::Emergency).chain(lane(Lane::Ordinary)).collect();
        assert_eq!(all, expected);
    }

    #[test]
    fn calls_for_help_from_before_the_start_count_before_the_next_one() {
        let (sender, receiver) = queue(&Crowd::default(), || {});
        let (leg, why) = (leg(Lane::Emergency, 1), Gone::HungUp);
        let next = Input::Signal(SignalEvent::Gone { leg, why });
        for input in [Input::Attempts(Vec::new()), next.clone()] {
            sender.send(input).unwrap();
        }
        let first = receiver.next_urgent();
        assert_eq!(first, Some(Input::Attempts(Vec::new())));
        assert_eq!(receiver.next_urgent(), Some(next));
    }

    #[test]
    fn a_call_in_vain_waits_until_half_of_its_lane_is_empty() {
        let crowd = Crowd::default();
        let (sender, receiver) = queue(&crowd, || {});
        let in_vain = || {
            sender.send(Input::Signal(SignalEvent::InVain {
                record: record(),
                from: Caller::Stranger(WayIn::LocalNetwork),
                address: Where::Direct(HERE.into()),
                is_at_home: false,
                dialled: Dialled::parse("000").unwrap(),
                count: 1,
            }))
        };
        let most = EMERGENCY_QUEUE_MESSAGES;
        let sent = (0..).take_while(|_| in_vain().is_ok()).count();
        assert_eq!(sent, most / 2);
        // So they alone are no reason to refuse ordinary calls.
        assert!(!crowd.is_here());
        // A new call still has a place.
        let leg = leg(Lane::Emergency, 1);
        let call = Input::Signal(SignalEvent::Confirmed { leg });
        sender.send(call).unwrap();
        let still_waits = |_: &usize| in_vain().is_err() && receiver.next().is_some();
        let taken = (0..).take_while(still_waits).count();
        assert_eq!(taken, 2);
        // Memory that is short is no reason to wait: that can last until the engine starts again.
        receiver.next().unwrap();
        crowd.begin();
        in_vain().unwrap();
    }

    /// One thread sends an urgent message and then an ordinary one, while another looks all the time.
    /// It has to get them in this order, in each round.
    #[track_caller]
    fn nothing_overtakes(look: fn(&Receiver<SoundEvent>) -> Option<SoundEvent>) {
        const ROUNDS: usize = 20_000;
        let Bench {
            sender, receiver, ..
        } = bench();
        let taken = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&taken);
        let sends = std::thread::spawn(move || {
            for n in 0..ROUNDS {
                sender.send(ready(Lane::Emergency, n)).unwrap();
                sender.send(ready(Lane::Ordinary, n)).unwrap();
                // Until both are taken, or the test has failed.
                while seen.load(Ordering::SeqCst) < 2 * (n + 1) && Arc::strong_count(&seen) > 1 {
                    std::thread::yield_now();
                }
            }
        });
        for n in 0..ROUNDS {
            for lane in [Lane::Emergency, Lane::Ordinary] {
                let message = std::iter::repeat_with(|| look(&receiver)).flatten().next();
                assert_eq!(message, Some(ready(lane, n)));
                taken.fetch_add(1, Ordering::SeqCst);
            }
        }
        sends.join().unwrap();
    }

    #[test]
    fn nothing_overtakes_an_urgent_message() {
        nothing_overtakes(Receiver::next);
    }

    /// As the exchange does it, which reads two queues.
    #[test]
    fn nor_does_it_after_a_look_for_urgent_ones_only() {
        nothing_overtakes(|receiver| receiver.next_urgent().or_else(|| receiver.next()));
    }

    /// Whether `message` is taken only after what was sent before it.
    #[track_caller]
    fn comes_last<T: Message + Clone + PartialEq + std::fmt::Debug>(before: [T; 2], message: &T) {
        let (sender, receiver) = queue(&Crowd::default(), || {});
        for message in before.into_iter().chain([message.clone()]) {
            sender.send(message).unwrap();
        }
        let all: Vec<_> = std::iter::from_fn(|| receiver.next()).collect();
        assert_eq!((all.len(), all.last()), (3, Some(message)));
    }

    #[test]
    fn a_message_about_two_lanes_overtakes_nothing_about_either() {
        let (ordinary, emergency) = (leg(Lane::Ordinary, 1), leg(Lane::Emergency, 1));
        for (a, b, expected) in [
            (ordinary, emergency, Lane::Ordinary),
            (emergency, ordinary, Lane::Ordinary),
            (ordinary, ordinary, Lane::Ordinary),
            (emergency, emergency, Lane::Emergency),
        ] {
            let id = OfferId { by: Side::Us, n: 0 };
            let like = Some(b);
            for order in [
                SoundOrder::Join { a, b },
                SoundOrder::MakeOffer { leg: a, id, like },
                SoundOrder::MakeAnswer { leg: a, id, like },
            ] {
                assert_eq!(order.lane(), expected);
                comes_last([a, b].map(|leg| SoundOrder::Close { leg }), &order);
            }
            let transfer = SignalEvent::Transfer {
                leg: a,
                to: Dialled::parse("102").unwrap(),
                joining: Some(b),
            };
            assert_eq!(transfer.lane(), expected);
            comes_last([a, b].map(|leg| SignalEvent::Confirmed { leg }), &transfer);
        }
    }

    /// Also before what waits for the ordinary calls.
    #[test]
    fn a_call_that_makes_room_ends_before_the_one_that_needs_it() {
        let (ordinary, emergency) = (leg(Lane::Ordinary, 1), leg(Lane::Emergency, 1));
        let (sender, receiver) = queue(&Crowd::default(), || {});
        let why = types::Cause::MadeRoom;
        let end = SignalOrder::End { leg: ordinary, why };
        let [waits, needs_it] = [ordinary, emergency].map(|leg| SignalOrder::Ask { leg });
        for order in [&waits, &end, &needs_it] {
            sender.send(Order::Signal(order.clone())).unwrap();
        }
        let orders = std::iter::from_fn(|| match receiver.next()? {
            Order::Signal(order) => Some(order),
            other => panic!("{other:?}"),
        });
        assert_eq!(orders.collect::<Vec<_>>(), [end, needs_it, waits]);
    }

    #[test]
    fn a_full_lane_leaves_the_other_one_free() {
        for [(full, most, legs), (other, ..)] in [LANES, [LANES[1], LANES[0]]] {
            let bench = bench();
            assert_eq!(bench.fill(full), most - 2 * legs);
            let next = ready(full, most);
            assert_eq!(bench.sender.send(next.clone()), Err(Full(next.clone())));
            assert_eq!(bench.sender.send(ready(other, 0)), Ok(()));
            if other == Lane::Emergency {
                assert_eq!(bench.receiver.next_urgent(), Some(ready(other, 0)));
            }
            // One place is free again, and what was there before is still in order.
            assert_eq!(bench.receiver.next(), Some(ready(full, 0)));
            assert_eq!(bench.sender.send(next), Ok(()));
            assert_eq!(bench.receiver.next(), Some(ready(full, 1)));
        }
    }

    #[test]
    fn the_end_of_every_possible_leg_still_fits() {
        for (lane, most, legs) in LANES {
            let bench = bench();
            let before = bench.fill(lane);
            // The second one for a leg takes no place.
            for n in (0..2 * legs).chain(0..legs) {
                assert_eq!(bench.sender.send(failed(lane, n)), Ok(()), "{lane:?} {n}");
            }
            let more = failed(lane, 2 * legs);
            assert_eq!(bench.sender.send(more.clone()), Err(Full(more)));
            assert_eq!(bench.sender.send(failed(lane, 0)), Ok(()));
            let all: Vec<_> = std::iter::from_fn(|| bench.receiver.next()).collect();
            assert_eq!(all.len(), most);
            let ends = all.into_iter().skip(before);
            assert!(ends.eq((0..2 * legs).map(|n| failed(lane, n))));
        }
    }

    #[test]
    fn what_ends_a_leg_and_what_does_not() {
        let leg = leg(Lane::Ordinary, 1);
        let (why, broken) = (Gone::HungUp, types::Cause::Broken);
        let refusal = types::Refusal::Busy;
        for ending in [
            SignalEvent::Gone { leg, why },
            SignalEvent::Refused {
                leg,
                code: 486,
                why: refusal,
            },
        ] {
            assert!(Input::Signal(ending).is_ending());
        }
        assert!(Input::Sound(SoundEvent::Failed { leg }).is_ending());
        assert!(SignalOrder::End { leg, why: broken }.is_ending());
        assert!(SoundOrder::Close { leg }.is_ending());

        assert!(!Input::Signal(SignalEvent::Confirmed { leg }).is_ending());
        assert!(!Input::Sound(SoundEvent::Ready { leg }).is_ending());
        assert!(!Input::Due.is_ending());
        let sdp = types::Sdp::new("").unwrap();
        assert!(
            !SignalOrder::Answer {
                leg,
                shown: None,
                sdp
            }
            .is_ending()
        );
        assert!(!SoundOrder::Silence { leg }.is_ending());
    }

    /// Behind a thousand other messages, it would come after the time that phones have to hear it.
    #[test]
    fn the_wish_to_stop_overtakes_all_ordinary_calls_and_always_fits() {
        let (sender, receiver) = queue(&Crowd::default(), || {});
        let signal = |lane, n| Input::Signal(SignalEvent::Confirmed { leg: leg(lane, n) });
        sender.send(signal(Lane::Ordinary, 1)).unwrap();
        let count = (0..).find(|n| sender.send(signal(Lane::Emergency, *n)).is_err());
        sender.send(Input::Stop).unwrap();
        let emergency = std::iter::from_fn(|| receiver.next_urgent());
        assert_eq!(emergency.last(), Some(Input::Stop));
        assert!(count.is_some_and(|count| count > 0));
        assert_eq!(receiver.next(), Some(signal(Lane::Ordinary, 1)));
    }

    #[test]
    fn it_is_crowded_from_three_quarters_until_half() {
        for (lane, most, _) in LANES {
            let bench = bench();
            let is_crowded = || bench.crowd.is_here();
            for n in 1..=most / 4 * 3 {
                assert!(!is_crowded(), "{n}");
                bench.sender.send(ready(lane, n)).unwrap();
            }
            assert!(is_crowded());
            for left in (most / 2..most / 4 * 3).rev() {
                assert!(is_crowded(), "{left}");
                bench.receiver.next().unwrap();
            }
            assert!(!is_crowded());
            // Not again before it is as full as the first time.
            bench.sender.send(ready(lane, 0)).unwrap();
            assert!(!is_crowded());
        }
    }

    #[test]
    fn it_is_crowded_while_any_lane_of_any_queue_is() {
        let crowd = Crowd::default();
        let (first, second) = (queue(&crowd, || {}), queue(&crowd, || {}));
        for (sender, _) in [&first, &second] {
            while sender.send(ready(Lane::Ordinary, 0)).is_ok() {}
        }
        drop(first.1);
        assert!(crowd.is_here());
        drop(second.1);
        assert!(!crowd.is_here());
    }

    #[test]
    fn the_receiver_is_woken_for_each_message_and_at_the_end() {
        let bench = bench();
        let woken = || bench.woken.load(Ordering::SeqCst);
        bench.sender.send(ready(Lane::Ordinary, 0)).unwrap();
        assert_eq!(woken(), 1);
        assert!(!bench.receiver.is_over());
        drop(bench.sender);
        assert_eq!(bench.woken.load(Ordering::SeqCst), 2);
        // What was sent before the end still counts.
        assert!(!bench.receiver.is_over());
        assert_eq!(bench.receiver.next(), Some(ready(Lane::Ordinary, 0)));
        assert!(bench.receiver.is_over());
    }

    #[test]
    fn nothing_is_kept_for_a_receiver_that_is_gone() {
        let bench = bench();
        bench.fill(Lane::Ordinary);
        assert!(bench.crowd.is_here() && !bench.sender.is_over());
        drop(bench.receiver);
        assert!(!bench.crowd.is_here() && bench.sender.is_over());
        for n in 0..=QUEUE_MESSAGES {
            assert_eq!(bench.sender.send(ready(Lane::Ordinary, n)), Ok(()));
        }
        assert!(lock(&bench.sender.lanes).ordinary.messages.is_empty());
    }
}
