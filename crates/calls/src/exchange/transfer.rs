//! Whether somebody may give a call to somebody else, and which calls that is about.

use std::time::Duration;

use link::{Entry, Store, Target};
use types::{
    Caller, Cause, DeviceId, Dialled, ExtensionId, Lane, LegId, SignalOrder, SoundKind, Where,
    limits,
};

use super::{After, Exchange};
use crate::{
    Output,
    call::{Call, Stage},
    plan::{OurNumber, Step, emergency, plan},
};

/// What becomes of a call that somebody transfers.
struct Transfer {
    /// The call that goes on, and the leg of whoever transfers it.
    call: u64,
    leg: LegId,
    how: How,
}

enum How {
    To(Step, Option<OurNumber>),
    /// This one is over, and they have heard a greeting there. The one who is left over hears it
    /// from the beginning.
    ToMessages(u64, ExtensionId),
    /// The other one of their two calls, and their leg there.
    Joins(u64, LegId),
    WaitsInPlace(u64),
}

impl Exchange {
    /// Somebody wants to give a call to somebody else. If that is not allowed, everything stays as
    /// it is.
    pub(super) fn transfer(
        &mut self,
        now: Duration,
        asks: LegId,
        to: &Dialled,
        joining: Option<LegId>,
        out: &mut Vec<Output>,
    ) {
        if !self.legs.contains_key(&asks) {
            return;
        }
        let record = self.call_of(asks).map(|call| call.record.id);
        let found = record.map(|record| {
            let what = "whether it can be transferred";
            let found = self.ask(now, record, what, |exchange| {
                exchange.how_to_transfer(asks, to, joining)
            });
            found.unwrap_or(Err(Cause::Broken))
        });
        match found.unwrap_or(Err(Cause::NotAllowed)) {
            Ok(transfer) => self.hand_over(now, asks, transfer, out),
            Err(why) => {
                if let Some(left_out) = self.faults.no_transfer.add(now) {
                    tracing::info!(?asks, ?why, left_out, "a call is not transferred");
                }
                let (leg, result) = (asks, Err(why));
                out.push(Output::Signal(SignalOrder::TransferResult { leg, result }));
            }
        }
    }

    fn call_of(&self, leg: LegId) -> Option<&Call> {
        self.calls.get(&self.legs.get(&leg)?.call)
    }

    fn how_to_transfer(
        &self,
        asks: LegId,
        to: &Dialled,
        joining: Option<LegId>,
    ) -> Result<Transfer, Cause> {
        let find = |leg: LegId| {
            let call = self.call_of(leg)?;
            let device = call.device_at(leg)?;
            (leg.lane == Lane::Ordinary).then_some((call, device))
        };
        let (call, device) = find(asks).ok_or(Cause::NotAllowed)?;
        let transfer = match joining {
            None => {
                let how = self.where_it_goes(call, asks, device, to)?;
                how_with(call, asks, how)
            }
            Some(second) => {
                let other = find(second).filter(|(other, whose)| {
                    let is_another = other.record.n != call.record.n;
                    let are_there = call.is_confirmed() && other.is_confirmed();
                    is_another && are_there && *whose == device
                });
                let (other, _) = other.ok_or(Cause::NotAllowed)?;
                match call.is_joined() {
                    true => to_the_other(call, asks, other, second)?,
                    false => to_the_other(other, second, call, asks)?,
                }
            }
        };
        let goes_out = matches!(&transfer.how, How::To(Step::Outside(_), _))
            || call.costs_something()
            || joining
                .is_some_and(|second| self.call_of(second).is_some_and(Call::costs_something));
        let left = self.calls.values().filter(|it| it.is_left_by(device));
        let left = left.filter(|it| it.costs_something()).count();
        if goes_out && left >= limits::OUTSIDE_TRANSFERS_PER_DEVICE {
            return Err(Cause::DeviceFull);
        }
        Ok(transfer)
    }

