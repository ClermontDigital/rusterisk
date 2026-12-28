//! What is in a mail. Plain text only, and nothing in it that a caller could have chosen.

use std::{
    fmt,
    net::IpAddr,
    time::{Duration, SystemTime},
};

use ::types::TrunkState;
use jiff::tz::TimeZone;

use crate::{
    certificates::{Front, Refusal, Trouble},
    config::Config,
    db::{
        Action, Changed, Emergency, EndsCalls, Field, Message, NoRoute, NobodyRings, Removed,
        Spent, What, Whose,
    },
    engine::{InUse, LinkTrouble, SetAside, Sign},
    shut::{NO_FOLDER, Waits},
    time::{local_date, local_day, local_minute},
    types::{AccountName, DisplayName, ExtensionNumber, LinkKey, MailAddress},
    warnings::{Down, Warning},
};

/// So many extensions are named in a mail about desk phones.
const NAMED: usize = 20;

/// The scripts for updates keep the data from before one for a week.
const WAY_BACK: Duration = Duration::from_secs(7 * 24 * 60 * 60);

pub struct Letter {
    pub subject: String,
    pub text: String,
    pub recording: Option<Recording>,
}

/// A file in a mail.
pub struct Recording {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// Whose voicemail it is about, such as `Reception (101)`.
#[derive(Clone, Copy)]
pub struct Person<'a> {
    pub name: &'a DisplayName,
    pub number: &'a ExtensionNumber,
}

impl fmt::Display for Person<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.name, self.number)
    }
}

/// Knows what is the same in every mail.
pub struct Writer {
    /// Where the web pages are.
    pub url: String,
    pub zone: TimeZone,
}

impl Writer {
    /// A new message, with the recording if there is one here.
    pub fn message(
        &self,
        person: Person<'_>,
        message: &Message,
        link: Option<&LinkKey>,
        recording: Option<Vec<u8>>,
    ) -> Letter {
        let mut text = format!(
            "Left: {}\nLength: {}:{:02}\n",
            local_minute(message.left_at, &self.zone),
            message.seconds / 60,
            message.seconds % 60,
        );
        if let Some(key) = link {
            let link = self.link("key", key);
            text += &format!("Listen: {link}\nThe link works for 7 days for anyone who has it.\n");
        }
        let day = local_day(message.left_at, &self.zone);
        Letter {
            subject: format!("Voicemail for {person} from {}", caller(message)),
            text,
            recording: recording.map(|bytes| Recording {
                name: format!("voicemail-{}-{day}.wav", person.number),
                bytes,
            }),
        }
    }

    /// In the place of many mails.
    pub fn many(&self, person: Person<'_>, count: usize) -> Letter {
        Letter {
            subject: format!("{count} more voicemail messages for {person}"),
            text: format!(
                "There are {count} more voicemail messages for {person}. So many came in a short \
                 time that there is no mail about each of them.\n\nListen to them in the app.\n"
            ),
            recording: None,
        }
    }

    /// To an address that nobody has confirmed yet, so it says as little as possible.
    pub fn confirm(&self, person: Person<'_>, key: &LinkKey) -> Letter {
        let link = self.link("confirm", key);
        Letter {
            subject: format!("Confirm this address for voicemail of {person}"),
            text: format!(
                "Mail about voicemail messages for {person} is to come to this address. If that \
                 is right, open this link and confirm it:\n\n{link}\n\nThe link works for 7 days. \
                 If it is not right, do nothing, and no other mail will come.\n"
            ),
            recording: None,
        }
    }

    pub fn test(&self, person: Person<'_>) -> Letter {
        Letter {
            subject: format!("Test mail for voicemail of {person}"),
            text: format!("Mail about voicemail messages for {person} comes to this address.\n"),
            recording: None,
        }
    }

    /// The key is behind the `#`, so browsers do not send it to any server.
    fn link(&self, what: &str, key: &LinkKey) -> String {
        format!("{}/voicemail#{what}={}", self.url, key.expose())
    }
}

/// To the person whose messages another system can fetch from now on, in case nobody has told
/// them.
pub fn heard_elsewhere(person: Person<'_>, system: &DisplayName) -> Letter {
    Letter {
        subject: format!("Voicemail for {person} can now be heard in {system}"),
        text: format!(
            "Voicemail messages for {person} can now be listened to in {system} as well, because \
             the settings were changed. If you did not expect that, ask whoever looks after your \
             phones.\n"
        ),
        recording: None,
    }
}

/// To the address from before, in case someone else has changed it.
pub fn moved(person: Person<'_>) -> Letter {
    Letter {
        subject: format!("No more mail about voicemail for {person}"),
        text: format!(
            "Mail about voicemail messages for {person} no longer comes to this address, because \
             the settings were changed. If you did not expect that, ask whoever looks after your \
             phones.\n"
        ),
        recording: None,
    }
}

fn one_a_line(removed: &[Removed]) -> String {
    let line = |phone: &Removed| match &phone.extension {
        Some(number) => format!("- {} of extension {number}\n", phone.device),
        None => format!("- {}\n", phone.device),
    };
    removed.iter().map(line).collect()
}

/// Whoever looks after the site, and what a mail to them needs.
#[derive(Debug, Clone)]
pub struct Caretaker {
    pub address: MailAddress,
    /// Where the web pages are, if there are any.
    pub url: Option<String>,
    pub zone: TimeZone,
}

impl Caretaker {
    /// `None` if nobody is to hear about anything.
    pub fn of(config: &Config) -> Option<Self> {
        Some(Self {
            address: config.mail.warnings.clone()?,
            url: config.url.as_ref().map(ToString::to_string),
            zone: config.voicemail.zone.clone(),
        })
    }

    /// The call engine does not use the newest site. These phones were removed and are signed in.
    pub fn site_set_aside(&self, aside: SetAside, removed: &[Removed]) -> Letter {
        let since = local_minute(aside.since, &self.zone);
        let (subject, now) = match aside.in_use {
            InUse::Previous => (
                "The last change to the phones does not work",
                "it uses what was set before. This does not stop phones or calls, but a phone \
                 that was added last does not work, and one that was removed last may work again.",
            ),
            // Which of the desk phones work, the engine does not say.
            InUse::EmergencyOnly => (
                "Phones may not work",
                "it works with only a part of what was set before. Nobody can make or take calls \
                 in the app or in a browser. Desk phones may work, but one that was added or \
                 changed last may not. In an emergency, call from a mobile phone.",
            ),
        };
        let (why, next) = match (aside.again_at, aside.in_use) {
            (Some(_), _) => (
                "The call engine keeps going back to an older configuration. It was given the \
                 newest one more than once, and came back without it each time. Its disk may be \
                 full or broken.",
                "Rusterisk tries again by itself, at most once an hour.",
            ),
            (None, InUse::Previous) => (
                "Rusterisk has failed with the last change at every start.",
                "It stays like this until someone changes something or tries it again.",
            ),
            // The engine tries again by itself only if it has kept a site.
            (None, InUse::EmergencyOnly) => (
                "Rusterisk has failed with the phones and settings of this site at every start.",
                "It can stay like this until someone changes something or tries again.",
            ),
        };
        let mut text = format!("{why} Since {since} {now}\n\n{next}\n");
        if !removed.is_empty() {
            text += "\nThese phones were removed and are signed in again:\n";
            text += &one_a_line(removed);
        }
        if let Some(url) = &self.url {
            text += &format!("\nTo change something or to try again now: {url}\n");
        }
        Letter {
            subject: subject.into(),
            text,
            recording: None,
        }
    }

