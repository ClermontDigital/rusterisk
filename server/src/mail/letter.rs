//! What is in a mail. Plain text only, and nothing in it that a caller could have chosen.

use std::fmt;

use jiff::tz::TimeZone;

use crate::{
    db::Message,
    time::{local_day, local_minute},
    types::{DisplayName, ExtensionNumber, LinkKey},
};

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
                 time that there is no mail about each of them.\n\nListen to them in the app, or \
                 call *97 from your phone.\n"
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

    /// To the address from before, in case someone else has changed it.
    pub fn moved(&self, person: Person<'_>) -> Letter {
        Letter {
            subject: format!("No more mail about voicemail for {person}"),
            text: format!(
                "Mail about voicemail messages for {person} no longer comes to this address, \
                 because the settings were changed. If you did not expect that, ask whoever looks \
                 after your phones.\n"
            ),
            recording: None,
        }
    }

    /// The key is behind the `#`, so browsers do not send it to any server.
    fn link(&self, what: &str, key: &LinkKey) -> String {
        format!("{}/voicemail#{what}={}", self.url, key.expose())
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
    use std::time::{Duration, UNIX_EPOCH};

    use super::*;
    use crate::{
        random,
        types::{CallerNumber, MessageId},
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
