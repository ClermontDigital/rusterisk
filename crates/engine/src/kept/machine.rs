//! Whether this machine is a copy of the one that the engine has worked on.
//!
//! Two machines that sign in at a provider with the same name take each other's calls. So the disk
//! says for which machine it is right, and on any other one no line signs in until somebody has
//! said that it is no copy. A site from the server changes nothing about that: a copy gets one as
//! well. Calls to the outside go on, also those to emergency services.
//!
//! Whatever cannot be known leads to a sign-in, because then no call would come in. Only a disk that
//! had lines and does not say for which machine it is right counts as a copy. A disk that was used
//! while nobody knew which machine this is says so, and is right for the first machine that is
//! known: otherwise the repair that the warning asks for would take the incoming calls away.

use std::io;

use crate::files::{self, Files};

const FILE: &str = "machine";
const LONGEST: usize = 128;
/// What a machine says that has no ID in its firmware.
const NONE: &str = "none";
/// What the disk says while nobody knows which machine it is on.
const UNKNOWN: &str = "unknown";

/// The ID that a machine has in its firmware.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Id(Box<str>);

impl Id {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let is_good = (1..=LONGEST).contains(&text.len());
        let is_good = is_good && text.bytes().all(|byte| byte.is_ascii_graphic());
        is_good.then(|| Self(text.into()))
    }

    fn says_nothing(&self) -> bool {
        &*self.0 == NONE
    }

    fn is_unknown(&self) -> bool {
        &*self.0 == UNKNOWN
    }
}

/// What is known without the disk.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Machine {
    /// `None`: nobody knows which one this is.
    pub here: Option<Id>,
    /// Somebody has said of this one that the disk is right for it.
    pub confirmed: Option<Id>,
}

/// What the disk has besides, if it does not name a machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Past {
    /// It never had a site, or the one it has names no line. So nobody can be signed in with it.
    HadNoLine,
    /// It had one, or nobody can read what it had.
    MayHaveLines,
}

#[derive(Debug, Default)]
pub struct Whose {
    /// What has to be in the file.
    unsaved: Option<Id>,
    /// For the log, the status and a mail, if there are lines.
    pub warning: Option<&'static str>,
}

impl Whose {
    /// Whether lines may sign in from this machine.
    pub fn decide(&mut self, files: &impl Files, machine: &Machine, past: Past) -> bool {
        let Some(here) = &machine.here else {
            self.warning = Some(NOBODY_KNOWS);
            // A disk that names a machine goes on naming it.
            if matches!(read(files), Ok(None)) {
                self.unsaved = Some(Id(UNKNOWN.into()));
            }
            return true;
        };
        self.warning = here.says_nothing().then_some(HAS_NO_ID);
        let own = read(files);
        if matches!(&own, Ok(Some(own)) if own == here) {
            return true;
        }
        let is_new = matches!(own, Ok(None)) && past == Past::HadNoLine;
        let is_new = is_new || matches!(&own, Ok(Some(own)) if own.is_unknown());
        if machine.confirmed.as_ref() == Some(here) || is_new {
            self.unsaved = Some(here.clone());
            return true;
        }
        let is_a_copy = own.is_ok();
        self.warning = Some(if is_a_copy { IS_A_COPY } else { CANNOT_BE_READ });
        !is_a_copy
    }

    /// Never because a site has come.
    pub fn save(&mut self, files: &impl Files) -> io::Result<()> {
        if let Some(Id(id)) = &self.unsaved {
            files::replace(files, FILE, id.as_bytes())?;
            self.unsaved = None;
        }
        Ok(())
    }
}

/// `None`: there is no such file.
fn read(files: &impl Files) -> io::Result<Option<Id>> {
    let Some(text) = files::read(files, FILE, LONGEST)? else {
        return Ok(None);
    };
    let id = str::from_utf8(&text).ok().and_then(Id::parse);
    let id = id.ok_or_else(|| io::Error::other("no machine has this ID"))?;
    Ok(Some(id))
}

const IS_A_COPY: &str = "The disk of the engine is from another machine, so no line signs in \
     and none gets calls. If that one is off for good, set RUSTERISK_MACHINE to what is in \
     /run/rusterisk/machine.";
const NOBODY_KNOWS: &str = "This machine has no /run/rusterisk/machine. So a copy of it would not \
     be noticed, and both would sign in with the same lines. Repair the unit rusterisk-machine.";
const HAS_NO_ID: &str = "This machine has no ID in its firmware. So a copy of it is not noticed, \
     and both would sign in with the same lines. Never start both.";
const CANNOT_BE_READ: &str = "The engine cannot read for which machine its disk is right. So a copy \
     would not be noticed, and both would sign in with the same lines.";

#[cfg(test)]
mod tests {
    use types::Repeatable;

    use super::*;
    use crate::files::made_up::MadeUp;

    const ONE: &str = "4c4c4544-0042-3510-8052-b4c04f4e3132";
    const OTHER: &str = "4c4c4544-0042-3510-8052-b4c04f4e3133";

    fn id(text: &str) -> Option<Id> {
        Some(Id::parse(text).unwrap())
    }