    /// The first of them has signed in after the mail about the site.
    pub fn phones_back(&self, removed: &[Removed]) -> Letter {
        let mut text = format!(
            "The call engine does not use the last change, so phones that were removed since then \
             can sign in. These have done so:\n{}\n\
             They can call until the engine takes a change again.\n",
            one_a_line(removed)
        );
        if let Some(url) = &self.url {
            text += &format!("\nTo change something or to try again now: {url}\n");
        }
        Letter {
            subject: "A removed phone works again".into(),
            text,
            recording: None,
        }
    }

    /// What only somebody on the machine can repair.
    pub fn warning(&self, warning: &Warning) -> Letter {
        let (subject, mut text) = match warning {
            Warning::Engine { since, trouble } => {
                return self.engine(*since, trouble.as_ref());
            }
            Warning::EngineComesAndGoes => (
                "The call engine keeps going away, and calls may be cut off",
                "The server has lost the call engine three times within an hour. If the engine \
                 starts anew each time, all calls end each time, also those to emergency services. \
                 In an emergency, call from a mobile phone.\n\n\
                 Somebody on the machine has to find out why. Its log is the first place to \
                 look. No new mail does not mean that it is over: the engine can be gone by \
                 now. It is over once the engine has been there for an hour without a break.\n\n"
                    .into(),
            ),
            Warning::Certificate(front, trouble) => return self.certificate(*front, trouble),
            Warning::Trial { since, .. } => (
                "An update is still on trial",
                format!(
                    "An update of the server is being tried since {}. Until that is over, nobody \
                     can change anything on the web pages or in the app. This does not stop phones \
                     or calls.\n\n\
                     Somebody on the machine has to end it: keep the new release if it works, or \
                     go back to the one before. The way back goes on {}, because the copy of the \
                     data that it needs is deleted then.\n\n",
                    local_minute(*since, &self.zone),
                    local_date(*since + WAY_BACK, &self.zone),
                ),
            ),
            Warning::NoFolder => (
                "Nobody can change anything, because a folder is missing",
                format!(
                    "{NO_FOLDER}\n\n\
                     Until it is there, nobody can change anything on the web pages or in the app. \
                     This does not stop phones or calls.\n\n"
                ),
            ),
            Warning::Waits(waits) => (
                match waits {
                    Waits::NoMachine => "The ID of this machine could not be read",
                    Waits::OtherMachine | Waits::OlderCopy => {
                        "The server waits, because its data may be an older copy"
                    }
                },
                format!(
                    "{}\n\n\
                     Until then nobody can change anything, and nobody can call with the app or in \
                     a browser. All other mails wait as well. This does not stop desk phones, also \
                     not those that were removed after the copy was made.\n\n{}",
                    waits.text(),
                    match waits {
                        Waits::NoMachine => "",
                        Waits::OtherMachine | Waits::OlderCopy => {
                            "Somebody on the machine runs the command \"rusterisk-server restored\" \
                             in the container of the server, with the name of an account. It asks \
                             which desk phones and mail addresses are gone.\n\n"
                        }
                    }
                ),
            ),
            Warning::Disk(free) => (
                "The disk with the server's data is nearly full",
                format!(
                    "Only {free} % of the disk with the server's data is free. When it is full, \
                     nobody can change anything, and calls are not recorded. This does not stop \
                     phones or calls.\n\n\
                     Make some room on it, or make it larger.\n\n"
                ),
            ),
            Warning::LinePassword(lines) => {
                let names: Vec<_> = lines.iter().map(DisplayName::as_str).collect();
                (
                    "The password of a phone line has to be entered again",
                    format!(
                        "The server cannot read any more what these phone lines sign in with: {}. \
                         The file \"totp-key\" in the folder with the server's data is not the one \
                         that it was saved with.\n\n\
                         The call engine goes on with the password that it has, as long as it has \
                         one. If it loses that, nobody can call on these lines any more, and calls \
                         to emergency services may not get through. In an emergency, call from a \
                         mobile phone.\n\n\
                         Put the file back from a backup, or enter the password on the page of each \
                         line. It is in the letter of the provider.\n\n",
                        names.join(", ")
                    ),
                )
            }
            Warning::CallbackWithoutPhone(lines) => {
                let line =
                    |it: &NobodyRings| format!("- {}: extension {}\n", it.name, it.extension);
                let lines: String = lines.iter().map(line).collect();
                (
                    "The extension for calls back from emergency services has no phone",
                    format!(
                        "On these phone lines, the extension that is to be rung when emergency \
                         services call back has no phone:\n\n{lines}\n\
                         If they do, only the phone that has called them can ring, and whatever \
                         calls to the number of the line lead to.\n\n\
                         Its last phone was removed, or it never had one. Add a phone to it, or \
                         choose another extension on the page \"Calls to 000\".\n\n"
                    ),
                )
            }
            Warning::LineDown(lines) => self.lines_down(lines),
            Warning::LineHeldBack(lines) => (
                "Calls to your phone numbers may not get here",
                format!(
                    "These phone lines do not sign in at their provider, because this machine may \
                     be a copy of the one that does: {}. So nobody can call in on them here. Calls \
                     to the outside go on, also those to emergency services, but emergency \
                     services cannot call back.\n\n\
                     Once the other machine is off for good, somebody on this one sets \
                     RUSTERISK_MACHINE, and makes the call engine anew. The guide says how. Never do \
                     that while the other one still runs, because then each takes the calls of the \
                     other.\n\n",
                    names(lines)
                ),
            ),
            Warning::LineElsewhere(lines) => (
                "Somebody else is signed in on a phone line",
                format!(
                    "The provider says that somebody else is signed in with the name of these phone \
                     lines: {}. Calls to their numbers ring there too, or only there.\n\n\
                     That can be the phone system from before, or a phone with the same name and \
                     password. Switch it off. If you know of none, somebody else may have the \
                     password: ask the provider for a new one, and enter it on the page of the \
                     line.\n\n",
                    names(lines)
                ),
            ),
            Warning::LineUnlisted(lines) => {
                let line = |(name, addresses): &(DisplayName, Vec<IpAddr>)| {
                    let addresses: Vec<_> = addresses.iter().map(IpAddr::to_string).collect();
                    format!("- {name}: {}\n", addresses.join(", "))
                };
                let lines: String = lines.iter().map(line).collect();
                (
                    "A phone provider uses addresses that are not on your list",
                    format!(
                        "These phone lines have to do with addresses that are not among the \
                         networks of their provider:\n\n{lines}\n\
                         Calls from there do not get in, and calls with their sound there end. \
                         Compare them with the letter of your provider, or ask there. Only if the \
                         provider says that they are its own, add them on the page of the line. \
                         Never add one only because it is in this mail.\n\n"
                    ),
                )
            }
            Warning::Spent(spent) => return self.spent(spent),
        };
        text += "This mail comes once a day until then.\n";
        Letter {
            subject: subject.into(),
            text,
            recording: None,
        }
    }

