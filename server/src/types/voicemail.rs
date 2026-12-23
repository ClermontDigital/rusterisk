//! Mailboxes, their messages, and mail about them.

use super::*;

text_type! {
    /// The folder that Asterisk keeps the messages of one person in. Random, so that knowing an
    /// extension says nothing about it.
    MailboxId
}

impl MailboxId {
    pub fn generate() -> Self {
        Self(format!("e{}", random::hex::<8>()))
    }

    pub fn parse(value: &str) -> Option<Self> {
        is_letter_and_hex(value, 'e').then(|| Self(value.to_owned()))
    }
}

text_type! {
    /// What this service calls a message.
    MessageId
}

impl MessageId {
    pub fn generate() -> Self {
        Self(format!("v{}", random::hex::<8>()))
    }

    pub fn parse(value: &str) -> Option<Self> {
        is_letter_and_hex(value, 'v').then(|| Self(value.to_owned()))
    }
}

fn is_letter_and_hex(value: &str, letter: char) -> bool {
    value
        .strip_prefix(letter)
        .is_some_and(|rest| is_lower_hex(rest, 16))
}

text_type! {
    /// What Asterisk calls a message, in the field `msg_id` of its text file: the time, and a
    /// counter in hex. The name of the file is no name for a message, because it changes.
    AsteriskId
}

impl AsteriskId {
    pub fn parse(value: &str) -> Option<Self> {
        let (time, counter) = value.split_once('-')?;
        let valid = (1..=20).contains(&time.len())
            && time.bytes().all(|b| b.is_ascii_digit())
            && is_lower_hex(counter, 8);
        valid.then(|| Self(value.to_owned()))
    }
}

text_type! {
    /// The number of whoever left a message. Callers can send anything as their number, so this
    /// says who they claim to be.
    CallerNumber
}

impl CallerNumber {
    pub fn parse(value: &str) -> Option<Self> {
        let valid = (1..=20).contains(&value.len())
            && value.bytes().all(|b| b.is_ascii_digit() || b == b'+')
            && value.bytes().any(|b| b.is_ascii_digit());
        valid.then(|| Self(value.to_owned()))
    }

    /// The same for every way of writing it, with or without the plus.
    pub fn digits(&self) -> String {
        self.0.chars().filter(char::is_ascii_digit).collect()
    }
}

secret_type! {
    /// Where mail about messages goes. It says who someone is, so it does not reach a log either.
    MailAddress
}

