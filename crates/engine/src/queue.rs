//! What one thread sends to another.
//!
//! Each queue has two lanes: one for calls to emergency services, which is emptied first, and one
//! for everything else. Both have a limit and keep their order. When one end is dropped, also by a
//! panic, the other end notices. That is how the engine stops: each thread ends when a queue that
//! it reads is over.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use calls::Input;
use types::{
    Lane, LegId, SignalEvent, SignalOrder, SoundEvent, SoundOrder,
    limits::{EMERGENCY_QUEUE_MESSAGES, QUEUE_MESSAGES},
};

pub trait Message {
    /// A leg stays in the lane it began in. What belongs to no leg is ordinary.
    fn lane(&self) -> Lane;
}

struct Lanes<T> {
    emergency: VecDeque<T>,
    ordinary: VecDeque<T>,
    sender_is_gone: bool,
    receiver_is_gone: bool,
}

type Shared<T> = Arc<Mutex<Lanes<T>>>;

pub struct Sender<T> {
    lanes: Shared<T>,
    wake: Box<dyn Fn() + Send>,
}

pub struct Receiver<T> {
    lanes: Shared<T>,
}

/// The message did not fit and is lost.
#[derive(Debug, PartialEq, Eq)]
pub struct Full;

/// `wake` is called after each message and when the sender is gone. It has to wake the receiving
/// thread, or keep it from falling asleep.
pub fn queue<T: Message>(wake: impl Fn() + Send + 'static) -> (Sender<T>, Receiver<T>) {
    let lanes = Arc::new(Mutex::new(Lanes {
        emergency: VecDeque::new(),
        ordinary: VecDeque::new(),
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
    pub fn send(&self, message: T) -> Result<(), Full> {
        let mut lanes = lock(&self.lanes);
        if lanes.receiver_is_gone {
            // The engine is stopping, and nobody is interested any more.
            return Ok(());
        }
        let (lane, most) = match message.lane() {
            Lane::Emergency => (&mut lanes.emergency, EMERGENCY_QUEUE_MESSAGES),
            Lane::Ordinary => (&mut lanes.ordinary, QUEUE_MESSAGES),
        };
        if lane.len() >= most {
            return Err(Full);
        }
        lane.push_back(message);
        drop(lanes);
        (self.wake)();
        Ok(())
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        lock(&self.lanes).sender_is_gone = true;
        (self.wake)();
    }
}

impl<T> Receiver<T> {
    /// The oldest message of the emergency lane, else of the other one.
    pub fn next(&self) -> Option<T> {
        self.take(Lane::Emergency)
            .or_else(|| self.take(Lane::Ordinary))
    }

    pub fn take(&self, lane: Lane) -> Option<T> {
        let mut lanes = lock(&self.lanes);
        match lane {
            Lane::Emergency => lanes.emergency.pop_front(),
            Lane::Ordinary => lanes.ordinary.pop_front(),
        }
    }

    /// The sender is gone, and everything it sent was taken.
    pub fn is_over(&self) -> bool {
        let lanes = lock(&self.lanes);
        lanes.sender_is_gone && lanes.emergency.is_empty() && lanes.ordinary.is_empty()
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

/// For a message about two legs. If they are in different lanes, it goes in the ordinary one. By the
/// time it is taken there, everything that was sent before about either of them has been taken.
fn lane_of(leg: LegId, other: Option<LegId>) -> Lane {
    match other {
        Some(other) if other.lane != leg.lane => Lane::Ordinary,
        _ => leg.lane,
    }
}

impl Message for Input {
    fn lane(&self) -> Lane {
        match self {
            Self::Signal(event) => event.lane(),
            Self::Sound(event) => event.lane(),
            // There is always room for it, and nothing that waits is worth beginning any more.
            Self::Stop => Lane::Emergency,
            Self::Due
            | Self::Site(_)
            | Self::ServerHere(_)
            | Self::Attempts(_)
            | Self::Drain(_) => Lane::Ordinary,
        }
    }
}

impl Message for SignalEvent {
    fn lane(&self) -> Lane {
        match self {
            Self::Called { leg, .. }
            | Self::Rings { leg, .. }
            | Self::Answered { leg, .. }
            | Self::Refused { leg, .. }
            | Self::Confirmed { leg }
            | Self::Gone { leg, .. }
            | Self::Offered { leg, .. }
            | Self::Accepted { leg, .. }
            | Self::Rejected { leg, .. } => leg.lane,
            Self::Transfer { leg, joining, .. } => lane_of(*leg, *joining),
            Self::Registered { .. }
            | Self::Unregistered { .. }
            | Self::Contact { .. }
            | Self::Trunk { .. } => Lane::Ordinary,
        }
    }
}

impl Message for SignalOrder {
    fn lane(&self) -> Lane {
        match self {
            Self::Call { leg, .. }
            | Self::Progress { leg, .. }
            | Self::Answer { leg, .. }
            | Self::End { leg, .. }
            | Self::Offer { leg, .. }
            | Self::Accept { leg, .. }
            | Self::Reject { leg, .. }
            | Self::TransferResult { leg, .. } => leg.lane,
            Self::Check { lane, .. } => *lane,
        }
    }
}

impl Message for SoundOrder {
    fn lane(&self) -> Lane {
        match self {
            Self::MakeOffer { leg, like, .. } | Self::MakeAnswer { leg, like, .. } => {
                lane_of(*leg, *like)
            }
            Self::Join { a, b } => lane_of(*a, Some(*b)),
            Self::Open { leg, .. }
            | Self::TakeOffer { leg, .. }
            | Self::TakeAnswer { leg, .. }
            | Self::Close { leg }
            | Self::Withdraw { leg, .. }
            | Self::Play { leg, .. }
            | Self::Silence { leg }
            | Self::Apart { leg }
            | Self::Start { leg } => leg.lane,
            Self::Check { lane, .. } => *lane,
        }
    }
}

impl Message for SoundEvent {
    fn lane(&self) -> Lane {
        match self {
            Self::Ours { leg, .. }
            | Self::Unusable { leg, .. }
            | Self::Failed { leg }
            | Self::Direction { leg, .. }
            | Self::FirstSound { leg }
            | Self::Quiet { leg, .. }
            | Self::Ready { leg }
            | Self::Played { leg }
            | Self::Digit { leg, .. } => leg.lane,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use types::{Dialled, Maker, OfferId, Side};

    use super::*;

    impl Message for (Lane, usize) {
        fn lane(&self) -> Lane {
            self.0
        }
    }

    type Numbers = (Sender<(Lane, usize)>, Receiver<(Lane, usize)>);

    fn counted() -> (Numbers, Arc<AtomicUsize>) {
        let woken = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&woken);
        let wake = move || {
            count.fetch_add(1, Ordering::SeqCst);
        };
        (queue(wake), woken)
    }

    #[test]
    fn emergency_calls_come_first_and_each_lane_keeps_its_order() {
        let ((sender, receiver), _) = counted();
        for n in 0..3 {
            sender.send((Lane::Ordinary, n)).unwrap();
            sender.send((Lane::Emergency, n)).unwrap();
        }
        let all: Vec<_> = std::iter::from_fn(|| receiver.next()).collect();
        let lane = |lane| (0..3).map(move |n| (lane, n));
        let expected: Vec<_> = lane(Lane::Emergency).chain(lane(Lane::Ordinary)).collect();
        assert_eq!(all, expected);
    }

    #[test]
    fn a_message_about_two_lanes_overtakes_nothing_about_either() {
        let leg = |lane| LegId {
            maker: Maker::Exchange,
            lane,
            n: 1,
        };
        let (ordinary, emergency) = (leg(Lane::Ordinary), leg(Lane::Emergency));
        for (a, b, expected) in [
            (ordinary, emergency, Lane::Ordinary),
            (emergency, ordinary, Lane::Ordinary),
            (ordinary, ordinary, Lane::Ordinary),
            (emergency, emergency, Lane::Emergency),
        ] {
            let id = OfferId { by: Side::Us, n: 0 };
            let like = Some(b);
            let to = Dialled::parse("102").unwrap();
            let joining = Some(b);
            assert_eq!(SoundOrder::Join { a, b }.lane(), expected);
            assert_eq!(SoundOrder::MakeOffer { leg: a, id, like }.lane(), expected);
            assert_eq!(SoundOrder::MakeAnswer { leg: a, id, like }.lane(), expected);
            assert_eq!(
                SignalEvent::Transfer {
                    leg: a,
                    to,
                    joining
                }
                .lane(),
                expected
            );
        }
    }

    #[test]
    fn a_full_lane_leaves_the_other_one_free() {
        for (full, most, other) in [
            (Lane::Ordinary, QUEUE_MESSAGES, Lane::Emergency),
            (Lane::Emergency, EMERGENCY_QUEUE_MESSAGES, Lane::Ordinary),
        ] {
            let ((sender, receiver), _) = counted();
            for n in 0..most {
                assert_eq!(sender.send((full, n)), Ok(()));
            }
            assert_eq!(sender.send((full, most)), Err(Full));
            assert_eq!(sender.send((other, 0)), Ok(()));
            // One place is free again, and what was there before is still in order.
            assert_eq!(receiver.take(full), Some((full, 0)));
            assert_eq!(sender.send((full, most)), Ok(()));
            assert_eq!(receiver.take(full), Some((full, 1)));
        }
    }

    #[test]
    fn the_receiver_is_woken_for_each_message_and_at_the_end() {
        let ((sender, receiver), woken) = counted();
        sender.send((Lane::Ordinary, 0)).unwrap();
        assert_eq!(woken.load(Ordering::SeqCst), 1);
        assert!(!receiver.is_over());
        drop(sender);
        assert_eq!(woken.load(Ordering::SeqCst), 2);
        // What was sent before the end still counts.
        assert!(!receiver.is_over());
        assert_eq!(receiver.next(), Some((Lane::Ordinary, 0)));
        assert!(receiver.is_over());
    }

    #[test]
    fn nothing_is_kept_for_a_receiver_that_is_gone() {
        let ((sender, receiver), _) = counted();
        sender.send((Lane::Ordinary, 0)).unwrap();
        drop(receiver);
        for n in 0..=QUEUE_MESSAGES {
            assert_eq!(sender.send((Lane::Ordinary, n)), Ok(()));
        }
        assert!(lock(&sender.lanes).ordinary.is_empty());
    }
}