    fn lines_down(&self, lines: &[Down]) -> (&'static str, String) {
        let line = |down: &Down| {
            let what = match down.state {
                TrunkState::Ready => "it works",
                TrunkState::SignInFailed => "the provider does not let it sign in",
                TrunkState::NoReply => "the provider does not answer",
                TrunkState::NoAddress => "the name of the provider's server leads nowhere",
            };
            let since = local_minute(down.since, &self.zone);
            let why = down.why.as_ref();
            let why = why.map_or_else(String::new, |why| format!(". {why}"));
            format!("- {}: {what}, since {since}{why}\n", down.line)
        };
        let lines: String = lines.iter().map(line).collect();
        (
            "A phone line does not work",
            format!(
                "Something is wrong with these phone lines:\n\n{lines}\n\
                 Until it is repaired, calls to their numbers do not get here, and calls to the \
                 outside may fail, also those to emergency services. In an emergency, call from a \
                 mobile phone.\n\n\
                 If nobody has changed the line, and the internet works here, ask the provider. The \
                 page \"Lines\" says when it works again.\n\n"
            ),
        )
    }

    /// Minutes for calls to the outside that are used up.
    fn spent(&self, spent: &[Spent]) -> Letter {
        let line = |Spent { whose, percent, at }: &Spent| {
            let whose = match whose {
                Whose::Site => "All calls to the outside together".into(),
                Whose::Overseas => "All calls overseas together".into(),
                Whose::Line(name) => format!("The phone line {name}"),
                Whose::Extension(number) => format!("Extension {number}"),
                Whose::Diversion(number) => {
                    format!("Calls to {number} that are passed on to the outside")
                }
            };
            let at = local_minute(*at, &self.zone);
            format!("- {whose}: {percent} percent, on {at}\n")
        };
        let lines: String = spent.iter().map(line).collect();
        let is_over = spent.iter().any(|spent| spent.percent >= 100);
        let subject = if is_over {
            "Minutes for calls to the outside are used up"
        } else {
            "Most of the minutes for calls to the outside are used up"
        };
        let mut text = format!(
            "So much of the minutes for calls to the outside was used up within 24 hours:\n\n{lines}\n\
             What has reached 100 percent makes no new calls to the outside, until enough of its \
             calls are older than 24 hours. Calls that were up went on. Calls to emergency services \
             are not limited by this.\n\n\
             If nobody here calls that much, somebody else may be calling at your cost. Then look \
             for phones that you do not know, and remove them. If it is right, you can allow more \
             minutes on the page \"Lines\", or on that of the extension.\n"
        );
        if let Some(url) = &self.url {
            text += &format!("\nThe pages: {url}\n");
        }
        Letter {
            subject: subject.into(),
            text,
            recording: None,
        }
    }

    fn engine(&self, since: SystemTime, trouble: Option<&LinkTrouble>) -> Letter {
        let since = local_minute(since, &self.zone);
        let sign = trouble.map(|trouble| (trouble.sign(), &trouble.reason));
        let (subject, mut text) = match sign {
            None | Some((Sign::Nothing, _)) => (
                "Phones may not work, because the call engine is gone",
                format!(
                    "The server does not reach the call engine. The trouble began on {since}. If \
                     the engine does not run, nobody can make or take calls, also not to emergency \
                     services. In an emergency, call from a mobile phone.\n\n\
                     Somebody on the machine has to look whether it runs, and what its log says. \
                     If it was just being replaced, the script has printed the command that has \
                     to be typed after a stop.\n\n"
                ),
            ),
            Some((Sign::Unsure, reason)) => (
                "Phones may work or not. Try a call",
                format!(
                    "{reason} The trouble began on {since}.\n\n\
                     The server cannot know whether phones work. Try a call from one desk phone to \
                     another. If that does not work, nobody can call emergency services either. In \
                     an emergency, call from a mobile phone.\n\n\
                     Somebody on the machine has to repair that.\n\n"
                ),
            ),
            Some((Sign::Runs, reason)) => (
                "The call engine and the server do not work together",
                format!(
                    "{reason} The trouble began on {since}.\n\n\
                     This alone does not stop desk phones or calls. To be sure, try a call. No \
                     change reaches the engine, so a phone that was removed may still work, and an \
                     app may not be woken for a call.\n\n\
                     Somebody on the machine has to repair that.\n\n"
                ),
            ),
        };
        text += "This mail comes once a day until that is over. One more says that the engine is \
                 back, once the server has worked with it for ten minutes without a break. After \
                 several mails within a day, that one can come up to six hours late, and if the \
                 engine goes again before it, there is no new mail.\n";
        if let Some(url) = &self.url {
            text += &format!("\nHow it is now: {url}\n");
        }
        Letter {
            subject: subject.into(),
            text,
            recording: None,
        }
    }

    fn certificate(&self, front: Front, trouble: &Trouble) -> Letter {
        let name = front.name();
        let no_pages = "nobody can open the pages. Nobody can make or take calls in the app or in \
                        a browser, also not to emergency services. This does not stop desk phones.";
        let (what, without, after) = match front {
            Front::Web => ("the web pages", no_pages, no_pages),
            Front::Phones => (
                "desk phones over the internet",
                "no desk phone can connect over the internet. Those outside cannot call anybody \
                 then, not even emergency services. In an emergency, call from a mobile phone.",
                "a desk phone that checks it cannot connect over the internet. It cannot call \
                 anybody then, not even emergency services.",
            ),
        };
        let (subject, mut text) = match trouble {
            Trouble::Missing => (
                format!("There is no certificate for {what}"),
                format!(
                    "The program in the container \"{name}\" has no certificate that it can use. \
                     Until it has one, {without}\n\n\
                     Somebody on the machine has to put one into the folder tls/{name}. If there \
                     is one, the log of that container says what is wrong with it.\n\n"
                ),
            ),
            Trouble::Refused => (
                format!("The newest certificate for {what} is refused"),
                format!(
                    "The program in the container \"{name}\" refuses the newest certificate for \
                     {what}, and its log says why. If the one before is still good, that one stays \
                     in use. When it ends, {after}\n\n\
                     Somebody on the machine has to put a good one into the folder tls/{name}.\n\n"
                ),
            ),
            Trouble::Ends(at) => {
                let is_over = *at <= SystemTime::now();
                let (ends, then) = if is_over {
                    ("has ended", "It has ended on")
                } else {
                    ("ends soon", "It ends on")
                };
                let at = local_minute(*at, &self.zone);
                (
                    format!("The certificate for {what} {ends}"),
                    format!(
                        "{then} {at}. After that, {after}\n\n\
                         Somebody on the machine has to put a new one into the folder \
                         tls/{name}.\n\n"
                    ),
                )
            }
            Trouble::RefusedByPhones { why, gone } => {
                return refused_by_phones(why, gone);
            }
        };
        text += "This mail comes once a day until then.\n";
        Letter {
            subject,
            text,
            recording: None,
        }
    }

