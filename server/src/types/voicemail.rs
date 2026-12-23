//! Mailboxes, their messages, and mail about them.

use super::*;

/// A mailbox that nobody has had before. Random, because files can outlive a lost database, and the
/// next person must not find those of somebody else. The database also refuses one that it knows.
pub fn new_mailbox() -> MailboxId {
    MailboxId(u32::from_ne_bytes(random::bytes()).max(1))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_of_callers() {
        for good in ["101", "+61412345678", "0"] {
            assert_eq!(CallerNumber::parse(good).unwrap().as_str(), good);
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
