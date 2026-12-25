//! What people dial, and the numbers of the public network.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    limits::DIALLED_CHARACTERS,
    numbering,
    text::{Invalid, read_with_parse, text_type},
};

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

    /// Phones that write every number with a country code send `+61000`. On many phones `#` is the
    /// key that sends a number, and some of them send it as well.
    pub fn emergency(&self) -> Option<EmergencyNumber> {
        let number = self.0.strip_prefix("+61").unwrap_or(&self.0);
        let number = number.strip_suffix('#').unwrap_or(number);
        let mut numbers = EMERGENCY_NUMBERS.into_iter();
        numbers.find(|known| *known == number).map(EmergencyNumber)
    }
}

/// Text from an address, where signs can stand as `%2B`. `None` if a percent sign has no two digits
/// behind it, or if that gives no text.
pub fn without_percent(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        bytes.push(match byte {
            b'%' => hex_digit(rest.next()?)? << 4 | hex_digit(rest.next()?)?,
            byte => byte,
        });
    }
    String::from_utf8(bytes).ok()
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

impl From<&FullNumber> for Dialled {
    /// It has fewer digits than anybody may dial.
    fn from(number: &FullNumber) -> Self {
        Self(number.0.clone())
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

text_type! {
    /// A number of the public network in the one form that the site, the history and the API have for
    /// it: `+`, the code of the country, and the rest, 8 to 15 digits in all. No emergency number is
    /// that long.
    FullNumber
}

impl FullNumber {
    pub fn parse(value: &str) -> Result<Self, Invalid> {
        let is_full = value.strip_prefix('+').is_some_and(|digits| {
            (8..=15).contains(&digits.len())
                && digits.bytes().all(|b| b.is_ascii_digit())
                // No country has a code like that. The 0 after +61 is only for calls inside of
                // Australia, and with it one number would have two forms.
                && !digits.starts_with('0')
                && !digits.starts_with("610")
        });
        if is_full {
            Ok(Self(value.into()))
        } else {
            Err(Invalid {
                code: "invalid_full_number",
                message: "A number of the public network is a + and 8 to 15 digits with the code of \
                          the country, such as +61733334444.",
            })
        }
    }

    /// What our people dial. `area_code` is that of the office where the phone is, such as `07`.
    ///
    /// `None`: this is no number of the public network. It can be an extension, or nothing. A
    /// number with six digits can be both.
    pub fn read(dialled: &Dialled, area_code: &str) -> Option<Self> {
        let number = dialled.as_str();
        if let Some(number) = number.strip_prefix('+').or(number.strip_prefix("0011")) {
            return Self::with_country(number);
        }
        match (number.as_bytes(), number.len()) {
            ([b'0', b'1'..=b'9', ..], 10) => Self::at_home(number.strip_prefix('0')?),
            ([b'2'..=b'9', ..], 8) => {
                let area = area_code.strip_prefix('0').filter(|area| area.len() == 1)?;
                Self::at_home(&format!("{area}{number}"))
            }
            // 1300, 1800 and 1900. Then 13 and 180 with few digits.
            ([b'1', b'3' | b'8' | b'9', ..], 10)
            | ([b'1', b'3', ..], 6)
            | ([b'1', b'8', b'0', ..], 7) => Self::at_home(number),
            _ => None,
        }
    }

    /// What a provider sends, as the number that was called or that calls. `area_code` is that of the
    /// office that the line belongs to. Some providers leave out the `+` or the 0 in front, and nobody
    /// dials like that.
    ///
    /// Without the 0 it has nine digits. So has a number of a few small countries without its `+`,
    /// and it is taken for one of ours. What is longer and not of ours is a number of another country.
    pub fn from_line(sent: &Dialled, area_code: &str) -> Option<Self> {
        let number = sent.as_str();
        match (number.as_bytes(), number.len()) {
            ([b'6', b'1', b'1'..=b'9', ..], 11)
            | ([b'6', b'1', b'1', b'3' | b'8', b'0', ..], 12) => Self::with_country(number),
            // The second one is a satellite phone. No other number with nine digits begins with 1.
            ([b'2'..=b'9', ..] | [b'1', b'4', ..], 9) => Self::at_home(number),
            // With a 1 in front, only those of North America.
            ([b'2'..=b'9', ..], 10..=15) if !number.starts_with("61") => Self::with_country(number),
            ([b'1', ..], 11) => Self::with_country(number),
            _ => Self::read(sent, area_code),
        }
    }

    fn at_home(number: &str) -> Option<Self> {
        Self::parse(&format!("+61{number}")).ok()
    }

    /// People write `+61 (0)7 3333 4444`.
    fn with_country(number: &str) -> Option<Self> {
        match number.strip_prefix("610") {
            Some(number) => Self::at_home(number),
            None => Self::parse(&format!("+{number}")).ok(),
        }
    }

    /// Looked up when somebody calls, and never when a site is checked: the table can be another one
    /// in the next release.
    pub fn place(&self) -> Place {
        numbering::place(self.0.trim_start_matches('+'))
    }

    /// Whether it can stand for who is calling. In Australia, 13, 1300, 1800 and 190 numbers only
    /// take calls, and no other number that begins with 1 belongs to an office.
    pub fn can_be_shown(&self) -> bool {
        !self.0.starts_with("+611")
    }

    /// As people in Australia dial it.
    pub fn national(&self) -> String {
        let digits = self.0.trim_start_matches('+');
        match digits.strip_prefix("61") {
            // Only 13, 1300, 1800 and 1900 numbers have no 0, and none of them has nine digits.
            Some(number) if number.starts_with('1') && number.len() != 9 => number.to_owned(),
            Some(number) => format!("0{number}"),
            None => format!("0011{digits}"),
        }
    }

    /// The same without the 0 in front. Numbers in other countries still begin with 0011.
    pub fn national_without_zero(&self) -> String {
        let number = self.national();
        match number.strip_prefix('0') {
            Some(rest) if !rest.starts_with('0') => rest.to_owned(),
            _ => number,
        }
    }
}

/// Where a number of the public network is, and so what a call to it costs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Place {
    Home(NumberKind),
    Overseas(CountryCode),
    /// Nobody can open it.
    Closed,
}

/// The numbers in Australia that an office can open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum NumberKind {
    Landline,
    Mobile,
    /// 13 and 1300. Each call costs something, however short it is.
    Shared,
    /// 1800.
    Free,
}

