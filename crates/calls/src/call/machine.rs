//! The engine itself at the other end of a call, because nobody has answered. It takes a message.
//!
//! Whoever keeps the messages is asked first, and only then the call is answered. Without a yes in
//! time the call ends as if there was nobody to ask. So a slow disk costs the caller a moment, and
//! nothing else.

use std::{mem, time::Duration};

use types::{
    Cause, ExtensionId, Lane, LegId, MessageOrder, Presence, Sdp, SignalOrder, SoundOrder, limits,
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
    /// Whose messages these are.
    pub extension: ExtensionId,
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
            extension,
            stage: Stage::Asks,
            until,
        });
        true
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
            Reply::Offer(sdp) => return self.takes(sdp, office),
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
        if self.is_reached {
            self.greets(office);
        }
        self.agree(office)
    }

    pub(super) fn greets(&mut self, office: &mut Office) {
        if self.stage() == Some(Stage::Reaches) {
            let leg = self.caller.leg.id;
            office.sound(SoundOrder::TakeMessage { leg });
            self.caller.has_heard_enough();
            // No greeting is as long as that.
            self.is_at(Stage::Greets, ROUND_TIME, office);
        }
    }

    /// The tone is over.
    pub fn played(&mut self, office: &mut Office) -> Outcome {
        if self.stage() == Some(Stage::Greets) {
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
            Stage::Reaches | Stage::Greets | Stage::Listens => Err(self.unanswered),
        })
    }
}