    /// For whoever got the mail that it was gone.
    pub fn engine_is_back(&self, began: SystemTime, back: SystemTime) -> Letter {
        Letter {
            subject: "The call engine is back".into(),
            text: format!(
                "The server reaches the call engine again since {}. The trouble began on {}.\n\n\
                 To be sure, let two phones call each other.\n",
                local_minute(back, &self.zone),
                local_minute(began, &self.zone),
            ),
            recording: None,
        }
    }

    /// For whoever would not have expected that.
    pub fn restored(&self) -> Letter {
        let now = local_minute(SystemTime::now(), &self.zone);
        let mut text = format!(
            "Somebody on the machine has run the command \"rusterisk-server restored\" on {now}. \
             That is right after an older copy of the data was put back, or on a new machine.\n\n\
             All apps and sessions have ended, and no account has a password any more. Whoever ran \
             it has a code that sets up one account. Then the apps have to be paired again. This \
             does not stop desk phones.\n\n\
             If you did not expect this, find out who it was.\n"
        );
        if let Some(url) = &self.url {
            text += &format!("\nThe pages: {url}\n");
        }
        Letter {
            subject: "The data was made ready for this machine".into(),
            text,
            recording: None,
        }
    }

    /// Somebody has the password of this account and guesses the second factor.
    pub fn password_known(&self, account: &AccountName) -> Letter {
        let mut text = format!(
            "Somebody has entered the right password of the account {account} many times in the \
             last 24 hours, and a wrong code from the authenticator app each time. They are not \
             signed in.\n\n\
             Ask the person with this account. If it was not them, somebody else knows the \
             password. Then they should choose a new one now, which they use nowhere else. The \
             recovery codes of the account stay valid. If somebody may have seen them, they \
             should replace the authenticator as well, which gives them new codes.\n\n\
             The page \"Activity\" says from where it came. This mail comes at most once a day \
             for each account.\n"
        );
        if let Some(url) = &self.url {
            text += &format!("\nThe pages: {url}\n");
        }
        Letter {
            subject: "Somebody else may know a password".into(),
            text,
            recording: None,
        }
    }

    /// A connection of another system has done more in a day than an office does, or more in a
    /// week: changes, or messages that it has played, marked or deleted.
    pub fn does_much(
        &self,
        connection: &DisplayName,
        about_messages: bool,
        in_a_week: bool,
    ) -> Letter {
        let (many, within) = match in_a_week {
            true => ("5,000", "seven days"),
            false => ("2,000", "24 hours"),
        };
        let (subject, what, kept) = match about_messages {
            true => (
                "Another system plays unusually many messages",
                format!("played, marked or deleted more than {many} voicemail messages"),
                "entries about messages",
            ),
            false => (
                "Another system changes unusually much",
                format!("made more than {many} changes"),
                "changes",
            ),
        };
        let mut text = format!(
            "The connection \"{connection}\" has {what} within {within}. The page \"Activity\" \
             keeps the newest 10,000 {kept} of other systems, so if this goes on, the oldest ones \
             are no longer there.\n\n\
             Ask whoever runs that system whether that is right. If it is not, somebody else may \
             have its secret. Then make a new one on the page \"Other systems\" and say there \
             that the old one was stolen, so that it ends at once.\n\n\
             This mail comes at most once a day for each connection.\n"
        );
        if let Some(url) = &self.url {
            text += &format!("\nThe pages: {url}\n");
        }
        Letter {
            subject: subject.into(),
            text,
            recording: None,
        }
    }

    /// The right secret of a connection of another system has come from outside its networks.
    pub fn secret_elsewhere(&self, connection: &DisplayName, address: IpAddr) -> Letter {
        let now = local_minute(SystemTime::now(), &self.zone);
        let mut text = format!(
            "The secret of the connection \"{connection}\" was used on {now} from the address \
             {address}, which is in none of the networks of this connection. It was the right \
             secret, and it was refused like a wrong one.\n\n\
             Ask whoever runs that system whether its server has moved. If it has, give the \
             connection its new network. If it has not, somebody else has the secret. Then make a \
             new one on the page \"Other systems\" and say there that the old one was stolen, so \
             that it ends at once, and put the new one into that system.\n\n\
             The page \"Activity\" has every hour in which this happened. This mail comes at most \
             once a day for each connection.\n"
        );
        if let Some(url) = &self.url {
            text += &format!("\nThe pages: {url}\n");
        }
        Letter {
            subject: "The secret of another system came from somewhere else".into(),
            text,
            recording: None,
        }
    }

    /// Somebody has confirmed this with their password and a code.
    pub fn changed(&self, by: &AccountName, address: IpAddr, changed: &Changed) -> Letter {
        let (subject, what) = what_changed(changed);
        let now = local_minute(SystemTime::now(), &self.zone);
        let line = |field: &Field| {
            let what = field.what.in_words();
            let one = |value: &Option<String>| {
                let nothing = || field.what.if_nothing().to_owned();
                value.clone().unwrap_or_else(nothing)
            };
            if field.from.is_none() && field.to.is_none() {
                return format!("- {what}: a new one, which is not shown here\n");
            }
            let (from, to) = (one(&field.from), one(&field.to));
            match changed.action {
                Action::AddLine
                | Action::AddNumbers
                | Action::CreateExtension
                | Action::AddDeskPhone
                | Action::AddOffice
                | Action::AddOrigin => {
                    format!("- {what}: {to}\n")
                }
                Action::RemoveLine | Action::RemoveNumbers | Action::RemoveOrigin => {
                    format!("- {what}: {from}\n")
                }
                // They are the same as before. Only where they stand is new.
                Action::PlaceDeskPhones if field.what == What::DeskPhones => {
                    format!("- {what}: {to}\n")
                }
                _ => format!("- {what}: {to}. Before: {from}\n"),
            }
        };
        let fields: String = changed.fields.iter().map(line).collect();
        let numbers = changed.some_numbers();
        let numbers = numbers.map_or_else(String::new, |some| format!("- Numbers: {some}\n"));
        let introduced = match changed.action {
            Action::AddLine | Action::AddOffice => "This is what it has:",
            Action::RemoveOffice => "It had no line and no desk phone.",
            Action::RemoveLine | Action::RemoveNumbers | Action::RemoveOrigin => "This is gone:",
            Action::AddNumbers => "These are new:",
            Action::ChangeNumbers => "This is about:",
            Action::ProveLine => {
                "Both sides heard each other, the mobile phone showed the main number of the line, \
                 and the provider has the right address of the office for that number."
            }
            action if action.is_about_a_newcomer() => {
                "This extension has minutes for calls to the outside."
            }
            _ => "This is new:",
        };
        let mut list = numbers + &fields;
        if !list.is_empty() {
            list.push('\n');
        }
        // People can have given it any name.
        let which = match (&changed.line, changed.action) {
            (Some(line), Action::ChangeLine | Action::ProveLine) => format!(
                "The line goes to {}, and its main number is {}.\n\n",
                line.server, line.main_number
            ),
            _ => String::new(),
        };
        let ended = match changed.ends_calls {
            None | Some(EndsCalls::Now(0)) => String::new(),
            Some(EndsCalls::Now(calls)) => format!(
                "So many calls were on it, and ended with this: {calls}. A call to emergency \
                 services goes on.\n\n"
            ),
            Some(EndsCalls::NotKnown) => String::from(
                "If calls were on it, they ended with this. How many there were is not known. A \
                 call to emergency services goes on.\n\n",
            ),
        };
        let who = changed.can_call_outside.map(|(extensions, phones)| {
            if changed.action != Action::AddLine {
                return format!(
                    "So many can call people outside after this who could not before: extensions: \
                     {extensions}, phones: {phones}. Look through them, and remove those that you \
                     do not know.\n\n"
                );
            }
            format!(
                "This is the first line. As soon as Rusterisk makes calls on lines, so many can \
                 call outside with it: extensions: {extensions}, phones: {phones}. Look through \
                 them, and remove those that you do not know.\n\n"
            )
        });
        let who = who.unwrap_or_default();
        let emergency = about_emergency(changed);
        let mut text = format!(
            "The account {by} has {what} on {now}, from the address {address}. {introduced}\n\n\
             {list}{which}{ended}{emergency}{who}\
             It was confirmed with the password and a code. If you did not expect this, ask the \
             person with this account. If it was not them, somebody else can sign in as them. Then \
             somebody on the machine runs the command \"rusterisk-server reset-account {by}\", \
             which signs them out everywhere.\n"
        );
        if let Some(url) = &self.url {
            text += &format!("\nThe pages: {url}\n");
        }
        Letter {
            subject,
            text,
            recording: None,
        }
    }