    /// Nobody can reach anybody by a transfer whom their phone could not call. So this is asked as
    /// if it dialled the number.
    fn where_it_goes(
        &self,
        call: &Call,
        leg: LegId,
        device: &DeviceId,
        to: &Dialled,
    ) -> Result<How, Cause> {
        if !call.is_joined() {
            return Err(Cause::NotAllowed);
        }
        let from = Caller::Device(device.clone());
        // Nobody may believe that help is on its way while a phone rings somewhere.
        let Err(ordinary) = emergency(&from, to) else {
            return Err(Cause::NotAllowed);
        };
        let mut parties = call.parties();
        let party = parties.find(|party| party.leg.id == leg);
        let address = match party.map(|party| &party.end.sound) {
            Some(SoundKind::Desk { signed_in_from }) => Some(Where::Direct(*signed_in_from)),
            _ => {
                let place = self.places.get(device);
                place.map(|place| Where::Front(place.address))
            }
        };
        let address = address.ok_or(Cause::NotAllowed)?;
        let plan = plan(&self.site, ordinary, address, None)?;
        // Whoever was handed over to a sound check would hear a tone, and then the call would end.
        if plan.first == Step::Check {
            return Err(Cause::NotAllowed);
        }
        Ok(How::To(plan.first, plan.called))
    }

    fn hand_over(&mut self, now: Duration, asks: LegId, transfer: Transfer, out: &mut Vec<Output>) {
        let Transfer { call: n, leg, how } = transfer;
        let legs = (leg, asks);
        let Some(mut call) = self.take_out::<Call>(n) else {
            return;
        };
        call.is_about_to_be_handed_over();
        match how {
            How::To(first, ours) => {
                self.step(now, call, out, |call, office| {
                    call.goes_to(legs, (first, ours), office)
                });
            }
            How::ToMessages(other, extension) => {
                let first = Step::To(Target::Messages(extension));
                let after = self.step(now, call, out, |call, office| {
                    call.goes_to(legs, (first, None), office)
                });
                if asks != leg {
                    let result = match after {
                        After::Broken => Err(Cause::Broken),
                        After::GoesOn | After::Over => Ok(()),
                    };
                    let leg = asks;
                    out.push(Output::Signal(SignalOrder::TransferResult { leg, result }));
                }
                if let Some(other) = self.take_out::<Call>(other) {
                    self.step(now, other, out, |_, _| Err(Cause::HungUp));
                }
            }
            How::Joins(other, second) => {
                self.step_with(now, call, other, out, |call, other, office| {
                    call.joins(legs, (other, second), office)
                });
            }
            How::WaitsInPlace(other) => {
                self.step_with(now, call, other, out, |call, other, office| {
                    call.waits_in_place(legs, other, office)
                });
            }
        }
    }

    /// Two calls become one in this step. If it breaks, both are over.
    fn step_with(
        &mut self,
        now: Duration,
        call: Call,
        other: u64,
        out: &mut Vec<Output>,
        run: impl FnOnce(&mut Call, Call, &mut crate::leg::Office) -> crate::call::Outcome,
    ) {
        let Some(other) = self.take_out::<Call>(other) else {
            return;
        };
        let (record, gone) = (call.record, other.record);
        for known in self.legs.values_mut().filter(|it| it.call == gone.n) {
            known.call = record.n;
        }
        // What the server was told for the call that goes counts as told for the one that stays.
        // So it hears of no ringing twice, and of its end also if this step breaks.
        if let Some(mut told) = self.waking.remove(&gone.n) {
            self.waking.entry(record.n).or_default().append(&mut told);
        }
        let after = self.step(now, call, out, |call, office| run(call, other, office));
        if after == After::Broken {
            let entry: Option<Entry> = gone.ended(now, Cause::Broken);
            out.extend(entry.map(|entry| Output::Journal(Store::Calls, entry)));
        }
    }
}

fn how_with(call: &Call, leg: LegId, how: How) -> Transfer {
    Transfer {
        call: call.record.n,
        leg,
        how,
    }
}

/// They have two calls, and give one of them to the other. In the first one somebody has to be
/// there who can be left over.
fn to_the_other(call: &Call, leg: LegId, other: &Call, second: LegId) -> Result<Transfer, Cause> {
    let n = other.record.n;
    let how = match other.stage_for(second) {
        _ if !call.is_joined() => return Err(Cause::NotAllowed),
        Stage::Talks => How::Joins(n, second),
        Stage::Rings => How::WaitsInPlace(n),
        Stage::AtMessages(extension) => How::ToMessages(n, extension),
        Stage::Between => return Err(Cause::NotAllowed),
    };
    Ok(how_with(call, leg, how))
}
