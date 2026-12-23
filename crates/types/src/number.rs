//! What people dial.

use serde::{Deserialize, Deserializer, Serialize, de};

use crate::limits::DIALLED_CHARACTERS;

/// The numbers that reach emergency services somewhere. No setting can add or remove one.
/// `docs/ARCHITECTURE.md` has the same list.
pub const EMERGENCY_NUMBERS: [&str; 12] = [
    "000", "0000", "106", "110", "111", "112", "117", "118", "119", "911", "933", "999",
];

/// A number as someone dialled it: 1 to 32 digits, `*` and `#`, and a `+` only in front.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct Dialled(Box<str>);

impl Dialled {
    /// Takes the user part of a `sip:` or `tel:` address. Percent signs are decoded, everything
    /// from the first `;` on is dropped, and so are spaces and `-.()`.
    pub fn parse(user_part: &str) -> Option<Self> {
        let mut number = String::new();
        let mut rest = user_part.bytes();
        while let Some(byte) = rest.next() {
            let byte = match byte {
                b'%' => hex_digit(rest.next()?)? << 4 | hex_digit(rest.next()?)?,
                byte => byte,
            };
            match byte {
                b';' => break,
                b' ' | b'-' | b'.' | b'(' | b')' => continue,
                b'0'..=b'9' | b'*' | b'#' => {}
                b'+' if number.is_empty() => {}
                _ => return None,
            }
            if number.len() == DIALLED_CHARACTERS {
                return None;
            }
            number.push(char::from(byte));
        }
        (!number.is_empty()).then(|| Self(number.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Phones that write every number with a country code send `+61000`.
    pub fn emergency(&self) -> Option<EmergencyNumber> {
        let number = self.0.strip_prefix("+61").unwrap_or(&self.0);
        let mut numbers = EMERGENCY_NUMBERS.into_iter();
        numbers.find(|known| *known == number).map(EmergencyNumber)
    }
}

fn hex_digit(byte: u8) -> Option<u8> {
    let digit = char::from(byte).to_digit(16)?;
    u8::try_from(digit).ok()
}

impl<'de> Deserialize<'de> for Dialled {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).ok_or_else(|| de::Error::custom("this is not a number to dial"))
    }
}

/// Only `Dialled::emergency` makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EmergencyNumber(&'static str);

impl EmergencyNumber {
    pub fn dialled(self) -> &'static str {
        self.0
    }