    pub fn journal_fails(&self) -> Letter {
        let mut text = String::from(
            "The server cannot save what the call engine writes down about calls. This does not \
             stop phones or calls, but nothing new is recorded, not even calls to emergency \
             services. The most likely reasons are a full disk, and another program that has the \
             database open, such as a copy that is being made of it. The server's log says which \
             it is.\n\n\
             Until this is repaired, the call engine keeps the newest calls, and nothing of those \
             is lost. This mail comes once a day.\n",
        );
        if let Some(url) = &self.url {
            text += &format!("\nHow it is now: {url}\n");
        }
        Letter {
            subject: "Calls are not being recorded".into(),
            text,
            recording: None,
        }
    }
}

fn names(lines: &[DisplayName]) -> String {
    let names: Vec<_> = lines.iter().map(DisplayName::as_str).collect();
    names.join(", ")
}

/// What it means for calls to emergency services.
fn about_emergency(changed: &Changed) -> String {
    let Some(Emergency {
        lines,
        offices,
        phones,
        proofs,
    }) = &changed.emergency
    else {
        return String::new();
    };
    let mut text = String::new();
    for NoRoute { id, name, shown } in offices {
        text += &match shown {
            None => format!(
                "There is no phone line any more for calls to emergency services from {name}. In \
                 an emergency, call from a mobile phone.\n\n"
            ),
            Some((line_of, _)) if line_of == id => format!(
                "{name} still has a phone line, but nobody has said who is to be rung there \
                 when emergency services call back.\n\n"
            ),
            Some((_, other)) => format!(
                "{name} has no phone line of its own any more. When somebody there calls emergency \
                 services, they see a number of {other}, and may go to that address.\n\n"
            ),
        };
    }
    for (_, name, many) in phones {
        text += &format!(
            "Phones that show emergency services a number of {name} after this, and not that of \
             another office any more: {many}. Emergency services go to the address of that number.\
             \n\n"
        );
    }
    if !proofs.is_empty() {
        text += &format!(
            "Somebody had tried these phone lines with a call to a mobile phone: {}. That does not \
             count any more, because calls over them go another way now. Try them again in the same \
             way, and say so on the pages.\n\n",
            proofs.join(", ")
        );
    }
    let is_gone = matches!(
        changed.action,
        Action::RemoveLine | Action::RemoveEmergencyRoute
    );
    if !lines.is_empty() && !is_gone {
        text += &format!(
            "Calls to emergency services are to go over these phone lines first: {}. Nobody has \
             seen whether they get through after this change. Never try it by calling them.\n\n",
            lines.join(", ")
        );
    }
    text
}

/// The subject of the mail about it, and what somebody has done. What can cost more than before has
/// a subject of its own.
fn what_changed(changed: &Changed) -> (String, String) {
    let (subject, what) = what_was_done(changed);
    let lost = changed.emergency.iter().flat_map(|it| &it.offices);
    let lost: Vec<_> = lost.map(|office| office.name.as_str()).collect();
    if lost.is_empty() {
        return (subject, what);
    }
    // Whatever else is new, this comes first.
    let names = lost.join(", ");
    let subject = format!("An office has no route for calls to emergency services: {names}");
    (subject, what)
}

