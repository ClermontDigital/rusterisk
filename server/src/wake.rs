//! Calls to mobile phones, which have to be woken before they can ring.
//!
//! `docs/ARCHITECTURE.md` describes the whole of it. The dialplan says when such a call starts and
//! when its ringing ends. A phone that has been woken can ask which of the two is the case.

use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use tokio::{sync::mpsc, task::JoinSet, time::interval};
use tracing::error;

use crate::{
    ami::{EmergencyCall, WakeEvent},
    apply::Applier,
    complaints::Complaints,
    db::{Db, Sleeper},
    push::{Dead, Pusher},
    types::{CallId, ExtensionNumber},
};

/// Together at most two minutes, which is as long as a call ID may be kept.
const KEPT: Duration = Duration::from_secs(110);
const SWEEP_EVERY: Duration = Duration::from_secs(10);

/// More than an office can have ringing. Those that have ended are forgotten first, because the
/// phones that were woken for the others still ask about them. After that, the oldest are.
const MAX_CALLS: usize = 1_000;

/// Calls for which phones are being woken at the same time. That takes a second, or half a minute
/// at most when Apple or Google does not answer.
const MAX_WAKING: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallState {
    Ringing,
    Answered,
    Ended,
}

/// The calls of the last two minutes. They are kept nowhere else.
#[derive(Default)]
pub struct Calls(Mutex<HashMap<CallId, Call>>);

struct Call {
    extension: ExtensionNumber,
    started: Instant,
    state: CallState,
}

impl Call {
    fn is_old(&self, now: Instant) -> bool {
        now.duration_since(self.started) >= KEPT
    }
}

impl Calls {
    /// Whether this is a new call. The same ID again changes nothing.
    fn start(&self, id: CallId, extension: ExtensionNumber, now: Instant) -> bool {
        let mut calls = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        calls.retain(|_, call| !call.is_old(now));
        if calls.len() >= MAX_CALLS && !calls.contains_key(&id) {
            let first = calls
                .iter()
                .min_by_key(|(_, call)| (call.state == CallState::Ringing, call.started));
            if let Some(first) = first.map(|(id, _)| id.clone()) {
                calls.remove(&first);
            }
        }
        match calls.entry(id) {
            Entry::Occupied(_) => false,
            Entry::Vacant(place) => {
                place.insert(Call {
                    extension,
                    started: now,
                    state: CallState::Ringing,
                });
                true
            }
        }
    }

    /// Nothing happens if the call is not known: a caller who hangs up at once can end one that
    /// never started here.
    fn end(&self, id: &CallId, answered: bool) {
        let mut calls = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(call) = calls.get_mut(id)
            && call.state == CallState::Ringing
        {
            call.state = if answered {
                CallState::Answered
            } else {
                CallState::Ended
            };
        }
    }

    fn sweep(&self, now: Instant) {
        let mut calls = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        calls.retain(|_, call| !call.is_old(now));
    }

    /// `None` for a call that is not known, or is not for this extension.
    pub fn state(&self, id: &CallId, extension: &ExtensionNumber) -> Option<CallState> {
        self.state_at(id, extension, Instant::now())
    }

    fn state_at(
        &self,
        id: &CallId,
        extension: &ExtensionNumber,
        now: Instant,
    ) -> Option<CallState> {
        let calls = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        calls
            .get(id)
            .filter(|call| call.extension == *extension && !call.is_old(now))
            .map(|call| call.state)
    }
}

/// Keeps track of calls and wakes the phones they are for, until nothing more can come from
/// Asterisk.
pub async fn follow_calls(
    mut events: mpsc::Receiver<WakeEvent>,
    calls: Arc<Calls>,
    db: Db,
    applier: Applier,
    pusher: Arc<Pusher>,
) {
    let mut sweep = interval(SWEEP_EVERY);
    let mut complaints = Complaints::default();
    // All of these end when this ends.
    let mut waking = JoinSet::new();
    let checked = pusher.clone();
    waking.spawn(async move { checked.check().await });
    loop {
        tokio::select! {
            event = events.recv() => match event {
                None => return,
                Some(WakeEvent::Started { call, extension }) => {
                    let now = Instant::now();
                    if !calls.start(call.clone(), extension.clone(), now) {
                        continue;
                    }
                    if waking.len() >= MAX_WAKING {
                        complaints.add("phones were not woken: too many calls at once");
                        continue;
                    }
                    let wake = Wake {
                        call,
                        extension,
                        until: now + pusher.useful(),
                        calls: calls.clone(),
                        db: db.clone(),
                        applier: applier.clone(),
                        pusher: pusher.clone(),
                    };
                    waking.spawn(wake.everyone());
                }
                Some(WakeEvent::Ended { call, answered }) => calls.end(&call, answered),
            },
            Some(_) = waking.join_next() => {}
            _ = sweep.tick() => calls.sweep(Instant::now()),
        }
    }
}

/// One call for which phones have to be woken.
#[derive(Clone)]
struct Wake {
    call: CallId,
    extension: ExtensionNumber,
    until: Instant,
    calls: Arc<Calls>,
    db: Db,
    applier: Applier,
    pusher: Arc<Pusher>,
}

