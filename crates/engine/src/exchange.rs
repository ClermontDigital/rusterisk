//! The thread that decides about calls.

use std::{
    sync::mpsc::{self, SyncSender, TrySendError},
    time::Duration,
};

use calls::{Exchange, Input, Output};
use tracing::{error, info};
use types::{Lane, Now, SignalEvent, SignalOrder, SoundEvent, SoundOrder};

use crate::{
    complaints::Complaints,
    queue::{Receiver, Sender},
    world::Clock,
};

/// `calls::Exchange`, or what stands in for it in tests.
pub trait Rules: Send + 'static {
    fn handle(&mut self, now: Now, input: Input, out: &mut Vec<Output>);
    fn next_due(&self) -> Option<Duration>;
}

impl Rules for Exchange {
    fn handle(&mut self, now: Now, input: Input, out: &mut Vec<Output>) {
        Exchange::handle(self, now, input, out);
    }

    fn next_due(&self) -> Option<Duration> {
        Exchange::next_due(self)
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
    fn wait(&self, most: Option<Duration>) {
        // After an error there is something to do as well: a timer is due, or nobody can ring any
        // more and the queues are over.
        let _ = match most {
            Some(most) => self.0.recv_timeout(most).is_ok(),
            None => self.0.recv().is_ok(),
        };
    }
}

pub struct ExchangeThread<R> {
    pub rules: R,
    pub clock: Clock,
    pub rung: Rung,
    pub signals: Receiver<SignalEvent>,
    pub sounds: Receiver<SoundEvent>,
    pub to_network: Sender<SignalOrder>,
    pub to_sound: Sender<SoundOrder>,
}

impl<R: Rules> ExchangeThread<R> {
    /// Ends when the network or the sound has ended.
    pub fn run(mut self) {
        let mut out = Vec::new();
        let mut lost = Complaints::default();
        let mut sound_first = false;
        while !self.signals.is_over() && !self.sounds.is_over() {
            let due = self.rules.next_due();
            let is_due = due.is_some_and(|due| self.clock.until(due).is_zero());
            if is_due {
                self.rules.handle(self.clock.now(), Input::Due, &mut out);
            }
            // Always one message as well, so that a timer that stays due cannot hold them up.
            let input = self.next_input(sound_first);
            sound_first = !sound_first;
            let is_idle = input.is_none() && !is_due;
            if let Some(input) = input {
                self.rules.handle(self.clock.now(), input, &mut out);
            }
            for output in out.drain(..) {
                self.carry_out(output, &mut lost);
            }
            if is_idle {
                self.rung.wait(due.map(|due| self.clock.until(due)));
            }
        }
    }

    /// Both queues take turns, so that neither can hold up the other.
    fn next_input(&self, sound_first: bool) -> Option<Input> {
        let signal = |lane| self.signals.take(lane).map(Input::Signal);
        let sound = |lane| self.sounds.take(lane).map(Input::Sound);
        [Lane::Emergency, Lane::Ordinary]
            .into_iter()
            .find_map(|lane| {
                if sound_first {
                    sound(lane).or_else(|| signal(lane))
                } else {
                    signal(lane).or_else(|| sound(lane))
                }
            })
    }

    fn carry_out(&self, output: Output, lost: &mut Complaints) {
        let sent = match output {
            Output::Signal(order) => self.to_network.send(order),
            Output::Sound(order) => self.to_sound.send(order),
            Output::Journal(store, entry) => {
                info!(?store, ?entry, "for the journal");
                Ok(())
            }
            Output::Tell(event) => {
                info!(?event, "for the server");
                Ok(())
            }
        };
        if sent.is_err()
            && let Some(unsaid) = lost.add(self.clock.now().since_start)
        {
            error!(
                unsaid,
                "an order of the exchange did not fit into a queue and is lost"
            );
        }
    }
}
