//! The only code that writes Asterisk configuration.
//!
//! A value is built from parts. `Fixed` parts are written in this source code. `Text` parts come
//! from data and are held to a short list of characters, none of which means anything to
//! Asterisk. The types in `types` already keep those characters out: this is a second lock on the
//! same door, because one line break in the wrong place could add settings of its own.

use std::fmt::Write;

use thiserror::Error;
use unicode_normalization::char::is_combining_mark;

/// Asterisk skips a line of 8191 bytes or more. It logs a warning and carries on without it.
const MAX_LINE: usize = 8000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum Refused {
    /// The text itself is left out: it may be a secret, and it may damage a log.
    #[error("a character that is not allowed in Asterisk configuration (U+{:04X})", *.0 as u32)]
    Character(char),
    #[error("an empty value")]
    Empty,
    #[error("a space at the start or end, which Asterisk would remove")]
    OuterSpace,
    #[error("a line longer than Asterisk can read")]
    TooLong,
}

#[derive(Debug, Clone, Copy)]
pub enum Part<'a> {
    Fixed(&'static str),
    Text(&'a str),
}

/// The sections in `pjsip.conf` that generated sections build on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Template {
    EndpointDesk,
    EndpointMobile,
    AuthBase,
    AorBase,
}

impl Template {
    fn name(self) -> &'static str {
        match self {
            Self::EndpointDesk => "endpoint-desk",
            Self::EndpointMobile => "endpoint-mobile",
            Self::AuthBase => "auth-base",
            Self::AorBase => "aor-base",
        }
    }
}

#[derive(Debug)]
pub struct ConfFile {
    text: String,
}

impl ConfFile {
    pub fn new() -> Self {
        Self {
            text: "; Written by the Rusterisk server. Changes made here are lost.\n".into(),
        }
    }

    pub fn section(&mut self, name: &str, template: Option<Template>) -> Result<(), Refused> {
        check(name)?;
        if let Some(c) = name.chars().find(|c| !c.is_ascii_alphanumeric()) {
            return Err(Refused::Character(c));
        }
        let mut line = format!("[{name}]");
        if let Some(template) = template {
            // Writing to a String cannot fail.
            let _ = write!(line, "({})", template.name());
        }
        self.text.push('\n');
        self.push(&line)
    }

    pub fn set(&mut self, key: &'static str, value: &[Part<'_>]) -> Result<(), Refused> {
        let mut line = format!("{key}=");
        for part in value {
            match part {
                Part::Fixed(text) => line.push_str(text),
                Part::Text(text) => {
                    check(text)?;
                    line.push_str(text);
                }
            }
        }
        self.push(&line)
    }

    pub fn finish(self) -> String {
        self.text
    }

    fn push(&mut self, line: &str) -> Result<(), Refused> {
        if line.len() > MAX_LINE {
            return Err(Refused::TooLong);
        }
        self.text.push_str(line);
        self.text.push('\n');
        Ok(())
    }
}

impl Default for ConfFile {
    fn default() -> Self {
        Self::new()
    }
}

/// Allows what is known to be harmless, rather than listing what is known to be harmful.
fn check(text: &str) -> Result<(), Refused> {
    let harmless = |c: &char| {
        c.is_alphabetic()
            || is_combining_mark(*c)
            || c.is_ascii_digit()
            || matches!(c, ' ' | '.' | '\'' | '-')
    };
    if text.is_empty() {
        return Err(Refused::Empty);
    }
    if let Some(c) = text.chars().find(|c| !harmless(c)) {
        return Err(Refused::Character(c));
    }
    if text.starts_with(' ') || text.ends_with(' ') {
        return Err(Refused::OuterSpace);
    }
    Ok(())
}

/// Reads configuration the way Asterisk does, including the parts an attacker would want.
#[cfg(test)]
pub mod reader {
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Section {
        pub name: String,
        pub template: Option<String>,
        pub values: Vec<(String, String)>,
    }

    impl Section {
        pub fn get(&self, key: &str) -> &str {
            let mut found = self.values.iter().filter(|(name, _)| name == key);
            let value = &found.next().unwrap_or_else(|| panic!("no {key}")).1;
            assert!(found.next().is_none(), "{key} is set twice");
            value
        }
    }

