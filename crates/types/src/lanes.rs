//! Which leg a message between two threads is about, and in which lane it goes.
//!
//! The lane for calls to emergency services is emptied first, and each lane keeps its order. A leg
//! stays in the lane it began in, so what is said about it arrives in the order in which it was
//! said. There are two exceptions. An end that makes room for a call to emergency services goes in
//! the lane for those. And a message about two legs in different lanes waits in the ordinary one,
//! so what is said later about the urgent leg can overtake it. No call has two such legs yet.

use crate::{Cause, Lane, LegId, SignalEvent, SignalOrder, SoundEvent, SoundOrder};

/// For a message about two legs. If they are in different lanes, it goes in the ordinary one. There
/// it comes after everything that was sent before about either of them, because whoever takes it
/// looks into both lanes under one lock.
fn lane_of(leg: LegId, other: Option<LegId>) -> Lane {
    match other {
        Some(other) if other.lane != leg.lane => Lane::Ordinary,
        _ => leg.lane,
    }
}

impl SignalEvent {
    /// `None` if it belongs to no leg. Of two legs, the one that ends if this gets lost.
    pub fn leg(&self) -> Option<LegId> {
        self.place().0
    }

    pub fn lane(&self) -> Lane {
        self.place().1
    }

    fn place(&self) -> (Option<LegId>, Lane) {
        match self {
            Self::Called { leg, .. }
            | Self::Trying { leg }
            | Self::Rings { leg, .. }
            | Self::Answered { leg, .. }
            | Self::Refused { leg, .. }
            | Self::Confirmed { leg }
            | Self::Gone { leg, .. }
            | Self::Asked { leg, .. }
            | Self::Offered { leg, .. }
            | Self::Accepted { leg, .. }
            | Self::Rejected { leg, .. } => (Some(*leg), leg.lane),
            Self::Transfer { leg, joining, .. } => (Some(*leg), lane_of(*leg, *joining)),
            Self::Registered { .. }
            | Self::Unregistered { .. }
            | Self::Contact { .. }
            | Self::Trunk { .. } => (None, Lane::Ordinary),
            Self::InVain { .. } => (None, Lane::Emergency),
        }
    }
}

impl SignalOrder {
    /// `None` if it belongs to no leg.
    pub fn leg(&self) -> Option<LegId> {
        self.place().0
    }

    pub fn lane(&self) -> Lane {
        self.place().1
    }

    fn place(&self) -> (Option<LegId>, Lane) {
        match self {
            // It leaves before the call that needs its place.
            Self::End {
                leg,
                why: Cause::MadeRoom,
            } => (Some(*leg), Lane::Emergency),
            Self::Call { leg, .. }
            | Self::Progress { leg, .. }
            | Self::Answer { leg, .. }
            | Self::End { leg, .. }
            | Self::Offer { leg, .. }
            | Self::Accept { leg, .. }
            | Self::Reject { leg, .. }
            | Self::Ask { leg }
            | Self::TransferResult { leg, .. } => (Some(*leg), leg.lane),
            // So that it arrives also when there is no room for ordinary calls.
            Self::LetThrough { .. } => (None, Lane::Emergency),
            Self::Check { lane, .. } => (None, *lane),
        }
    }
}

impl SoundOrder {
    /// `None` if it belongs to no leg. Of two legs, the one that ends if this gets lost.
    pub fn leg(&self) -> Option<LegId> {
        self.place().0
    }

    pub fn lane(&self) -> Lane {
        self.place().1
    }

    fn place(&self) -> (Option<LegId>, Lane) {
        match self {
            Self::Open { leg, .. }
            | Self::TakeOffer { leg, .. }
            | Self::TakeAnswer { leg, .. }
            | Self::Close { leg }
            | Self::Withdraw { leg, .. }
            | Self::Play { leg, .. }
            | Self::Silence { leg }
            | Self::TakeMessage { leg }
            | Self::Apart { leg }
            | Self::Start { leg } => (Some(*leg), leg.lane),
            Self::MakeOffer { leg, like, .. } | Self::MakeAnswer { leg, like, .. } => {
                (Some(*leg), lane_of(*leg, *like))
            }
            Self::Join { a, b } => (Some(*a), lane_of(*a, Some(*b))),
            Self::Check { lane, .. } => (None, *lane),
        }
    }
}

impl SoundEvent {
    /// `None` if it belongs to no leg.
    pub fn leg(&self) -> Option<LegId> {
        self.place().0
    }

    pub fn lane(&self) -> Lane {
        self.place().1
    }