    /// What a trunk is sent. 112 does not work from fixed lines, and 106 is for text phones only.
    pub fn to_send(self) -> &'static str {
        match self.0 {
            "106" => "106",
            _ => "000",
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn parsed(user_part: &str) -> Option<String> {
        Dialled::parse(user_part).map(|number| number.as_str().to_owned())
    }

    #[test]
    fn every_form_that_phones_send() {
        for (user_part, number) in [
            ("101", "101"),
            ("0", "0"),
            ("*97", "*97"),
            ("#21#", "#21#"),
            ("%2397", "#97"),
            ("+61733334444", "+61733334444"),
            ("%2B61733334444", "+61733334444"),
            ("%2b61733334444", "+61733334444"),
            ("(07) 3333-4444", "0733334444"),
            ("07.3333.4444", "0733334444"),
            ("%2807%29%203333%2D4444", "0733334444"),
            (" 101 ", "101"),
            ("-+61 7 3333 4444", "+61733334444"),
            ("101;phone-context=example.com", "101"),
            ("101%3Bphone-context=example.com", "101"),
            // What comes after the semicolon does not have to make sense.
            ("101;%zz é", "101"),
            ("%31%30%31", "101"),
            ("+", "+"),
            (
                "12345678901234567890123456789012",
                "12345678901234567890123456789012",
            ),
            (
                "1234567890-1234567890-1234567890-12",
                "12345678901234567890123456789012",
            ),
        ] {
            assert_eq!(parsed(user_part).as_deref(), Some(number), "{user_part}");
        }
    }

    #[test]
    fn everything_else_is_no_number() {
        for bad in [
            "",
            " ",
            "-",
            "()",
            ";101",
            ";phone-context=+61",
            "123456789012345678901234567890123",
            "+12345678901234567890123456789012",
            "1+1",
            "++61",
            "101+",
            "anna",
            "101a",
            "1O1",
            "101@example.com",
            "101%",
            "101%3",
            "101%3g",
            "%+31",
            "%zz",
            "101%00",
            "101%0d%0a",
            "101\r\n",
            "101\t",
            "101\0",
            // Decoded once and not twice.
            "%2531",
            "１０１",
            "٠٠٠",
            "%D9%A0",
            "000\u{a0}",
            "101,102",
            "101/102",
            "101:pass",
            "101?x",
            "101&102",
            "_101",
            "sip:101",
        ] {
            assert_eq!(parsed(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn each_emergency_number_in_each_form() {
        for number in EMERGENCY_NUMBERS {
            let mut digits = number.chars();
            let first = digits.next().unwrap();
            let rest = digits.as_str();
            let escaped: String = number.bytes().map(|b| format!("%{b:02X}")).collect();
            for form in [
                number.to_owned(),
                format!("+61{number}"),
                format!("%2B61{number}"),
                format!("+61 {number}"),
                format!("{number};phone-context=+61"),
                format!("{number}%3Bphone-context=+61"),
                format!("{number};user=phone"),
                format!("{first}-{rest}"),
                format!("({first}) {rest}."),
                escaped,
            ] {
                let dialled = Dialled::parse(&form).unwrap();
                let emergency = dialled.emergency().expect(&form);
                assert_eq!(emergency.dialled(), number, "{form}");
                let sent = if number == "106" { "106" } else { "000" };
                assert_eq!(emergency.to_send(), sent, "{form}");
            }
        }
    }

    /// The list is read from the contract, so that the two cannot drift apart.
    #[test]
    fn the_contract_has_the_same_numbers() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/ARCHITECTURE.md");
        let contract = std::fs::read_to_string(path).unwrap();
        let (_, list) = contract.split_once("\nThe numbers are ").unwrap();
        let (list, _) = list.split_once(".\n").unwrap();
        let numbers: Vec<&str> = list
            .split(|c: char| !c.is_ascii_digit())
            .filter(|number| number.len() > 1)
            .collect();
        assert_eq!(numbers, EMERGENCY_NUMBERS);
    }

    #[test]
    fn what_only_looks_like_an_emergency_number() {
        for number in [
            "00", "00000", "0001", "1000", "1060", "10", "9110", "101", "*000", "000#", "61000",
            "+000", "+610", "+61", "+6100", "+6161000", "+44999", "131106",
        ] {
            let dialled = Dialled::parse(number).unwrap();
            assert_eq!(dialled.emergency(), None, "{number}");
        }
    }

    proptest! {
        #[test]
        fn any_text_is_a_number_or_not(text in ".{0,80}") {
            if let Some(number) = Dialled::parse(&text) {
                let plain = number.as_str();
                prop_assert!((1..=32).contains(&plain.len()));
                let digits = plain.strip_prefix('+').unwrap_or(plain);
                prop_assert!(digits.bytes().all(|b| matches!(b, b'0'..=b'9' | b'*' | b'#')));
                // Reading it again changes nothing, so it survives JSON.
                prop_assert_eq!(Dialled::parse(plain), Some(number.clone()));
                let json = serde_json::to_string(&number).unwrap();
                prop_assert_eq!(serde_json::from_str::<Dialled>(&json).unwrap(), number);
            }
        }

        #[test]
        fn separators_never_hide_an_emergency_number(
            which in 0..EMERGENCY_NUMBERS.len(),
            between in proptest::collection::vec("[-.() ]{0,3}", 5),
        ) {
            let number = EMERGENCY_NUMBERS[which];
            let mut form = String::new();
            for (place, digit) in number.char_indices() {
                form.push_str(&between[place]);
                form.push(digit);
            }
            form.push_str(&between[4]);
            let dialled = Dialled::parse(&form).unwrap();
            prop_assert_eq!(dialled.emergency().map(EmergencyNumber::dialled), Some(number));
        }
    }

    #[test]
    fn json_is_checked() {
        assert!(serde_json::from_str::<Dialled>("\"101a\"").is_err());
        assert!(serde_json::from_str::<Dialled>("101").is_err());
    }
}
