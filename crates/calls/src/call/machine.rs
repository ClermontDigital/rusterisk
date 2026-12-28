//! The engine itself at the other end of a call, because nobody has answered. It takes a message.
//!
//! Whoever keeps the messages is asked first, and only then the call is answered. Without a yes in
//! time the call ends as if there was nobody to ask. So a slow disk costs the caller a moment, and
//! nothing else.
//!
//! The same end answers a phone that checks its sound. That one hears a tone for a few seconds and
//! nothing else, and nobody is asked and nothing is kept.

use std::{mem, time::Duration};

use types::{
    Cause, Clip, ExtensionId, Lane, LegId, MessageOrder, Presence, Sdp, SignalOrder, SoundOrder,
    limits,
};

use super::{Call, Outcome, Reply};
use crate::{
    leg::Office,
    round::{ROUND_TIME, THEIRS},
};

/// Ends a message. No other key does anything.
const END_KEY: u8 = b'#';

#[derive(Debug)]
pub struct Machine {
    /// Whose messages these are. `None`: it takes none, and only plays the tone of a sound check.
    pub extension: Option<ExtensionId>,
    stage: Stage,
    /// Then this stage is over.
    pub until: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Whether there is room for a message.
    Asks,
    /// Sound still makes a reply for a phone that has gone.
    Waits,
    /// Sound makes our answer.
    Answers,
    /// It is on its way to the caller. The network can lose it, and whoever does not have it yet
    /// would miss the tone.
    Reaches,
    /// The caller has it, and hears the greeting and the tone.
    Greets,
    /// The caller speaks.
    Listens,
}

impl Machine {
    /// Whoever calls is connected to it.
    pub fn has_answered(&self) -> bool {
        matches!(self.stage, Stage::Reaches | Stage::Greets | Stage::Listens)
    }

    /// The next thing that sound makes for whoever calls is for this one.
    pub fn waits_for_reply(&self) -> bool {
        matches!(self.stage, Stage::Waits | Stage::Answers)
    }

    /// Nobody hears it yet.
    pub fn waits_for_caller(&self) -> bool {
        self.stage == Stage::Reaches
    }
}

impl Call {
    /// Whoever calls would leave a message for this extension. `false`: nobody takes any.
    pub(super) fn asks_for_message(&mut self, extension: ExtensionId, office: &mut Office) -> bool {
        // A call for help never comes to this, and that may not even happen by mistake.
        if !office.takes_messages || self.lane() == Lane::Emergency {
            return false;
        }
        self.caller.leg.in_messages = true;
        office.message(MessageOrder::Begin {
            leg: self.caller.leg.id,
            record: self.record.id,
            extension,
            number: self.shown.number.clone(),
            device: self.caller.end.device().cloned(),
        });
        let until = office.now.saturating_add(limits::MESSAGES_REPLY_WITHIN);
        self.machine = Some(Machine {
            extension: Some(extension),
            stage: Stage::Asks,
            until,
        });
        true
    }

    /// Whoever calls wants to hear whether sound gets through. Nobody rings and nobody is asked: it
    /// is answered at once.
    pub(super) fn checks_sound(&mut self, office: &mut Office) -> Outcome {
        // That lane is for calls for help, and this is none. Whoever is there has no other place
        // left, and has one again when another call of theirs is over.
        if self.lane() == Lane::Emergency {
            return Err(Cause::Offline);
        }
        self.machine = Some(Machine {
            extension: None,
            stage: Stage::Asks,
            until: office.now.saturating_add(ROUND_TIME),
        });
        self.answers(office)
    }

    fn takes_message(&self) -> bool {
        let machine = self.machine.as_ref();
        machine.is_some_and(|machine| machine.extension.is_some())
    }

    /// How long what is played after the answer goes on. No greeting is as long as a round, and
    /// whoever checks the sound hears the tone for as long as a page waits for it.
    fn plays_for(&self) -> Duration {
        match self.takes_message() {
            true => ROUND_TIME,
            false => limits::SOUND_CHECK_WITHIN,
        }
    }

    fn is_at(&mut self, stage: Stage, time: Duration, office: &Office) {
        if let Some(machine) = &mut self.machine {
            (machine.stage, machine.until) = (stage, office.now.saturating_add(time));
        }
    }

    fn stage(&self) -> Option<Stage> {
        self.machine.as_ref().map(|machine| machine.stage)
    }

    /// Whoever keeps the messages has said whether there can be one.
    pub fn may_leave_message(&mut self, may: bool, office: &mut Office) -> Outcome {
        match (self.stage(), may) {
            (Some(Stage::Asks), true) => self.answers(office),
            (Some(Stage::Asks), false) => {
                self.caller.leg.in_messages = false;
                self.machine = None;
                self.go_on(office)
            }
            // The extension is gone, and with it what was said.
            (Some(_), false) => Err(self.unanswered),
            (Some(_), true) | (None, _) => Ok(()),
        }
    }