    fn place(&self) -> (Option<LegId>, Lane) {
        match self {
            Self::Ours { leg, .. }
            | Self::NoNews { leg, .. }
            | Self::Unusable { leg, .. }
            | Self::Agreed { leg, .. }
            | Self::Unlisted { leg, .. }
            | Self::Failed { leg }
            | Self::Direction { leg, .. }
            | Self::FirstSound { leg }
            | Self::Quiet { leg, .. }
            | Self::Ready { leg }
            | Self::Played { leg }
            | Self::Digit { leg, .. } => (Some(*leg), leg.lane),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        net::{IpAddr, Ipv4Addr},
        time::Duration,
    };

    use super::*;
    use crate::{
        Caller, Clip, ContactId, ContactState, Destination, DeviceId, Dialled, Gone, Maker,
        OfferId, Presence, RecordId, Refusal, Rejection, Repeatable, Sdp, Shown, Side, SoundKind,
        TrunkId, TrunkState, Unusable, WayIn, Where,
    };

    const LANES: [Lane; 2] = [Lane::Emergency, Lane::Ordinary];
    const HERE: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
    const ID: OfferId = OfferId { by: Side::Us, n: 1 };

    fn leg(lane: Lane) -> LegId {
        let maker = Maker::Exchange;
        LegId { maker, lane, n: 1 }
    }

    fn device() -> DeviceId {
        DeviceId::generate(&mut Repeatable::new(1))
    }

    fn sdp() -> Sdp {
        Sdp::new("v=0").unwrap()
    }

    fn dialled() -> Dialled {
        Dialled::parse("102").unwrap()
    }

    /// One of each kind.
    fn events(leg: LegId) -> [SignalEvent; 12] {
        let (sdp, id) = (sdp(), ID);
        [
            SignalEvent::Called {
                leg,
                record: RecordId::generate(&mut Repeatable::new(1)),
                from: Caller::Device(device()),
                address: Where::Direct(HERE),
                is_at_home: false,
                dialled: dialled(),
                unknown: None,
                shown: None,
                sdp: None,
            },
            SignalEvent::Trying { leg },
            SignalEvent::Rings { leg, early: None },
            SignalEvent::Answered { leg, sdp: None },
            SignalEvent::Refused {
                leg,
                code: 486,
                why: Refusal::Busy,
            },
            SignalEvent::Confirmed { leg },
            SignalEvent::Gone {
                leg,
                why: Gone::HungUp,
            },
            SignalEvent::Asked {
                leg,
                phone: Presence::Replied,
            },
            SignalEvent::Offered { leg, id, sdp: None },
            SignalEvent::Accepted { leg, id, sdp },
            SignalEvent::Rejected {
                leg,
                id,
                why: Rejection::NoReply,
            },
            SignalEvent::Transfer {
                leg,
                to: dialled(),
                joining: None,
            },
        ]
    }

    fn orders(leg: LegId) -> [SignalOrder; 9] {
        let (sdp, id) = (sdp(), ID);
        let contact = ContactId(1);
        [
            SignalOrder::Call {
                leg,
                record: RecordId::generate(&mut Repeatable::new(1)),
                to: Destination::Contact {
                    device: device(),
                    contact,
                },
                shown: Shown {
                    number: None,
                    name: None,
                },
                call: None,
                may_be_help: true,
                sdp: sdp.clone(),
            },
            SignalOrder::Progress { leg, early: None },
            SignalOrder::Answer {
                leg,
                shown: None,
                sdp: sdp.clone(),
            },
            SignalOrder::End {
                leg,
                why: Cause::HungUp,
            },
            SignalOrder::Offer {
                leg,
                id,
                sdp: sdp.clone(),
            },
            SignalOrder::Accept { leg, id, sdp },
            SignalOrder::Reject {
                leg,
                id,
                why: Rejection::NoReply,
            },
            SignalOrder::Ask { leg },
            SignalOrder::TransferResult {
                leg,
                result: Ok(()),
            },
        ]
    }

    fn sound_orders(leg: LegId) -> [SoundOrder; 13] {
        let (sdp, id, like) = (sdp(), ID, None);
        [
            SoundOrder::Open {
                leg,
                kind: SoundKind::App { browser_at: None },
                wait: false,
            },
            SoundOrder::MakeOffer { leg, id, like },
            SoundOrder::MakeAnswer { leg, id, like },
            SoundOrder::TakeOffer {
                leg,
                id,
                sdp: sdp.clone(),
            },
            SoundOrder::TakeAnswer { leg, id, sdp },
            SoundOrder::Join { a: leg, b: leg },
            SoundOrder::Close { leg },
            SoundOrder::Withdraw { leg, id },
            SoundOrder::Play {
                leg,
                clips: vec![Clip::Hold],
                repeat: true,
            },
            SoundOrder::Silence { leg },
            SoundOrder::TakeMessage { leg },
            SoundOrder::Apart { leg },
            SoundOrder::Start { leg },
        ]
    }

    fn sound_events(leg: LegId) -> [SoundEvent; 12] {
        let (sdp, id) = (sdp(), ID);
        [
            SoundEvent::Ours { leg, id, sdp },
            SoundEvent::NoNews { leg, id },
            SoundEvent::Unusable {
                leg,
                id,
                why: Unusable::Malformed,
            },
            SoundEvent::Agreed { leg, id },
            SoundEvent::Unlisted { leg, address: HERE },
            SoundEvent::Failed { leg },
            SoundEvent::Direction {
                leg,
                sends: true,
                hears: true,
            },
            SoundEvent::FirstSound { leg },
            SoundEvent::Quiet {
                leg,
                since: Duration::ZERO,
            },
            SoundEvent::Ready { leg },
            SoundEvent::Played { leg },
            SoundEvent::Digit { leg, digit: b'5' },
        ]
    }

    #[test]
    fn each_event_has_one_lane() {
        for lane in LANES {
            let leg = leg(lane);
            let expected = (Some(leg), lane);
            for event in events(leg) {
                assert_eq!((event.leg(), event.lane()), expected, "{event:?}");
            }
            for order in orders(leg) {
                assert_eq!((order.leg(), order.lane()), expected, "{order:?}");
            }
            for order in sound_orders(leg) {
                assert_eq!((order.leg(), order.lane()), expected, "{order:?}");
            }
            for event in sound_events(leg) {
                assert_eq!((event.leg(), event.lane()), expected, "{event:?}");
            }
        }
    }

    #[test]
    fn what_is_about_two_lanes_is_ordinary() {
        let [emergency, ordinary] = LANES.map(leg);
        for (a, b) in [(emergency, ordinary), (ordinary, emergency)] {
            let (id, like) = (ID, Some(b));
            for order in [
                SoundOrder::Join { a, b },
                SoundOrder::MakeOffer { leg: a, id, like },
                SoundOrder::MakeAnswer { leg: a, id, like },
            ] {
                let place = (order.leg(), order.lane());
                assert_eq!(place, (Some(a), Lane::Ordinary), "{order:?}");
            }
            let transfer = SignalEvent::Transfer {
                leg: a,
                to: dialled(),
                joining: Some(b),
            };
            let place = (transfer.leg(), transfer.lane());
            assert_eq!(place, (Some(a), Lane::Ordinary));
        }
    }

    #[test]
    fn what_is_about_no_leg_is_ordinary() {
        let contact = ContactId(1);
        for event in [
            SignalEvent::Registered {
                device: device(),
                contact,
                address: HERE,
            },
            SignalEvent::Unregistered { device: device() },
            SignalEvent::Contact {
                contact,
                state: ContactState::Alive,
            },
            SignalEvent::Trunk {
                trunk: TrunkId(1),
                state: TrunkState::Ready,
            },
        ] {
            let place = (event.leg(), event.lane());
            assert_eq!(place, (None, Lane::Ordinary), "{event:?}");
        }
    }

    #[test]
    fn what_is_about_emergency_services_overtakes_also_without_a_leg() {
        let numbers = Vec::new();
        let order = SignalOrder::LetThrough { numbers };
        assert_eq!((order.leg(), order.lane()), (None, Lane::Emergency));
        let event = SignalEvent::InVain {
            record: RecordId::generate(&mut Repeatable::new(1)),
            from: Caller::Stranger(WayIn::LocalNetwork),
            address: Where::Direct(HERE),
            is_at_home: false,
            dialled: Dialled::parse("000").unwrap(),
            count: 1,
        };
        assert_eq!((event.leg(), event.lane()), (None, Lane::Emergency));
    }

    #[test]
    fn a_list_of_legs_goes_in_the_lane_that_it_is_about() {
        for lane in LANES {
            let legs = vec![leg(Lane::Emergency), leg(Lane::Ordinary)];
            let order = SoundOrder::Check { lane, legs };
            assert_eq!((order.leg(), order.lane()), (None, lane));
            let legs = vec![leg(Lane::Emergency), leg(Lane::Ordinary)];
            let order = SignalOrder::Check { lane, legs };
            assert_eq!((order.leg(), order.lane()), (None, lane));
        }
    }

    #[test]
    fn an_end_that_makes_room_overtakes_and_no_other_does() {
        for why in [
            Cause::HungUp,
            Cause::NotFound,
            Cause::Busy,
            Cause::NoAnswer,
            Cause::Offline,
            Cause::Full,
            Cause::DeviceFull,
            Cause::NotAllowed,
            Cause::NoCodec,
            Cause::AnsweredElsewhere,
            Cause::TooLong,
            Cause::NoTrunk,
            Cause::DeviceRemoved,
            Cause::Broken,
            Cause::LimitReached,
            Cause::MadeRoom,
        ] {
            for lane in LANES {
                let leg = leg(lane);
                let expected = match why {
                    Cause::MadeRoom => Lane::Emergency,
                    _ => lane,
                };
                let end = SignalOrder::End { leg, why };
                assert_eq!((end.leg(), end.lane()), (Some(leg), expected), "{why:?}");
            }
        }
    }
}
