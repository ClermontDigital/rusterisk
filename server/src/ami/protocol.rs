//! The part of AMI's wire format that we need. A message is lines of `Name: value`, ended by an
//! empty line.

use thiserror::Error;

/// More than any answer to what we ask. A peer that sends more is not a working Asterisk.
const MAX_MESSAGE: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Module {
    Pjsip,
    /// Not used yet: no mailboxes are generated so far.
    Voicemail,
}

impl Module {
    pub fn name(self) -> &'static str {
        match self {
            Self::Pjsip => "res_pjsip.so",
            Self::Voicemail => "app_voicemail.so",
        }
    }
}

/// Everything this service can ask of Asterisk.
#[derive(Debug)]
pub enum Action<'a> {
    Login {
        username: &'static str,
        secret: &'a HeaderValue,
    },
    Ping,
    Reload(Module),
}

/// Text that is safe after `Name: `. A line break here would start a header, or a whole action,
/// of the sender's choice.
#[derive(Clone, PartialEq, Eq)]
pub struct HeaderValue(String);

#[derive(Debug, PartialEq, Eq, Error)]
#[error("a control character cannot be part of an AMI message")]
pub struct UnsafeHeader;

impl HeaderValue {
    pub fn new(text: &str) -> Result<Self, UnsafeHeader> {
        if text.chars().any(char::is_control) {
            Err(UnsafeHeader)
        } else {
            Ok(Self(text.to_owned()))
        }
    }
}

/// The only value we send that is not a constant is a secret.
impl std::fmt::Debug for HeaderValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HeaderValue(hidden)")
    }
}

/// Values that can follow a header name: checked ones, and text from this source code.
trait SafeText {
    fn text(&self) -> &str;
}

impl SafeText for HeaderValue {
    fn text(&self) -> &str {
        &self.0
    }
}

impl SafeText for &'static str {
    fn text(&self) -> &str {
        self
    }
}

impl Action<'_> {
    pub fn encode(&self, id: u64) -> Vec<u8> {
        let id = HeaderValue(id.to_string());
        let mut out = String::new();
        let mut header = |name: &'static str, value: &dyn SafeText| {
            out.push_str(name);
            out.push_str(": ");
            out.push_str(value.text());
            out.push_str("\r\n");
        };
        match self {
            Self::Login { username, secret } => {
                header("Action", &"Login");
                header("ActionID", &id);
                header("Username", username);
                header("Secret", *secret);
                // Nothing reads events yet.
                header("Events", &"off");
            }
            Self::Ping => {
                header("Action", &"Ping");
                header("ActionID", &id);
            }
            Self::Reload(module) => {
                header("Action", &"Reload");
                header("ActionID", &id);
                header("Module", &module.name());
            }
        }
        out.push_str("\r\n");
        out.into_bytes()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    headers: Vec<(String, String)>,
}

