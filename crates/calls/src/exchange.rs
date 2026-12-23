use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use link::{Entry, Event, Site, Store};
use types::{
    Cause, DeviceId, LegId, Now, Random, Rejection, SignalEvent, SignalOrder, SoundEvent,
    SoundOrder, Timestamp, limits,
};

use crate::{
    call::{Arrival, Call},
    leg::{Office, Place},
    plan::{EmergencyPlan, OrdinaryPlan, Plan, plan},
};

/// What is the same for every site. Tests make both shorter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// How long an extension rings.
    pub ring: Duration,
    pub longest_call: Duration,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ring: Duration::from_secs(30),
            longest_call: limits::LONGEST_CALL,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// The time that `next_due` gave has come.
    Due,
    Signal(SignalEvent),
    Sound(SoundEvent),
    /// A site that has passed `link::check`.
    Site(Arc<Site>),
    ServerHere(bool),
    /// Calls to emergency services from before a restart, so that calls back find their way.
    Attempts(Vec<(Timestamp, Entry)>),
    Drain(bool),
    /// The program is about to end. Every call ends now, also one to emergency services, because a
    /// phone that knows it can dial again at once. No new call begins.
    Stop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    Signal(SignalOrder),
    Sound(SoundOrder),
    Journal(Store, Entry),
    Tell(Event),
}

/// Every call is in `calls`, except while it takes a step. Then it is taken out with its timer, and
/// put back when the step is finished.
pub struct Exchange {
    settings: Settings,
    site: Arc<Site>,
    random: Box<dyn Random>,
    /// The phones that have signed in.
    places: BTreeMap<DeviceId, Place>,
    calls: BTreeMap<u64, Call>,
    /// Every leg that exists, and its call. While that takes a step, its legs stay here, so that
    /// they can be ended if the call is lost.
    legs: BTreeMap<LegId, u64>,
    /// One for each call: when, and which.
    timers: BTreeSet<(Duration, u64)>,
    has_stopped: bool,
    /// Numbers are not used again.
    last_call: u64,
    last_leg: u64,
}

impl Exchange {
    pub fn new(settings: Settings, site: Arc<Site>, random: Box<dyn Random>) -> Self {
        Self {
            settings,
            site,
            random,
            places: BTreeMap::new(),
            calls: BTreeMap::new(),
            legs: BTreeMap::new(),
            timers: BTreeSet::new(),
            has_stopped: false,
            last_call: 0,
            last_leg: 0,
        }
    }

    pub fn handle(&mut self, now: Now, input: Input, out: &mut Vec<Output>) {
        let now = now.since_start;
        match input {
            Input::Due => self.due(now, out),
            Input::Signal(event) => self.signal(now, event, out),
            Input::Sound(event) => self.sound(now, event, out),
            Input::Site(site) => self.change_site(site),
            Input::Stop => self.stop(now, out),
            // For later stages.
            Input::ServerHere(_) | Input::Attempts(_) | Input::Drain(_) => {}
        }
    }

    /// When to call `handle` with `Due`, counted from the start.
    pub fn next_due(&self) -> Option<Duration> {
        self.timers.first().map(|(until, _)| *until)
    }

    /// A timer is off the list before it runs, so it cannot run again and again.
    fn due(&mut self, now: Duration, out: &mut Vec<Output>) {
        while let Some(&(until, n)) = self.timers.first()
            && until <= now
        {
            self.timers.pop_first();
            if let Some(call) = self.take_out(n) {
                self.step(now, n, out, |office| call.due(office));
            }
        }
    }

    fn stop(&mut self, now: Duration, out: &mut Vec<Output>) {
        self.has_stopped = true;
        let calls: Vec<_> = self.calls.keys().copied().collect();
        for n in calls {
            if let Some(call) = self.take_out(n) {
                self.step(now, n, out, |office| call.finish(Cause::HungUp, office));
            }
        }
    }