impl Wake {
    async fn everyone(self) {
        let sleepers = match self.db.sleepers(&self.extension).await {
            Ok(sleepers) => sleepers,
            Err(error) => {
                error!(%error, "phones were not woken");
                return;
            }
        };
        let mut pushes = JoinSet::new();
        for sleeper in sleepers {
            pushes.spawn(self.clone().one(sleeper));
        }
        pushes.join_all().await;
    }

    async fn one(self, sleeper: Sleeper) {
        let still_rings =
            || self.calls.state(&self.call, &self.extension) == Some(CallState::Ringing);
        let (device, target, until) = (&sleeper.device, &sleeper.target, self.until.into());
        let dead = self
            .pusher
            .wake(device, target, &self.call, until, still_rings)
            .await;
        let Some(Dead { since }) = dead else {
            return;
        };
        match self.db.forget_push_target(&sleeper, since).await {
            Ok(true) => self.applier.update_directory(),
            Ok(false) => {}
            Err(error) => {
                error!(%error, %device, "a push token that no longer works was not forgotten");
            }
        }
    }
}

/// Puts emergency calls in the audit record until nothing more can come from Asterisk.
pub async fn record_emergencies(mut calls: mpsc::Receiver<EmergencyCall>, db: Db) {
    while let Some(call) = calls.recv().await {
        let record = db.record_emergency_call(&call.number, call.device.as_ref(), call.connected());
        if let Err(error) = record.await {
            let EmergencyCall {
                number,
                device,
                result,
            } = call;
            // Then at least the log has it.
            error!(%error, number, ?device, result, "an emergency call is missing from the audit record");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u64) -> CallId {
        CallId::parse(&format!("00000000-0000-4000-8000-{n:012x}")).unwrap()
    }

    fn number(text: &str) -> ExtensionNumber {
        ExtensionNumber::parse(text).unwrap()
    }

    #[test]
    fn a_call_rings_until_it_ends() {
        let calls = Calls::default();
        let start = Instant::now();
        let state = |n, extension| calls.state_at(&id(n), &number(extension), start);
        assert!(calls.start(id(1), number("101"), start));
        assert_eq!(state(1, "101"), Some(CallState::Ringing));
        assert_eq!(state(1, "102"), None, "the call of someone else");
        assert_eq!(state(2, "101"), None);
        calls.end(&id(1), false);
        assert_eq!(state(1, "101"), Some(CallState::Ended));
        // The same event again does not make it ring again, nor for someone else.
        assert!(!calls.start(id(1), number("102"), start));
        assert_eq!(state(1, "101"), Some(CallState::Ended));
        assert_eq!(state(1, "102"), None);
        // Two calls of the same caller, and one that was over before it began.
        calls.start(id(2), number("101"), start);
        calls.end(&id(2), true);
        calls.end(&id(2), false);
        assert_eq!(state(2, "101"), Some(CallState::Answered));
        calls.end(&id(3), true);
        assert_eq!(state(3, "101"), None);
        assert!(calls.start(id(3), number("101"), start));
    }

    #[test]
    fn calls_are_forgotten_within_two_minutes() {
        assert!(KEPT + SWEEP_EVERY <= Duration::from_secs(120));
        let calls = Calls::default();
        let start = Instant::now();
        calls.start(id(1), number("101"), start);
        let later = start + KEPT;
        let just_before = later - Duration::from_millis(1);
        calls.sweep(just_before);
        assert!(
            calls
                .state_at(&id(1), &number("101"), just_before)
                .is_some()
        );
        assert!(calls.state_at(&id(1), &number("101"), later).is_none());
        calls.sweep(later);
        assert!(calls.0.lock().unwrap().is_empty());
    }

    /// Its phones may wake only now, and have to hear that it still rings.
    #[test]
    fn a_ringing_call_outlasts_those_that_have_ended() {
        let calls = Calls::default();
        let start = Instant::now();
        let after = |n| start + Duration::from_millis(n);
        let max = u64::try_from(MAX_CALLS).unwrap();
        for n in 0..max {
            calls.start(id(n), number("101"), after(n));
            if n > 0 {
                calls.end(&id(n), n % 2 == 0);
            }
        }
        for n in max..max + 10 {
            calls.start(id(n), number("101"), after(n));
        }
        assert_eq!(calls.0.lock().unwrap().len(), MAX_CALLS);
        for (n, expected) in [
            (0, Some(CallState::Ringing)),
            (1, None),
            (10, None),
            (11, Some(CallState::Ended)),
            (max + 9, Some(CallState::Ringing)),
        ] {
            assert_eq!(calls.state(&id(n), &number("101")), expected, "{n}");
        }
    }

    #[test]
    fn a_flood_of_calls_pushes_out_the_oldest() {
        let calls = Calls::default();
        let start = Instant::now();
        let many = u64::try_from(MAX_CALLS).unwrap() + 10;
        for n in 0..many {
            calls.start(id(n), number("101"), start + Duration::from_millis(n));
        }
        assert_eq!(calls.0.lock().unwrap().len(), MAX_CALLS);
        for (n, expected) in [(9, None), (10, Some(CallState::Ringing))] {
            assert_eq!(calls.state(&id(n), &number("101")), expected, "{n}");
        }
        assert_eq!(
            calls.state(&id(many - 1), &number("101")),
            Some(CallState::Ringing)
        );
    }
}