impl Message {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

#[derive(Debug, PartialEq, Eq, Error)]
#[error("a message longer than {MAX_MESSAGE} bytes")]
pub struct MessageTooLong;

/// Turns bytes from the network into messages, and never holds more than `MAX_MESSAGE` of them.
#[derive(Debug, Default)]
pub struct Decoder {
    buffer: Vec<u8>,
    /// How much of the buffer is known not to hold the end of the message.
    searched: usize,
}

impl Decoder {
    pub fn push(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    /// The greeting is a single line, unlike everything after it.
    pub fn line(&mut self) -> Result<Option<String>, MessageTooLong> {
        Ok(self.take_until(b"\r\n")?.map(|line| lossy(&line)))
    }

    pub fn message(&mut self) -> Result<Option<Message>, MessageTooLong> {
        let Some(bytes) = self.take_until(b"\r\n\r\n")? else {
            return Ok(None);
        };
        let headers = lossy(&bytes)
            .split("\r\n")
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
            .collect();
        Ok(Some(Message { headers }))
    }

    fn take_until(&mut self, end: &[u8]) -> Result<Option<Vec<u8>>, MessageTooLong> {
        let found = self.buffer[self.searched..]
            .windows(end.len())
            .position(|window| window == end)
            .map(|at| at + self.searched);
        match found {
            Some(at) if at <= MAX_MESSAGE => {
                let mut taken: Vec<u8> = self.buffer.drain(..at + end.len()).collect();
                taken.truncate(at);
                self.searched = 0;
                Ok(Some(taken))
            }
            None if self.buffer.len() <= MAX_MESSAGE => {
                // The end may be split between what is here and what comes next.
                self.searched = (self.buffer.len() + 1).saturating_sub(end.len());
                Ok(None)
            }
            _ => Err(MessageTooLong),
        }
    }
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn actions_on_the_wire() {
        let secret = HeaderValue::new("s3cret").unwrap();
        let login = Action::Login {
            username: "rusterisk",
            secret: &secret,
        };
        assert_eq!(
            String::from_utf8(login.encode(1)).unwrap(),
            "Action: Login\r\nActionID: 1\r\nUsername: rusterisk\r\nSecret: s3cret\r\n\
             Events: off\r\n\r\n"
        );
        assert_eq!(
            Action::Reload(Module::Pjsip).encode(2),
            b"Action: Reload\r\nActionID: 2\r\nModule: res_pjsip.so\r\n\r\n"
        );
        assert_eq!(
            Action::Reload(Module::Voicemail).encode(3),
            b"Action: Reload\r\nActionID: 3\r\nModule: app_voicemail.so\r\n\r\n"
        );
        assert_eq!(
            Action::Ping.encode(4),
            b"Action: Ping\r\nActionID: 4\r\n\r\n"
        );
        assert!(!format!("{login:?}").contains("s3cret"));
    }

    #[test]
    fn headers_cannot_be_injected() {
        for text in [
            "x\r\nAction: Originate",
            "x\nAction: Originate",
            "x\rAction: Originate",
            "x\r\n\r\n",
            "x\0",
            "x\u{85}",
        ] {
            assert_eq!(HeaderValue::new(text), Err(UnsafeHeader), "{text:?}");
        }
    }

    #[test]
    fn messages_are_read_across_any_split() {
        let input =
            b"Hello/1.0\r\nResponse: Success\r\nMessage: a: b\r\nodd\r\n\r\nEvent: X\r\n\r\n";
        for size in 1..input.len() {
            let mut decoder = Decoder::default();
            let mut greeting = None;
            let mut messages = Vec::new();
            for chunk in input.chunks(size) {
                decoder.push(chunk);
                if greeting.is_none() {
                    greeting = decoder.line().unwrap();
                }
                while greeting.is_some()
                    && let Some(message) = decoder.message().unwrap()
                {
                    messages.push(message);
                }
            }
            assert_eq!(greeting.as_deref(), Some("Hello/1.0"));
            assert_eq!(messages.len(), 2, "chunks of {size}");
            assert_eq!(messages[0].get("response"), Some("Success"));
            assert_eq!(messages[0].get("Message"), Some("a: b"));
            assert_eq!(messages[1].get("Event"), Some("X"));
        }
    }

    #[test]
    fn endless_input_is_an_error() {
        let mut decoder = Decoder::default();
        for _ in 0..MAX_MESSAGE / 1024 {
            decoder.push(&[b'a'; 1024]);
            assert_eq!(decoder.message(), Ok(None));
        }
        decoder.push(b"a");
        assert_eq!(decoder.message(), Err(MessageTooLong));
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

        /// Any value that is accepted arrives as one header of one message.
        #[test]
        fn a_value_stays_in_its_header(text in "\\PC*|[a-z\r\n: ]{0,20}") {
            let Ok(secret) = HeaderValue::new(&text) else { return Ok(()) };
            let sent = Action::Login { username: "u", secret: &secret }.encode(1);
            let mut decoder = Decoder::default();
            decoder.push(&sent);
            let message = decoder.message().unwrap().unwrap();
            prop_assert_eq!(message.headers.len(), 5);
            prop_assert_eq!(message.get("Secret"), Some(text.trim()));
            prop_assert_eq!(decoder.message(), Ok(None));
            prop_assert!(decoder.buffer.is_empty());
        }

        #[test]
        fn garbage_does_not_panic(bytes in proptest::collection::vec(any::<u8>(), 0..300)) {
            let mut decoder = Decoder::default();
            decoder.push(&bytes);
            let _ = decoder.line();
            while let Ok(Some(_)) = decoder.message() {}
        }
    }
}