    fn signal(&mut self, now: Duration, event: SignalEvent, out: &mut Vec<Output>) {
        match event {
            SignalEvent::Called {
                leg,
                from,
                address,
                dialled,
                sdp,
            } => {
                let arrival = Arrival {
                    leg,
                    from,
                    address,
                    dialled,
                    sdp,
                };
                self.called(now, arrival, out);
            }
            SignalEvent::Rings { leg, early } => {
                self.leg(now, leg, out, |call, office| call.rings(leg, early, office));
            }
            SignalEvent::Answered { leg, sdp } => {
                self.leg(now, leg, out, |call, office| {
                    call.answered(leg, sdp, office)
                });
            }
            SignalEvent::Refused { leg, why, .. } => {
                self.leg(now, leg, out, |call, office| call.refused(leg, why, office));
            }
            SignalEvent::Gone { leg, why } => {
                self.leg(now, leg, out, |call, office| call.gone(leg, why, office));
            }
            SignalEvent::Registered {
                device,
                contact,
                address,
            } => self.registered(device, Place { contact, address }),
            SignalEvent::Unregistered { device } => {
                self.places.remove(&device);
            }
            // For later stages. Until then a phone hears that it cannot have this, and its call
            // goes on.
            SignalEvent::Offered { leg, id, .. } if self.legs.contains_key(&leg) => {
                let why = Rejection::NotAcceptable;
                out.push(Output::Signal(SignalOrder::Reject { leg, id, why }));
            }
            SignalEvent::Transfer { leg, .. } if self.legs.contains_key(&leg) => {
                let result = Err(Cause::NotAllowed);
                out.push(Output::Signal(SignalOrder::TransferResult { leg, result }));
            }
            SignalEvent::Confirmed { .. }
            | SignalEvent::Offered { .. }
            | SignalEvent::Accepted { .. }
            | SignalEvent::Rejected { .. }
            | SignalEvent::Contact { .. }
            | SignalEvent::Trunk { .. }
            | SignalEvent::Transfer { .. } => {}
        }
    }

    fn sound(&mut self, now: Duration, event: SoundEvent, out: &mut Vec<Output>) {
        match event {
            SoundEvent::Ours { leg, id, sdp } => {
                self.leg(now, leg, out, |call, office| {
                    call.ours(leg, id, sdp, office)
                });
            }
            SoundEvent::Unusable { leg, .. } => {
                self.leg(now, leg, out, |call, office| {
                    call.lost(leg, Cause::NoCodec, office)
                });
            }
            SoundEvent::Failed { leg } => {
                self.leg(now, leg, out, |call, office| {
                    call.lost(leg, Cause::Broken, office)
                });
            }
            // For later stages.
            SoundEvent::Direction { .. }
            | SoundEvent::FirstSound { .. }
            | SoundEvent::Quiet { .. }
            | SoundEvent::Ready { .. }
            | SoundEvent::Played { .. }
            | SoundEvent::Digit { .. } => {}
        }
    }

    fn called(&mut self, now: Duration, arrival: Arrival, out: &mut Vec<Output>) {
        let leg = arrival.leg;
        if self.legs.contains_key(&leg) {
            tracing::error!(?leg, "a call came in with the ID of another one");
            return;
        }
        match plan(&self.site, &arrival.from, &arrival.dialled) {
            Plan::Emergency(plan) => self.emergency(arrival, &plan, out),
            _ if self.has_stopped => self.refuse(arrival, Cause::Full, out),
            Plan::Ordinary(plan) if self.legs.len() < limits::LEGS => {
                self.begin(now, arrival, plan, out);
            }
            Plan::Ordinary(_) => self.refuse(arrival, Cause::Full, out),
            Plan::Refuse(why) => self.refuse(arrival, why, out),
        }
    }