fn what_was_done(changed: &Changed) -> (String, String) {
    let line = changed.line.as_ref().map_or("", |line| &line.name);
    let office = changed.office.as_ref().map_or("", |(_, name)| name);
    let extension = changed.extension.as_ref();
    let extension = extension.map_or_else(String::new, |(number, name)| format!("{number} {name}"));
    let is_new = |what| changed.fields.iter().any(|field| field.what == what);
    // Of another system: the one that this is about, or that an extension goes to.
    let connection = changed
        .fields
        .iter()
        .find(|field| field.what == What::Connection);
    let connection = connection
        .and_then(|field| field.to.as_deref())
        .unwrap_or_default();
    let is_more = |what| {
        let minutes = |value: &Option<String>| value.as_ref()?.parse::<u32>().ok();
        let mut fields = changed.fields.iter();
        fields.any(|field| field.what == what && minutes(&field.to) > minutes(&field.from))
    };
    match changed.action {
        Action::AddOffice => (
            format!("An office was added: {office}"),
            format!("added the office {office}"),
        ),
        Action::RemoveOffice => (
            format!("An office was removed: {office}"),
            format!("removed the office {office}"),
        ),
        Action::PlaceDeskPhones => (
            "Desk phones stand in another office".into(),
            "said in which office desk phones stand".into(),
        ),
        Action::AddLine => (
            format!("A phone line was added: {line}"),
            format!("added the phone line {line} for the office {office}"),
        ),
        Action::RemoveLine => (
            format!("A phone line was removed: {line}"),
            format!("removed the phone line {line}"),
        ),
        Action::ChangeLine => {
            let subject = if is_new(What::Server) {
                format!("A phone line has a new provider: {line}")
            } else if is_more(What::MinutesADay) {
                format!("A phone line can be used for more minutes: {line}")
            } else {
                format!("A phone line was changed: {line}")
            };
            (subject, format!("changed the phone line {line}"))
        }
        Action::SetEmergencyRoute => (
            format!("Who is rung when emergency services call back is new: {line}"),
            format!("said who is rung when emergency services call back on the phone line {line}"),
        ),
        Action::RemoveEmergencyRoute => (
            format!("A route for calls to emergency services was removed: {line}"),
            format!("removed the route for calls to emergency services of the phone line {line}"),
        ),
        Action::ProveLine => (
            format!("A phone line was tried for calls to emergency services: {line}"),
            format!(
                "said that somebody tried the phone line {line} with a call to a mobile phone, and \
                 that all was as it should be"
            ),
        ),
        Action::OrderLines => (
            "The order of the phone lines was changed".into(),
            "changed the order in which calls to the outside try the phone lines".into(),
        ),
        Action::ChangeLimits => {
            let subject = if is_more(What::SiteMinutesADay) || is_more(What::ExtensionMinutesADay) {
                "Calls to the outside can take more minutes"
            } else {
                "The limits for calls to the outside were changed"
            };
            (
                subject.into(),
                "changed the limits for calls to the outside".into(),
            )
        }
        Action::ChangeOutside => {
            let subject = if changed.can_call_outside.is_some() {
                format!("An extension can call outside now: {extension}")
            } else if changed.has_more_minutes {
                format!("An extension can call outside for longer: {extension}")
            } else {
                format!("Calls of an extension to the outside were changed: {extension}")
            };
            let what = format!("changed how the extension {extension} calls outside");
            (subject, what)
        }
        Action::CreateExtension => (
            format!("An extension was added that can call outside: {extension}"),
            format!("added the extension {extension} with a desk phone"),
        ),
        Action::AddDeskPhone => (
            format!("A phone was added that can call outside: {extension}"),
            format!("added a desk phone to the extension {extension}"),
        ),
        Action::OfferPairing => (
            format!("Somebody can pair a phone that can call outside: {extension}"),
            format!(
                "made a code with which one phone can be paired with the extension {extension}"
            ),
        ),
        Action::NewPerson => (
            format!("An extension that can call outside has a new person: {extension}"),
            format!("given an extension to a new person: {extension}"),
        ),
        Action::AllowBrowser => (
            format!("Somebody who can call outside can call in a browser: {extension}"),
            format!("let the extension {extension} call with a page in a browser"),
        ),
        Action::AddOrigin => (
            "Pages from one more address can be phones".into(),
            "added an address of pages that can be phones".into(),
        ),
        Action::RemoveOrigin => (
            "Pages from an address cannot be phones any more".into(),
            "removed an address of pages that can be phones".into(),
        ),
        Action::AddConnection => (
            format!("Another system can use the phones: {connection}"),
            format!("added the connection {connection} for another system, and has its secret"),
        ),
        Action::NewConnectionSecret => (
            format!("The connection of another system has a new secret: {connection}"),
            format!("made a new secret for the connection {connection}"),
        ),
        Action::HandOver => (
            format!("An extension belongs to another system: {extension}"),
            format!("handed the extension {extension} over to the connection {connection}"),
        ),
        Action::AddNumbers => (
            format!("Phone numbers were added: {line}"),
            format!("added phone numbers to the phone line {line}"),
        ),
        Action::ChangeNumbers => {
            let subject = if is_new(What::Line) {
                "Phone numbers are on another phone line"
            } else {
                "Calls to phone numbers go somewhere else"
            };
            (subject.into(), "changed phone numbers".into())
        }
        Action::RemoveNumbers => (
            "Phone numbers were removed".into(),
            "removed phone numbers".into(),
        ),
        _ => (
            format!("An office was changed: {office}"),
            format!("changed the office {office}"),
        ),
    }
}

fn refused_by_phones(why: &[Refusal], gone: &[ExtensionNumber]) -> Letter {
    let why: Vec<_> = why
        .iter()
        .map(|refusal| match refusal {
            Refusal::UnknownRoot => "- It is not known who has signed it.\n",
            Refusal::Ended => "- It has ended, or the clock of the phone is wrong.\n",
            Refusal::Other => "- There is another reason, which nobody has said.\n",
        })
        .collect();
    let mut numbers: Vec<_> = gone.iter().take(NAMED).map(ToString::to_string).collect();
    if let Some(more) = gone.len().checked_sub(NAMED).filter(|more| *more > 0) {
        numbers.push(format!("{more} more"));
    }
    Letter {
        subject: "Desk phones may refuse our certificate".into(),
        text: format!(
            "Desk phones of these extensions were connected with encryption, and are gone now: \
             {}.\n\n\
             Somebody has refused the certificate for desk phones since then, for this \
             reason:\n{}\n\
             That can have been a stranger, and the phones can be gone for another reason. So look \
             at one of them. While it cannot connect, it cannot call anybody, not even emergency \
             services.\n\n\
             This mail comes at most once a day.\n",
            numbers.join(", "),
            why.concat(),
        ),
        recording: None,
    }
}