    fn on(here: &str) -> Machine {
        Machine {
            here: id(here),
            confirmed: None,
        }
    }

    /// Whether lines may sign in, the warning, and what the disk says afterwards, also after a
    /// power cut.
    fn decide(
        files: &MadeUp,
        machine: &Machine,
        past: Past,
    ) -> (bool, Option<&'static str>, Option<Id>) {
        let mut whose = Whose::default();
        let may = whose.decide(files, machine, past);
        whose.save(files).unwrap();
        let files = files.power_cut(&mut Repeatable::new(1));
        (may, whose.warning, read(&files).ok().flatten())
    }

    fn with(own: &str) -> MadeUp {
        let files = MadeUp::default();
        files::replace(&files, FILE, own.as_bytes()).unwrap();
        files
    }

    #[test]
    fn a_disk_is_right_for_the_machine_that_it_was_new_on() {
        use Past::{HadNoLine, MayHaveLines};
        let files = MadeUp::default();
        assert_eq!(decide(&files, &on(ONE), HadNoLine), (true, None, id(ONE)));
        // From then on, what else it has does not matter.
        for past in [HadNoLine, MayHaveLines] {
            assert_eq!(decide(&files, &on(ONE), past), (true, None, id(ONE)));
            let copy = (false, Some(IS_A_COPY), id(ONE));
            assert_eq!(decide(&files, &on(OTHER), past), copy);
        }
        // An engine that did not know of this has had lines on it.
        let files = MadeUp::default();
        let copy = (false, Some(IS_A_COPY), None);
        assert_eq!(decide(&files, &on(ONE), MayHaveLines), copy);
    }

    #[test]
    fn somebody_can_say_that_it_is_no_copy() {
        let confirmed = |here, confirmed| Machine {
            here: id(here),
            confirmed: id(confirmed),
        };
        let past = Past::MayHaveLines;
        for files in [MadeUp::default(), with(ONE), with("a b")] {
            let wrong = decide(&files, &confirmed(OTHER, ONE), past);
            assert_ne!(wrong.2, id(OTHER));
            let right = (true, None, id(OTHER));
            assert_eq!(decide(&files, &confirmed(OTHER, OTHER), past), right);
            // It is not needed any more, and says nothing about the next copy.
            assert_eq!(decide(&files, &on(OTHER), past), right);
            let copy = (false, Some(IS_A_COPY), id(OTHER));
            assert_eq!(decide(&files, &confirmed(ONE, OTHER), past), copy);
        }
    }

    #[test]
    fn what_nobody_knows_keeps_no_line_from_signing_in() {
        let past = Past::MayHaveLines;
        let nowhere = Machine::default();
        for own in [ONE, NONE] {
            let expected = (true, Some(NOBODY_KNOWS), id(own));
            assert_eq!(decide(&with(own), &nowhere, past), expected);
        }
        let expected = (true, Some(HAS_NO_ID), id(NONE));
        assert_eq!(decide(&with(NONE), &on(NONE), past), expected);
        // Then somebody has put the disk into another machine.
        for (own, here) in [(ONE, NONE), (NONE, ONE)] {
            let expected = (false, Some(IS_A_COPY), id(own));
            assert_eq!(decide(&with(own), &on(here), past), expected);
        }
        let expected = (true, Some(CANNOT_BE_READ), None);
        for own in ["", "a b", "\u{e4}", &"x".repeat(LONGEST + 1)] {
            assert_eq!(decide(&with(own), &on(ONE), past), expected);
        }
    }

    /// The unit that names the machine did not work when the office got its lines. Somebody
    /// repairs it, as the warning says, and the lines go on.
    #[test]
    fn a_disk_of_a_machine_that_nobody_knew_is_right_for_the_first_one_that_is_known() {
        let past = Past::MayHaveLines;
        let (files, nowhere) = (MadeUp::default(), Machine::default());
        let unknown = (true, Some(NOBODY_KNOWS), id(UNKNOWN));
        assert_eq!(decide(&files, &nowhere, past), unknown);
        assert_eq!(decide(&files, &nowhere, past), unknown);
        assert_eq!(decide(&files, &on(ONE), past), (true, None, id(ONE)));
        // From then on it is like every other disk.
        let copy = (false, Some(IS_A_COPY), id(ONE));
        assert_eq!(decide(&files, &on(OTHER), past), copy);
        assert_eq!(decide(&files, &nowhere, past).2, id(ONE));
    }

    #[test]
    fn an_id_is_one_word() {
        assert_eq!(Id::parse(" abc\n"), id("abc"));
        assert!(Id::parse(&"x".repeat(LONGEST)).is_some());
        for wrong in ["", " \n", "a b", "a\u{7f}", "\u{e4}"] {
            assert_eq!(Id::parse(wrong), None);
        }
    }

    #[test]
    fn each_warning_fits_into_the_status() {
        for warning in [IS_A_COPY, NOBODY_KNOWS, HAS_NO_ID, CANNOT_BE_READ] {
            let length = warning.chars().count();
            assert!(length <= crate::link::WARNING_CHARACTERS, "{length}");
        }
    }
}