    fn answers(&mut self, office: &mut Office) -> Outcome {
        if self.has_answer {
            // Somebody has transferred the call to these messages.
            return self.reaches(office);
        }
        match mem::replace(&mut self.reply, Reply::Asked) {
            Reply::Offer(sdp) => {
                self.reply = Reply::NotAsked;
                return self.takes(sdp, office);
            }
            // Sound makes one after the other, and only the last one counts.
            Reply::Asked => self.is_at(Stage::Waits, ROUND_TIME, office),
            Reply::NotAsked | Reply::Early(_) => {
                self.ask_for_reply(None, office);
                self.is_at(Stage::Answers, ROUND_TIME, office);
            }
        }
        Ok(())
    }

    pub(super) fn has_reply(&mut self, sdp: Sdp, office: &mut Office) -> Outcome {
        // An offer is the same for whoever it was made, and an answer is not.
        match self.stage() == Some(Stage::Waits) && self.has_offered {
            true => self.answers(office),
            false => self.takes(sdp, office),
        }
    }

    fn takes(&mut self, sdp: Sdp, office: &mut Office) -> Outcome {
        let leg = self.caller.leg.id;
        office.signal(SignalOrder::Answer {
            leg,
            shown: None,
            sdp,
        });
        match self.has_offered {
            true => self.caller.has_agreed(THEIRS, None),
            false => self.caller.has_offer(THEIRS, None, office.now),
        }
        self.has_answer = true;
        self.record.stops_ringing(office.now);
        self.reaches(office)
    }

    fn reaches(&mut self, office: &mut Office) -> Outcome {
        // Signalling gives up much sooner if the answer never gets there.
        self.is_at(Stage::Reaches, ROUND_TIME, office);
        if self.hears_us {
            self.greets(office);
        }
        self.agree(office)
    }

    pub(super) fn greets(&mut self, office: &mut Office) {
        if self.stage() == Some(Stage::Reaches) {
            let leg = self.caller.leg.id;
            office.sound(match self.takes_message() {
                true => SoundOrder::TakeMessage { leg },
                // Until its time is over. A page hangs up as soon as it has sound, and somebody at
                // a desk phone when they have heard enough.
                false => SoundOrder::Play {
                    leg,
                    clips: vec![Clip::Check],
                    repeat: true,
                },
            });
            self.caller.has_heard_enough();
            self.is_at(Stage::Greets, self.plays_for(), office);
        }
    }

    /// The tone is over.
    pub fn played(&mut self, office: &mut Office) -> Outcome {
        if self.stage() == Some(Stage::Greets) && self.takes_message() {
            self.is_at(Stage::Listens, limits::LONGEST_MESSAGE, office);
        }
        Ok(())
    }

    pub fn digit(&self, digit: u8) -> Outcome {
        match self.stage() {
            Some(Stage::Listens) if digit == END_KEY => Err(self.unanswered),
            _ => Ok(()),
        }
    }

    /// Nothing comes from this phone any more. Whoever has left a message has said all of it. Any
    /// other one can be on hold, so the phone is asked. Of a line only the people can tell.
    pub fn is_quiet(&mut self, leg: LegId, office: &mut Office) -> Outcome {
        if self.stage() == Some(Stage::Listens) {
            return Err(self.unanswered);
        }
        let is_up = self.is_up(leg);
        let phone = self.party(leg).filter(|it| it.end.device().is_some());
        if is_up && phone.is_some() {
            office.signal(SignalOrder::Ask { leg });
        }
        Ok(())
    }

    /// A call does not go on for hours if there is nobody at one end of it. But if that may be
    /// emergency services, whoever hangs up is a person.
    pub fn asked(&mut self, leg: LegId, phone: Presence, office: &mut Office) -> Outcome {
        match phone {
            Presence::Gone if self.is_up(leg) && !self.may_be_help => {
                self.lost(leg, Cause::Broken, office)
            }
            _ => Ok(()),
        }
    }

    /// `None`: there is no machine in this call.
    pub(super) fn machine_due(&mut self, office: &mut Office) -> Option<Outcome> {
        let machine = self.machine.as_ref()?;
        if machine.until > office.now {
            return Some(Ok(()));
        }
        Some(match machine.stage {
            Stage::Asks => {
                let leg = self.caller.leg.id;
                office.message(MessageOrder::End { leg });
                self.may_leave_message(false, office)
            }
            // Sound has never said whether it can do this.
            Stage::Waits | Stage::Answers => Err(Cause::Broken),
            Stage::Reaches | Stage::Greets | Stage::Listens if self.takes_message() => {
                Err(self.unanswered)
            }
            // The time of a sound check is over, and that is how it ends.
            Stage::Reaches | Stage::Greets | Stage::Listens => Err(Cause::HungUp),
        })
    }
}