/// The name is that of one of our own extensions. A number is only digits and a plus.
fn caller(message: &Message) -> String {
    match (&message.from_name, &message.from_number) {
        (Some(name), Some(number)) => format!("{name} ({number})"),
        (Some(name), None) => name.to_string(),
        (None, Some(number)) => number.to_string(),
        (None, None) => "a hidden number".into(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use ::types::TrunkId;

    use super::*;
    use crate::{
        random,
        types::{CallerNumber, MessageId, new_device_id},
    };

    fn message() -> Message {
        Message {
            id: MessageId::generate(&mut random::System),
            // 09:31 in Melbourne.
            left_at: UNIX_EPOCH + Duration::from_secs(1_798_065_060),
            seconds: 42,
            from_number: CallerNumber::parse("0412345678"),
            from_name: None,
            heard: false,
        }
    }

    fn written(message: &Message, link: Option<&LinkKey>, recording: Option<Vec<u8>>) -> Letter {
        let writer = Writer {
            url: "https://pbx.example".into(),
            zone: TimeZone::get("Australia/Melbourne").unwrap(),
        };
        let person = Person {
            name: &DisplayName::parse("Reception").unwrap(),
            number: &ExtensionNumber::parse("101").unwrap(),
        };
        writer.message(person, message, link, recording)
    }

    /// As it is in `docs/ARCHITECTURE.md`.
    #[test]
    fn a_mail_about_a_message() {
        let key = LinkKey::generate();
        let letter = written(&message(), Some(&key), None);
        assert_eq!(
            letter.subject,
            "Voicemail for Reception (101) from 0412345678"
        );
        let expected = format!(
            "Left: 24 Dec 2026, 09:31\n\
             Length: 0:42\n\
             Listen: https://pbx.example/voicemail#key={}\n\
             The link works for 7 days for anyone who has it.\n",
            key.expose()
        );
        assert_eq!(letter.text, expected);

        let mut long = message();
        long.seconds = 180;
        let letter = written(&long, None, Some(vec![1]));
        assert_eq!(letter.text, "Left: 24 Dec 2026, 09:31\nLength: 3:00\n");
        let recording = letter.recording.unwrap();
        assert_eq!(recording.name, "voicemail-101-2026-12-24.wav");
    }

    #[test]
    fn a_site_that_does_not_work() {
        let since = UNIX_EPOCH + Duration::from_secs(1_798_065_060);
        let caretaker = Caretaker {
            address: MailAddress::parse("sam@office.example").unwrap(),
            url: Some("https://pbx.example".into()),
            zone: TimeZone::get("Australia/Melbourne").unwrap(),
        };
        let change_fails = "The last change to the phones does not work";
        for (in_use, again_at, subject) in [
            (InUse::Previous, None, change_fails),
            (InUse::Previous, Some(since), change_fails),
            (InUse::EmergencyOnly, None, "Phones may not work"),
            (InUse::EmergencyOnly, Some(since), "Phones may not work"),
        ] {
            let aside = SetAside {
                since,
                in_use,
                again_at,
            };
            let letter = caretaker.site_set_aside(aside, &[]);
            assert_eq!(letter.subject, subject);
            assert!(letter.text.contains(" Since 24 Dec 2026, 09:31 "));
            assert!(letter.text.ends_with(" now: https://pbx.example\n"));
            assert!(!letter.text.contains("signed in again"));
            let goes_back = letter.text.contains("keeps going back to an older");
            assert_eq!(goes_back, again_at.is_some());
            let by_itself = letter.text.contains("tries again by itself");
            assert_eq!(by_itself, again_at.is_some());
        }
        let without_pages = Caretaker {
            url: None,
            ..caretaker
        };
        let aside = SetAside {
            since,
            in_use: InUse::Previous,
            again_at: None,
        };
        let letter = without_pages.site_set_aside(aside, &[]);
        assert!(letter.text.ends_with("tries it again.\n"));
        let (known, unknown) = (new_device_id(), new_device_id());
        let removed = [
            Removed {
                device: known.clone(),
                extension: ExtensionNumber::parse("102").ok(),
            },
            Removed {
                device: unknown.clone(),
                extension: None,
            },
        ];
        let letter = without_pages.site_set_aside(aside, &removed);
        let phones = format!("signed in again:\n- {known} of extension 102\n- {unknown}\n");
        assert!(letter.text.ends_with(&phones), "{}", letter.text);
        let letter = without_pages.phones_back(&removed);
        let phones = format!("have done so:\n- {known} of extension 102\n- {unknown}\n\n");
        assert!(letter.text.contains(&phones), "{}", letter.text);
    }

    /// Without the engine no phone works. That calls go on is only said of one that surely runs.
    #[test]
    fn an_engine_that_is_not_connected() {
        let since = UNIX_EPOCH + Duration::from_secs(1_798_065_060);
        let caretaker = Caretaker {
            address: MailAddress::parse("sam@office.example").unwrap(),
            url: Some("https://pbx.example".into()),
            zone: TimeZone::get("Australia/Melbourne").unwrap(),
        };
        let gone = "Phones may not work, because the call engine is gone";
        let unsure = "Phones may work or not. Try a call";
        let runs = "The call engine and the server do not work together";
        for (kind, subject) in [
            (None, gone),
            (Some("unreachable"), gone),
            (Some("silent"), gone),
            (Some("wrong_user"), unsure),
            (Some("another_server"), unsure),
            (Some("unknown"), unsure),
            (Some("other_version"), runs),
            (Some("other_database"), runs),
        ] {
            let trouble = kind.map(|kind| LinkTrouble {
                kind,
                reason: "Look at the log.".into(),
            });
            let letter = caretaker.warning(&Warning::Engine { since, trouble });
            let text = &letter.text;
            assert_eq!(letter.subject, subject, "{kind:?}");
            assert!(text.contains(" on 24 Dec 2026, 09:31."), "{text}");
            assert!(text.contains("for ten minutes without a break"), "{text}");
            assert!(text.contains("can come up to six hours late"), "{text}");
            let has_reason = text.starts_with("Look at the log. ");
            assert_eq!(has_reason, subject != gone, "{text}");
            let goes_on = text.contains("not stop desk phones or calls. To be sure, try a call.");
            assert_eq!(goes_on, subject == runs, "{text}");
            let warns = text.contains("emergency, call from a mobile phone");
            assert_eq!(warns, subject != runs, "{text}");
            assert!(text.ends_with(" now: https://pbx.example\n"), "{text}");
        }
        let back = since + Duration::from_secs(60 * 60);
        let text = caretaker.engine_is_back(since, back).text;
        assert!(text.contains(" again since 24 Dec 2026, 10:31."), "{text}");
        assert!(text.contains(" began on 24 Dec 2026, 09:31."), "{text}");
        let text = caretaker.warning(&Warning::EngineComesAndGoes).text;
        assert!(
            text.contains("gone by now. It is over once the engine has been there for an hour"),
            "{text}"
        );
        assert!(
            text.contains("emergency, call from a mobile phone"),
            "{text}"
        );
    }

    #[test]
    fn a_password_of_a_line_that_nobody_can_read() {
        let caretaker = Caretaker {
            address: MailAddress::parse("sam@office.example").unwrap(),
            url: None,
            zone: TimeZone::UTC,
        };
        let names = ["Reception", "Sales"].map(|name| DisplayName::parse(name).unwrap());
        let letter = caretaker.warning(&Warning::LinePassword(names.to_vec()));
        for part in [
            "what these phone lines sign in with: Reception, Sales. ",
            "goes on with the password that it has",
            "calls to emergency services may not get through",
            "emergency, call from a mobile phone",
            "Put the file back",
            "once a day",
        ] {
            assert!(letter.text.contains(part), "{part:?}: {}", letter.text);
        }
    }

    #[test]
    fn nobody_is_there_when_emergency_services_call_back() {
        let caretaker = Caretaker {
            address: MailAddress::parse("sam@office.example").unwrap(),
            url: None,
            zone: TimeZone::UTC,
        };
        let line = |id, name: &str, extension: &str| NobodyRings {
            line: TrunkId(id),
            name: name.into(),
            extension: extension.into(),
        };
        let lines = vec![line(1, "Reception", "101"), line(2, "Sales", "102")];
        let letter = caretaker.warning(&Warning::CallbackWithoutPhone(lines));
        for part in [
            "\n- Reception: extension 101\n- Sales: extension 102\n",
            "Add a phone to it, or choose another extension",
            "once a day",
        ] {
            assert!(letter.text.contains(part), "{part:?}: {}", letter.text);
        }
    }

    fn about_lines(warning: &Warning) -> Letter {
        let caretaker = Caretaker {
            address: MailAddress::parse("sam@office.example").unwrap(),
            url: Some("https://pbx.example".into()),
            zone: TimeZone::get("Australia/Melbourne").unwrap(),
        };
        caretaker.warning(warning)
    }

    fn has(letter: &Letter, parts: &[&str]) {
        for part in parts {
            assert!(letter.text.contains(part), "{part:?}: {}", letter.text);
        }
    }

    #[test]
    fn a_line_that_does_not_work() {
        let since = UNIX_EPOCH + Duration::from_secs(1_798_065_060);
        let down = |line: &str, state, why: Option<&str>| Down {
            line: DisplayName::parse(line).unwrap(),
            state,
            since,
            why: why.map(Into::into),
        };
        let letter = about_lines(&Warning::LineDown(vec![
            down(
                "Reception",
                TrunkState::SignInFailed,
                Some("The provider answers with 403."),
            ),
            down("Sales", TrunkState::NoReply, None),
            down("Workshop", TrunkState::NoAddress, None),
        ]));
        let parts = [
            "\n- Reception: the provider does not let it sign in, since 24 Dec 2026, 09:31. The \
             provider answers with 403.\n",
            "\n- Sales: the provider does not answer, since 24 Dec 2026, 09:31\n",
            "\n- Workshop: the name of the provider's server leads nowhere, since ",
            "may fail, also those to emergency services. In an emergency, call from a mobile phone",
            "once a day",
        ];
        has(&letter, &parts);
    }

    #[test]
    fn what_else_can_be_wrong_with_a_line() {
        let sales = DisplayName::parse("Sales").unwrap();
        let copy = about_lines(&Warning::LineHeldBack(vec![sales.clone()]));
        has(
            &copy,
            &[
                "the one that does: Sales. ",
                "RUSTERISK_MACHINE",
                "Never do that while the other one still runs",
                "emergency services cannot call back",
            ],
        );
        let elsewhere = about_lines(&Warning::LineElsewhere(vec![sales.clone()]));
        has(
            &elsewhere,
            &["lines: Sales. ", "Switch it off", "for a new one"],
        );
        let addresses = ["198.51.100.7", "2001:db8::7"].map(|it| it.parse().unwrap());
        let unlisted = vec![(sales, addresses.to_vec())];
        let unlisted = about_lines(&Warning::LineUnlisted(unlisted));
        has(
            &unlisted,
            &[
                "\n- Sales: 198.51.100.7, 2001:db8::7\n",
                "Compare them with the letter of your provider",
                "Never add one only because it is in this mail.",
            ],
        );
    }

    #[test]
    fn minutes_that_are_used_up() {
        let spent = |whose, percent| Spent {
            whose,
            percent,
            at: UNIX_EPOCH + Duration::from_secs(1_798_065_060),
        };
        let mut all = vec![
            spent(Whose::Extension("102".into()), 80),
            spent(Whose::Line("Sales".into()), 80),
        ];
        let letter = about_lines(&Warning::Spent(all.clone()));
        assert!(letter.subject.starts_with("Most of the minutes"));
        let parts = [
            "\n- Extension 102: 80 percent, on 24 Dec 2026, 09:31\n",
            "\n- The phone line Sales: 80 percent, on ",
            "Calls to emergency services are not limited by this.",
            "somebody else may be calling at your cost",
            "\nThe pages: https://pbx.example\n",
        ];
        has(&letter, &parts);
        // It comes when something happens, and not each day.
        assert!(!letter.text.contains("once a day"));

        all.extend([
            spent(Whose::Site, 100),
            spent(Whose::Overseas, 120),
            spent(Whose::Diversion("+61755501234".into()), 80),
        ]);
        let letter = about_lines(&Warning::Spent(all));
        assert!(letter.subject.starts_with("Minutes for calls"));
        let parts = [
            "\n- All calls to the outside together: 100 percent, ",
            "\n- All calls overseas together: 120 percent, ",
            "\n- Calls to +61755501234 that are passed on to the outside: 80 percent, ",
        ];
        has(&letter, &parts);
    }

    /// Whoever reads it has to know what stops, and what to do on the machine.
    #[test]
    fn a_certificate_that_is_wrong() {
        let caretaker = Caretaker {
            address: MailAddress::parse("sam@office.example").unwrap(),
            url: Some("https://pbx.example".into()),
            zone: TimeZone::get("Australia/Melbourne").unwrap(),
        };
        let ago = Trouble::Ends(UNIX_EPOCH + Duration::from_secs(1_734_993_060));
        // In the year 2096.
        let later = Trouble::Ends(UNIX_EPOCH + Duration::from_secs(4_000_000_000));
        for (trouble, words) in [
            (Trouble::Missing, "Until it has one, "),
            (Trouble::Refused, "that one stays in use. When it ends, "),
            (ago, "It has ended on 24 Dec 2024, 09:31. After that, "),
            (later, "It ends on 2 Oct 2096, 17:06. After that, "),
        ] {
            for (front, folder, stops) in [
                (
                    Front::Web,
                    "tls/web",
                    "in a browser, also not to emergency services",
                ),
                (Front::Phones, "tls/phones", "not even emergency services"),
            ] {
                let warning = Warning::Certificate(front, trouble.clone());
                let text = caretaker.warning(&warning).text;
                assert!(text.contains(words), "{words}: {text}");
                assert!(text.contains(folder), "{folder}: {text}");
                assert!(text.contains(stops), "{stops}: {text}");
                // The pages do not say it yet, and may not open.
                assert!(!text.contains("https://"), "{text}");
            }
        }
    }

    #[test]
    fn phones_that_may_refuse_the_certificate() {
        let numbers = |count: u32| (101..101 + count).map(|it| it.to_string());
        let written = |count| {
            let gone = numbers(count).map(|it| ExtensionNumber::parse(&it).unwrap());
            refused_by_phones(
                &[Refusal::UnknownRoot, Refusal::Ended],
                &gone.collect::<Vec<_>>(),
            )
        };
        let text = written(2).text;
        assert!(text.contains(" are gone now: 101, 102.\n"), "{text}");
        assert!(
            text.contains("who has signed it.\n- It has ended"),
            "{text}"
        );
        assert!(text.contains("can have been a stranger"), "{text}");
        assert!(!written(20).text.contains(" more"));
        // The subject of a mail has no room for a thousand, and nobody reads that many.
        let text = written(1_000).text;
        assert!(text.contains(", 120, 980 more.\n"), "{text}");
    }

    /// Whoever chooses a new password has to know what else may be known.
    #[test]
    fn a_password_that_is_known() {
        let caretaker = Caretaker {
            address: MailAddress::parse("sam@office.example").unwrap(),
            url: None,
            zone: TimeZone::UTC,
        };
        let letter = caretaker.password_known(&AccountName::parse("alice").unwrap());
        for words in [
            "the right password of the account alice many times",
            "The recovery codes of the account stay valid.",
            "should replace the authenticator as well",
        ] {
            assert!(letter.text.contains(words), "{words}: {}", letter.text);
        }
    }

    #[test]
    fn who_called() {
        let sam = DisplayName::parse("Sam Smith").ok();
        let number = CallerNumber::parse("102");
        for (name, number, expected) in [
            (sam.clone(), number.clone(), "Sam Smith (102)"),
            (sam, None, "Sam Smith"),
            (None, number, "102"),
            (None, None, "a hidden number"),
        ] {
            let message = Message {
                from_name: name,
                from_number: number,
                ..message()
            };
            let subject = written(&message, None, None).subject;
            assert_eq!(
                subject,
                format!("Voicemail for Reception (101) from {expected}")
            );
        }
    }
}