/// Two capital letters, such as `NZ`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CountryCode([u8; 2]);

impl CountryCode {
    /// For the table. A test reads each of them again.
    pub(crate) const fn known(letters: [u8; 2]) -> Self {
        Self(letters)
    }

    /// Any two letters: whether a call can go there is decided when somebody calls.
    pub fn parse(value: &str) -> Result<Self, Invalid> {
        match value.as_bytes() {
            [first @ b'A'..=b'Z', second @ b'A'..=b'Z'] => Ok(Self([*first, *second])),
            _ => Err(Invalid {
                code: "invalid_country",
                message: "A country is two capital letters, such as NZ.",
            }),
        }
    }
}

impl fmt::Display for CountryCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [first, second] = self.0.map(char::from);
        write!(f, "{first}{second}")
    }
}

impl fmt::Debug for CountryCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CountryCode({self})")
    }
}

impl Serialize for CountryCode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

read_with_parse!(CountryCode);

/// What a line is told to call. `crates/sip` writes it as the line wants numbers to be written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToSend {
    Number(FullNumber),
    Emergency(EmergencyNumber),
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn parsed(user_part: &str) -> Option<String> {
        Dialled::parse(user_part).map(|number| number.as_str().to_owned())
    }

    #[test]
    fn signs_behind_a_percent_sign() {
        let read = |text| without_percent(text);
        for (text, expected) in [
            ("", Some("")),
            ("a%40b%3a5060%3B", Some("a@b:5060;")),
            ("caf%C3%A9", Some("caf\u{e9}")),
            // It is read once only.
            ("%2540", Some("%40")),
            ("%", None),
            ("%4", None),
            ("%4g", None),
            ("%+4", None),
            ("%C3", None),
        ] {
            assert_eq!(read(text).as_deref(), expected, "{text}");
        }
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
                format!("{number}#"),
                format!("+61{number}%23;user=phone"),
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
            "00", "00000", "0001", "1000", "1060", "10", "9110", "101", "*000", "#000", "000##",
            "000*", "000#1", "61000", "+000", "+610", "+61", "+6100", "+6161000", "+44999",
            "131106",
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

    fn read(dialled: &str) -> Option<String> {
        let number = FullNumber::read(&Dialled::parse(dialled).unwrap(), "07");
        number.map(|number| number.to_string())
    }

    fn from_line(sent: &str) -> Option<String> {
        let number = FullNumber::from_line(&Dialled::parse(sent).unwrap(), "07");
        number.map(|number| number.to_string())
    }

    const SHARED: Place = Place::Home(NumberKind::Shared);
    const FREE: Place = Place::Home(NumberKind::Free);

    /// ID3. The second one of each row is what people in Australia dial.
    #[test]
    fn every_form_of_a_full_number() {
        let new_zealand = Place::Overseas(CountryCode::parse("NZ").unwrap());
        for (full, national, more, place) in [
            (
                "+61733334444",
                "0733334444",
                &[
                    "+61 (0)7 3333 4444",
                    "%2B61 7 3333 4444",
                    "(07) 3333-4444",
                    "0011 61 7 3333 4444",
                    "0011 61 07 3333 4444",
                    "3333 4444",
                ][..],
                Place::Home(NumberKind::Landline),
            ),
            (
                "+61412345678",
                "0412345678",
                &["+61 0412 345 678", "0011 61 412 345 678"],
                Place::Home(NumberKind::Mobile),
            ),
            ("+61131234", "131234", &["13 12 34"], SHARED),
            ("+611300333444", "1300333444", &["1300 333 444"], SHARED),
            ("+611800333444", "1800333444", &["1800 333 444"], FREE),
            ("+611802333", "1802333", &["180 2333"], FREE),
            ("+611900333444", "1900333444", &[], Place::Closed),
            ("+61145333444", "0145333444", &[], Place::Closed),
            (
                "+6433334444",
                "00116433334444",
                &["0011 64 3 333 4444"],
                new_zealand,
            ),
            ("+870773333444", "0011870773333444", &[], Place::Closed),
        ] {
            for form in [full, national].iter().chain(more) {
                assert_eq!(read(form).as_deref(), Some(full), "{form}");
                assert_eq!(from_line(form).as_deref(), Some(full), "{form}");
            }
            let number = FullNumber::parse(full).unwrap();
            assert_eq!(number.national(), national);
            assert_eq!(number.place(), place, "{full}");
            assert_eq!(Dialled::from(&number).as_str(), full);
            let without_zero = number.national_without_zero();
            assert_eq!(from_line(&without_zero).as_deref(), Some(full));
        }
    }

    #[test]
    fn a_line_can_leave_out_the_zero() {
        for (full, sent) in [
            ("+61733334444", "733334444"),
            ("+61412345678", "412345678"),
            ("+61145333444", "145333444"),
        ] {
            assert_eq!(from_line(sent).as_deref(), Some(full));
            assert_eq!(read(sent), None, "{sent}");
            let number = FullNumber::parse(full).unwrap();
            assert_eq!(number.national_without_zero(), sent);
        }
        // These have no 0 in front, or more than that.
        for (full, sent) in [
            ("+61131234", "131234"),
            ("+611300333444", "1300333444"),
            ("+611800333444", "1800333444"),
            ("+611802333", "1802333"),
            ("+6433334444", "00116433334444"),
        ] {
            let number = FullNumber::parse(full).unwrap();
            assert_eq!(number.national_without_zero(), sent);
        }
    }

    #[test]
    fn a_line_can_leave_out_the_plus() {
        for (sent, full) in [
            ("61733334444", "+61733334444"),
            ("61412345678", "+61412345678"),
            ("611300333444", "+611300333444"),
            ("611800333444", "+611800333444"),
        ] {
            assert_eq!(from_line(sent).as_deref(), Some(full));
            assert_eq!(read(sent), None, "{sent}");
        }
        // Of other countries as well, if they have ten digits or more.
        for (sent, full) in [
            ("6433334444", "+6433334444"),
            ("447911123456", "+447911123456"),
            ("12125550123", "+12125550123"),
        ] {
            assert_eq!(from_line(sent).as_deref(), Some(full));
            assert_eq!(read(sent), None, "{sent}");
        }
        // One of ours that is too long or too short is no number, and no other country begins with 1.
        for sent in ["6173333444", "617333344445", "1234567890", "123456789012"] {
            assert_eq!(from_line(sent), None, "{sent}");
        }
        // Eight digits are always a number nearby.
        assert_eq!(from_line("61131234").as_deref(), Some("+61761131234"));
        assert_eq!(read("61131234").as_deref(), Some("+61761131234"));
    }

    #[test]
    fn a_number_nearby_belongs_to_the_office() {
        let nearby = Dialled::parse("33334444").unwrap();
        for (area_code, full) in [
            ("02", "+61233334444"),
            ("03", "+61333334444"),
            ("08", "+61833334444"),
        ] {
            let number = FullNumber::read(&nearby, area_code).unwrap();
            assert_eq!(number.as_str(), full);
            assert_eq!(FullNumber::from_line(&nearby, area_code), Some(number));
        }
        for bad in ["", "7", "0"] {
            assert_eq!(FullNumber::read(&nearby, bad), None, "{bad}");
        }
    }

    #[test]
    fn what_is_no_full_number() {
        for number in [
            "101",
            "*97",
            "#",
            "+",
            "0",
            "0011",
            "001",
            "131234#",
            "13123",
            "1312345",
            "130033344",
            "123456",
            "1234567890",
            "11333444",
            "3333444",
            "073333444",
            "33334444*",
            "07333344445",
            "07*3334444",
            "0033334444",
            "+6173333",
            "+1234567890123456",
            "+0733334444",
            "0011 0 7 3333 4444",
            "+61 0 0 7333 4444",
            "00110000",
        ] {
            assert_eq!(read(number), None, "{number}");
            assert_eq!(from_line(number), None, "{number}");
        }
        for number in EMERGENCY_NUMBERS {
            for begins in ["", "+", "+61", "+610", "0011", "001161", "61"] {
                let number = format!("{begins}{number}");
                assert_eq!(read(&number), None, "{number}");
                assert_eq!(from_line(&number), None, "{number}");
            }
        }
    }

    #[test]
    fn a_full_number_has_one_form() {
        for good in ["+61131234", "+123456789012345", "+61733334444"] {
            let number = FullNumber::parse(good).unwrap();
            let json = serde_json::to_string(&number).unwrap();
            assert_eq!(json, format!("\"{good}\""));
            assert_eq!(serde_json::from_str::<FullNumber>(&json).unwrap(), number);
        }
        for bad in [
            "",
            "+",
            "61733334444",
            "0733334444",
            "+6173333",
            "+1234567890123456",
            "+610733334444",
            "+0733334444",
            "+61 7 3333 4444",
            "+6173333444a",
            "++61733334444",
            "+６１733334444",
        ] {
            let error = FullNumber::parse(bad).unwrap_err();
            assert_eq!(error.code, "invalid_full_number", "{bad}");
            assert!(serde_json::from_value::<FullNumber>(bad.into()).is_err());
        }
    }

    #[test]
    fn numbers_that_can_be_shown() {
        for (number, can_be_shown) in [
            ("+61733334444", true),
            ("+61412345678", true),
            ("+6433334444", true),
            ("+61131234", false),
            ("+611300333444", false),
            ("+611800333444", false),
            ("+611900333444", false),
        ] {
            let number = FullNumber::parse(number).unwrap();
            assert_eq!(number.can_be_shown(), can_be_shown, "{number}");
        }
    }

    #[test]
    fn countries() {
        for good in ["NZ", "AA", "ZZ"] {
            let country = CountryCode::parse(good).unwrap();
            assert_eq!(country.to_string(), good);
            assert_eq!(format!("{country:?}"), format!("CountryCode({good})"));
            let json = serde_json::to_string(&country).unwrap();
            assert_eq!(json, format!("\"{good}\""));
            assert_eq!(serde_json::from_str::<CountryCode>(&json).unwrap(), country);
        }
        for bad in ["", "N", "NZL", "nz", "N1", "N ", "É"] {
            assert!(CountryCode::parse(bad).is_err(), "{bad}");
            assert!(serde_json::from_value::<CountryCode>(bad.into()).is_err());
        }
    }

    proptest! {
        #[test]
        fn whatever_somebody_dials_becomes_one_form_or_nothing(
            number in "(\\+|0011|\\+61|61|0|1[389])?[0-9*#]{0,16}",
        ) {
            let dialled = Dialled::parse(&number);
            prop_assume!(dialled.is_some());
            let dialled = dialled.unwrap();
            for full in [
                FullNumber::read(&dialled, "07"),
                FullNumber::from_line(&dialled, "07"),
            ] {
                let Some(full) = full else { continue };
                prop_assert_eq!(FullNumber::parse(full.as_str()), Ok(full.clone()));
                // The forms that a line can be sent lead back to it. Not every number of a country
                // is as long as those that people can dial.
                let again = FullNumber::read(&Dialled::from(&full), "07");
                prop_assert_eq!(again.as_ref(), Some(&full));
                if full.place() != Place::Closed {
                    let national = Dialled::parse(&full.national()).unwrap();
                    let again = FullNumber::read(&national, "02");
                    prop_assert_eq!(again.as_ref(), Some(&full));
                    let without_zero = Dialled::parse(&full.national_without_zero()).unwrap();
                    prop_assert_eq!(FullNumber::from_line(&without_zero, "02"), Some(full));
                }
            }
        }
    }

    #[test]
    fn json_is_checked() {
        assert!(serde_json::from_str::<Dialled>("\"101a\"").is_err());
        assert!(serde_json::from_str::<Dialled>("101").is_err());
    }
}