impl MailAddress {
    /// One plain address without a name. The rules are narrower than those of the standards,
    /// which allow quotes, spaces and comments that nobody has in an address.
    pub fn parse(value: &str) -> Result<Self, Invalid> {
        let in_local = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+/=?^_`{|}~-.".contains(&b);
        let is_label = |label: &str| {
            (1..=63).contains(&label.len())
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && !label.starts_with('-')
                && !label.ends_with('-')
        };
        let is_valid = |(local, domain): (&str, &str)| {
            (1..=64).contains(&local.len())
                && local.bytes().all(in_local)
                && !local.starts_with('.')
                && !local.ends_with('.')
                && !local.contains("..")
                && domain.contains('.')
                && domain.split('.').all(is_label)
        };
        // The library that sends the mail has to agree.
        let valid = value.len() <= 254
            && value.rsplit_once('@').is_some_and(is_valid)
            && value.parse::<lettre::Address>().is_ok();
        if valid {
            Ok(Self(value.to_owned()))
        } else {
            Err(Invalid {
                code: "invalid_mail_address",
                message: "This is not a mail address that can be used here. Enter one address \
                          such as name@office.example, without a name in front.",
            })
        }
    }
}

secret_type! {
    /// What a link in a mail proves itself with. 256 bits.
    LinkKey
}

impl LinkKey {
    pub fn generate() -> Self {
        Self(random::hex::<32>())
    }
}

/// Where Asterisk keeps a message inside a mailbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Folder {
    Inbox,
    Old,
    Work,
    Family,
    Friends,
    Cust1,
    Cust2,
    Cust3,
    Cust4,
    Cust5,
    Urgent,
}

impl Folder {
    pub const ALL: [Self; 11] = [
        Self::Inbox,
        Self::Old,
        Self::Work,
        Self::Family,
        Self::Friends,
        Self::Cust1,
        Self::Cust2,
        Self::Cust3,
        Self::Cust4,
        Self::Cust5,
        Self::Urgent,
    ];

    /// The name of the directory, and also what AMI calls it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Inbox => "INBOX",
            Self::Old => "Old",
            Self::Work => "Work",
            Self::Family => "Family",
            Self::Friends => "Friends",
            Self::Cust1 => "Cust1",
            Self::Cust2 => "Cust2",
            Self::Cust3 => "Cust3",
            Self::Cust4 => "Cust4",
            Self::Cust5 => "Cust5",
            Self::Urgent => "Urgent",
        }
    }

    /// Someone has to listen to a message before they can put it into one of the others.
    pub fn is_heard(self) -> bool {
        !matches!(self, Self::Inbox | Self::Urgent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_mailboxes_and_messages() {
        let mailbox = MailboxId::generate();
        assert_eq!(MailboxId::parse(mailbox.as_str()), Some(mailbox));
        let message = MessageId::generate();
        assert_eq!(MessageId::parse(message.as_str()), Some(message));
        for bad in [
            "",
            "e",
            "e5b1f0c3d2a497e6",
            "e5b1f0c3d2a497e688",
            "E5b1f0c3d2a497e68",
            "e5B1f0c3d2a497e68",
            "v5b1f0c3d2a497e68",
            "e5b1f0c3d2a497e6/",
            "e../../../../etc/",
            "e5b1f0c3d2a497e6\n",
        ] {
            assert_eq!(MailboxId::parse(bad), None, "{bad:?}");
        }
        assert_eq!(MessageId::parse("e5b1f0c3d2a497e68"), None);
    }

    #[test]
    fn names_that_asterisk_gives() {
        for good in ["1766570000-00000001", "1-ffffffff"] {
            assert_eq!(AsteriskId::parse(good).unwrap().as_str(), good);
        }
        for bad in [
            "",
            "-",
            "-00000001",
            "1766570000",
            "1766570000-0001",
            "1766570000-0000000G",
            "1766570000-00000001\r\nAction: Reload",
            "-1766570000-00000001",
            "111111111111111111111-00000001",
        ] {
            assert_eq!(AsteriskId::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn numbers_of_callers() {
        for (text, digits) in [
            ("101", "101"),
            ("+61412345678", "61412345678"),
            ("0", "0"),
            ("61+4", "614"),
        ] {
            assert_eq!(CallerNumber::parse(text).unwrap().digits(), digits);
        }
        for bad in [
            "",
            "+",
            "anonymous",
            "0412 345 678",
            "123456789012345678901",
            "1\n2",
            "１",
        ] {
            assert_eq!(CallerNumber::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn mail_addresses() {
        for good in [
            "sam@office.example",
            "o'brien+voicemail@mail.office.example",
            "a@b.co",
        ] {
            assert_eq!(MailAddress::parse(good).unwrap().expose(), good);
        }
        let long = format!("{}@office.example", "a".repeat(65));
        let very_long = format!("a@{}example", "abcdefghij.".repeat(23));
        for bad in [
            "",
            "sam",
            "@office.example",
            "sam@",
            "sam@localhost",
            "sam@office..example",
            "sam@-office.example",
            ".sam@office.example",
            "s..am@office.example",
            "sam@office.example ",
            "Sam <sam@office.example>",
            "sam@office.example,eve@other.example",
            "\"sam smith\"@office.example",
            "sam@[192.0.2.1]",
            "sam@office.example\r\nBcc: eve@other.example",
            "säm@office.example",
            "sam@öffice.example",
            long.as_str(),
            very_long.as_str(),
        ] {
            assert!(MailAddress::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn addresses_and_keys_do_not_reach_a_log() {
        let address = MailAddress::parse("sam@office.example").unwrap();
        assert_eq!(format!("{address:?}"), "MailAddress(hidden)");
        assert_eq!(format!("{:?}", LinkKey::generate()), "LinkKey(hidden)");
        assert_eq!(LinkKey::generate().expose().len(), 64);
    }
}