    pub fn read(text: &str) -> Vec<Section> {
        let mut sections: Vec<Section> = Vec::new();
        for line in text.split(['\n', '\r', '\0']) {
            assert!(line.len() < 8191, "Asterisk would skip this line");
            // A comment starts at any semicolon that is not escaped.
            let mut end = line.len();
            for (at, _) in line.match_indices(';') {
                if !line[..at].ends_with('\\') {
                    end = at;
                    break;
                }
            }
            let line = line[..end].trim_matches(|c: char| c.is_ascii_whitespace() || c == '\u{b}');
            if line.is_empty() {
                continue;
            }
            assert!(!line.starts_with('#'), "a directive: {line:?}");
            if let Some(rest) = line.strip_prefix('[') {
                let (name, rest) = rest.split_once(']').expect("a closed section name");
                sections.push(Section {
                    name: name.into(),
                    template: rest
                        .strip_prefix('(')
                        .map(|t| t.strip_suffix(')').expect("a closed template").into()),
                    values: Vec::new(),
                });
            } else {
                let (key, value) = line.split_once('=').expect("key=value");
                let section = sections.last_mut().expect("a section first");
                section.values.push((
                    key.trim().into(),
                    value.trim_start_matches('>').trim().into(),
                ));
            }
        }
        sections
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn writes_what_asterisk_expects() {
        let mut file = ConfFile::new();
        file.section("d1", Some(Template::EndpointDesk)).unwrap();
        file.set("type", &[Part::Fixed("endpoint")]).unwrap();
        file.set(
            "callerid",
            &[
                Part::Fixed("\""),
                Part::Text("O'Brien"),
                Part::Fixed("\" <"),
                Part::Text("101"),
                Part::Fixed(">"),
            ],
        )
        .unwrap();
        assert_eq!(
            file.finish(),
            "; Written by the Rusterisk server. Changes made here are lost.\n\n\
             [d1](endpoint-desk)\ntype=endpoint\ncallerid=\"O'Brien\" <101>\n"
        );
    }

    #[test]
    fn every_character_with_a_meaning_is_refused() {
        for c in
            ";[](){}<>\"\\=#$&|,:+!@%^*~`/?_\n\r\t\0\u{b}\u{7f}\u{85}\u{a0}\u{2028}\u{feff}".chars()
        {
            for text in [
                format!("{c}"),
                format!("a{c}"),
                format!("{c}a"),
                format!("a{c}b"),
            ] {
                let mut file = ConfFile::new();
                let before = file.text.clone();
                assert_eq!(
                    file.set("name", &[Part::Text(&text)]),
                    Err(Refused::Character(c))
                );
                assert_eq!(file.section(&text, None), Err(Refused::Character(c)));
                assert_eq!(file.text, before, "a refused value leaves no trace");
            }
        }
    }

    #[test]
    fn values_that_asterisk_would_change_are_refused() {
        let mut file = ConfFile::new();
        assert_eq!(file.set("a", &[Part::Text("")]), Err(Refused::Empty));
        assert_eq!(file.set("a", &[Part::Text(" a")]), Err(Refused::OuterSpace));
        assert_eq!(file.set("a", &[Part::Text("a ")]), Err(Refused::OuterSpace));
        let long = "a".repeat(MAX_LINE);
        assert_eq!(file.set("a", &[Part::Text(&long)]), Err(Refused::TooLong));
    }

    #[test]
    fn a_refusal_does_not_repeat_the_text() {
        let error = check("hunter2\n").unwrap_err();
        assert!(error.to_string().ends_with("(U+000A)"));
        assert!(!error.to_string().contains("hunter2"));
    }

    /// Mostly the characters that matter, so that the search does not waste its time.
    fn hostile() -> impl Strategy<Value = String> {
        proptest::collection::vec(
            prop_oneof![
                3 => proptest::sample::select(
                    "\r\n\0\t ;[](){}<>\"'\\=#$&|,:->.aZ9é\u{85}\u{2028}".chars().collect::<Vec<_>>()
                ),
                1 => any::<char>(),
            ],
            0..30,
        )
        .prop_map(|chars| chars.into_iter().collect())
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

        /// Whatever goes in, Asterisk reads back exactly that, or it was refused.
        #[test]
        fn text_is_refused_or_read_back_unchanged(
            section in prop_oneof![hostile(), "[a-z0-9]{1,8}"],
            values in proptest::collection::vec(prop_oneof![hostile(), "[a-zA-Z .'-]{1,8}"], 0..5),
        ) {
            let mut file = ConfFile::new();
            file.section("first", None).unwrap();
            let mut expected = Vec::new();
            let mut names = vec!["first".to_owned()];
            if file.section(&section, None).is_ok() {
                names.push(section);
            }
            for value in values {
                if file.set("quoted", &[Part::Fixed("\""), Part::Text(&value), Part::Fixed("\"")]).is_ok() {
                    expected.push(("quoted".to_owned(), format!("\"{value}\"")));
                }
                if file.set("plain", &[Part::Text(&value)]).is_ok() {
                    expected.push(("plain".to_owned(), value));
                }
            }
            let read = reader::read(&file.finish());
            prop_assert_eq!(read.iter().map(|s| s.name.clone()).collect::<Vec<_>>(), names);
            prop_assert_eq!(&read.last().unwrap().values, &expected);
        }
    }
}