    /// There is no trunk yet that could take it. The phone hears that at once, so that it can try
    /// another way. This needs no phone that has signed in: that event may still be on its way,
    /// because emergency calls overtake everything else.
    fn emergency(&mut self, arrival: Arrival, plan: &EmergencyPlan, out: &mut Vec<Output>) {
        tracing::error!(
            number = plan.number.dialled(),
            "an emergency call was not connected, because there is no trunk"
        );
        out.push(Output::Signal(SignalOrder::End {
            leg: arrival.leg,
            why: Cause::NoTrunk,
        }));
        let entry = Entry::Emergency {
            by: arrival.from,
            address: arrival.address,
            dialled: arrival.dialled,
            trunk: None,
            connected: false,
        };
        out.push(Output::Journal(Store::Emergency, entry));
    }

    /// Without ever having a leg here.
    fn refuse(&mut self, arrival: Arrival, why: Cause, out: &mut Vec<Output>) {
        let n = self.new_call();
        let leg = arrival.leg;
        out.push(Output::Signal(SignalOrder::End { leg, why }));
        let began = Entry::Began {
            n,
            from: arrival.from.clone(),
            dialled: arrival.dialled.clone(),
        };
        let call = Entry::Call {
            n,
            from: arrival.from,
            dialled: arrival.dialled,
            answered_by: None,
            rang: 0,
            talked: 0,
            why,
        };
        for entry in [began, call] {
            out.push(Output::Journal(Store::Calls, entry));
        }
    }

    fn begin(
        &mut self,
        now: Duration,
        arrival: Arrival,
        plan: OrdinaryPlan,
        out: &mut Vec<Output>,
    ) {
        let n = self.new_call();
        self.legs.insert(arrival.leg, n);
        self.step(now, n, out, |office| Call::begin(n, arrival, plan, office));
    }

    fn new_call(&mut self) -> u64 {
        self.last_call += 1;
        self.last_call
    }

    fn registered(&mut self, device: DeviceId, place: Place) {
        // The site that this phone belongs to may still be on its way, so do not look it up. Twice
        // the limit is enough for all the phones of the old and of the new site.
        if self.places.len() < 2 * limits::DEVICES || self.places.contains_key(&device) {
            self.places.insert(device, place);
        } else {
            tracing::error!("more phones have signed in than there can be");
        }
    }

    fn change_site(&mut self, site: Arc<Site>) {
        let devices = site.extensions.iter().flat_map(|e| &e.devices);
        let devices: BTreeSet<_> = devices.map(|device| &device.id).collect();
        self.places.retain(|device, _| devices.contains(device));
        self.site = site;
    }

    /// Gives an event to the call that this leg belongs to. After `End` or `Gone` there is none:
    /// what still comes was on its way and means nothing any more.
    fn leg(
        &mut self,
        now: Duration,
        leg: LegId,
        out: &mut Vec<Output>,
        event: impl FnOnce(Call, &mut Office) -> Option<Call>,
    ) {
        let Some(&n) = self.legs.get(&leg) else {
            return;
        };
        if let Some(call) = self.take_out(n) {
            self.step(now, n, out, |office| event(call, office));
        }
    }

    fn take_out(&mut self, n: u64) -> Option<Call> {
        let call = self.calls.remove(&n)?;
        self.timers.remove(&(call.until, n));
        Some(call)
    }

    /// Runs one step of a call that is not in the table. What it wants to have done counts only
    /// when it has come to its end.
    fn step(
        &mut self,
        now: Duration,
        n: u64,
        out: &mut Vec<Output>,
        run: impl FnOnce(&mut Office) -> Option<Call>,
    ) {
        let mut done = Vec::new();
        let call = run(&mut Office {
            now,
            settings: &self.settings,
            site: &self.site,
            places: &self.places,
            random: &mut *self.random,
            room: limits::LEGS.saturating_sub(self.legs.len()),
            last_leg: &mut self.last_leg,
            out: &mut done,
        });
        self.legs.retain(|_, owner| *owner != n);
        if let Some(call) = call {
            self.legs.extend(call.legs().map(|leg| (leg.id, n)));
            self.timers.insert((call.until, n));
            self.calls.insert(n, call);
        }
        out.append(&mut done);
    }
}

#[cfg(test)]
mod tests;
