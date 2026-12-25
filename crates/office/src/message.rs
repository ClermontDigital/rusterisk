//! SIP messages as a phone sees them. Written from RFC 3261 and on its own, not with a part of
//! `crates/sip`, because otherwise both sides could share a mistake.

use std::fmt::Write;

/// What every branch has to begin with (8.1.1.7).
pub const COOKIE: &str = "z9hG4bK";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Start {
    Request { method: String, uri: String },
    Reply { code: u16, reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub start: Start,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Message {
    pub fn request(method: &str, uri: &str) -> Self {
        let (method, uri) = (method.into(), uri.into());
        Self {
            start: Start::Request { method, uri },
            headers: Vec::new(),
            body: String::new(),
        }
    }

    pub fn with(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// A reply takes these from its request, unchanged (8.2.6.2).
    pub fn reply(&self, code: u16, reason: &str) -> Self {
        let kept = ["Via", "From", "To", "Call-ID", "CSeq"];
        let is_kept = |name: &str| kept.iter().any(|kept| kept.eq_ignore_ascii_case(name));
        let headers = self.headers.iter().filter(|(name, _)| is_kept(name));
        Self {
            start: Start::Reply {
                code,
                reason: reason.into(),
            },
            headers: headers.cloned().collect(),
            body: String::new(),
        }
    }

    pub fn write(&self) -> Vec<u8> {
        let mut text = match &self.start {
            Start::Request { method, uri } => format!("{method} {uri} SIP/2.0\r\n"),
            Start::Reply { code, reason } => format!("SIP/2.0 {code} {reason}\r\n"),
        };
        for (name, value) in &self.headers {
            let _ = write!(text, "{name}: {value}\r\n");
        }
        if !self.body.is_empty() && self.get("Content-Type").is_none() {
            text.push_str("Content-Type: application/sdp\r\n");
        }
        let _ = write!(text, "Content-Length: {}\r\n\r\n", self.body.len());
        text.push_str(&self.body);
        text.into_bytes()
    }

    /// Reads what the system under test has written. It is strict: whatever the RFC forbids, or
    /// what an old phone may not understand, is an error.
    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        let mut message = Self::read_any(bytes)?;
        message.check()?;
        // `write` adds these by itself.
        message
            .headers
            .retain(|(name, _)| !["Content-Length", "Content-Type"].contains(&name.as_str()));
        Ok(message)
    }

    /// Reads what a phone has written. It may do rare things.
    pub fn read_any(bytes: &[u8]) -> Result<Self, String> {
        let text = std::str::from_utf8(bytes).map_err(|e| format!("not UTF-8: {e}"))?;
        let (head, body) = text.split_once("\r\n\r\n").ok_or("no empty line")?;
        let mut lines = head.split("\r\n");
        let first = lines.next().unwrap_or_default();
        if head.replace("\r\n", "").contains(['\r', '\n', '\0']) {
            return Err("a lone line break or a zero in the head".into());
        }
        let mut headers = Vec::new();
        for line in lines {
            let (name, value) = line.split_once(':').ok_or(format!("no header: {line}"))?;
            let is_name = |b: u8| b.is_ascii_alphanumeric() || b"-.!%*_+`'~".contains(&b);
            if name.is_empty() || !name.bytes().all(is_name) {
                return Err(format!(
                    "no name of a header, or continued from above: {line:?}"
                ));
            }
            headers.push((full_name(name).into(), value.trim().into()));
        }
        Ok(Self {
            start: Self::read_start(first)?,
            headers,
            body: body.into(),
        })
    }

    fn read_start(line: &str) -> Result<Start, String> {
        let bad = format!("a wrong first line: {line:?}");
        let parts: Vec<&str> = line.splitn(3, ' ').collect();
        match *parts {
            ["SIP/2.0", code, reason] => {
                let code = code.parse().map_err(|_| bad.clone())?;
                let reason = reason.into();
                let is_code = (100..700).contains(&code);
                is_code.then_some(Start::Reply { code, reason }).ok_or(bad)
            }
            [method, uri, "SIP/2.0"] => Ok(Start::Request {
                method: method.into(),
                uri: uri.into(),
            }),
            _ => Err(bad),
        }
    }

    /// What every message must have (8.1.1), each of these exactly once.
    fn check(&self) -> Result<(), String> {
        for name in ["Via", "From", "To", "Call-ID", "CSeq", "Content-Length"] {
            let found = self.all(name).count();
            // We send one Via, so an answer has one, and nobody is in front of a request.
            if found != 1 {
                return Err(format!("{found} times {name}"));
            }
        }
        for name in ["Contact", "Max-Forwards", "Content-Type", "Expires"] {
            if self.all(name).count() > 1 {
                return Err(format!("{name} more than once"));
            }
        }
        if self.get("Content-Length") != Some(&self.body.len().to_string()) {
            return Err(format!("a body of {} bytes", self.body.len()));
        }
        let of_the_body = match self.method() {
            // What became of a transfer is the first line of a reply (RFC 3515, 2.4.5).
            "NOTIFY" => "message/sipfrag;version=2.0",
            _ => "application/sdp",
        };
        if !self.body.is_empty() && self.get("Content-Type") != Some(of_the_body) {
            return Err("a body without its type".into());
        }
        let branch = self.branch().ok_or("no branch in Via")?;
        if !branch.starts_with(COOKIE) || branch.len() == COOKIE.len() {
            return Err(format!("the branch {branch}"));
        }
        if tag(self.need("From")).is_none() {
            return Err("no tag in From".into());
        }
        let (number, method) = self.cseq().ok_or("a wrong CSeq")?;
        if number >= 1 << 31 {
            return Err(format!("the number {number} in CSeq"));
        }
        match &self.start {
            Start::Request {
                method: wanted,
                uri,
            } => {
                if method != wanted {
                    return Err(format!("CSeq is about {method}"));
                }
                if !uri.starts_with("sip:") {
                    return Err(format!("a request for {uri}"));
                }
                let forwards = self.get("Max-Forwards").and_then(|n| n.parse::<u8>().ok());
                if forwards.is_none_or(|n| n == 0) {
                    return Err("Max-Forwards is missing or used up".into());
                }
                if ["INVITE", "NOTIFY"].contains(&method) && self.get("Contact").is_none() {
                    return Err(format!("{method} without Contact"));
                }
            }
            Start::Reply { code, .. } => {
                if *code > 100 && tag(self.need("To")).is_none() {
                    return Err("no tag in To".into());
                }
                let has_to_say_where = ["INVITE", "REFER"].contains(&method) && *code / 100 == 2;
                if has_to_say_where && self.get("Contact").is_none() {
                    return Err(format!("{code} for {method} without Contact"));
                }
            }
        }
        Ok(())
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        let of_that_name = |(is, _): &&(String, String)| is.eq_ignore_ascii_case(name);
        self.headers
            .iter()
            .filter(of_that_name)
            .map(|(_, value)| value.as_str())
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        let mut found = self
            .headers
            .iter()
            .filter(|(is, _)| is.eq_ignore_ascii_case(name));
        found.next().map(|(_, value)| value.as_str())
    }

    /// One of the headers that `check` has seen.
    pub fn need(&self, name: &str) -> &str {
        self.get(name).unwrap_or_default()
    }

    pub fn method(&self) -> &str {
        match &self.start {
            Start::Request { method, .. } => method,
            Start::Reply { .. } => self.cseq().map_or("", |(_, method)| method),
        }
    }

    pub fn cseq(&self) -> Option<(u64, &str)> {
        let (number, method) = self.get("CSeq")?.split_once(' ')?;
        Some((number.parse().ok()?, method))
    }

    /// The same for an `INVITE`, its replies and its `ACK`, and for a `BYE` or a `REFER` and its
    /// reply.
    pub fn handshake(&self) -> Option<String> {
        let (number, method) = self.cseq()?;
        let method = match method {
            "ACK" => "INVITE",
            "INVITE" | "BYE" | "REFER" => method,
            _ => return None,
        };
        Some(format!("{method} {number} of {}", self.need("Call-ID")))
    }

    pub fn branch(&self) -> Option<&str> {
        parameter(self.get("Via")?, "branch")
    }

    /// For the log of a test.
    pub fn summary(&self) -> String {
        let first = match &self.start {
            Start::Request { method, uri } => format!("{method} {uri}"),
            Start::Reply { code, reason } => format!("{code} {reason}"),
        };
        let (cseq, call) = (self.need("CSeq"), self.need("Call-ID"));
        let call: String = call.chars().take(8).collect();
        format!(
            "{first} (CSeq {cseq}, call {call}, {} bytes)",
            self.body.len()
        )
    }
}

/// The long name for each short one (7.3.3).
fn full_name(name: &str) -> &str {
    match name.to_ascii_lowercase().as_str() {
        "i" => "Call-ID",
        "m" => "Contact",
        "f" => "From",
        "t" => "To",
        "v" => "Via",
        "l" => "Content-Length",
        "c" => "Content-Type",
        "k" => "Supported",
        _ => name,
    }
}

/// `branch` of `SIP/2.0/UDP 192.168.1.2;branch=x`, or `tag` of `"A;b" <sip:a@b;c>;tag=x`.
pub fn parameter<'a>(value: &'a str, name: &str) -> Option<&'a str> {
    let after = value.rsplit_once('>').map_or(value, |(_, after)| after);
    let mut parts = after.split(';').skip(1).filter_map(|p| p.split_once('='));
    let found = parts.find(|(is, _)| is.trim().eq_ignore_ascii_case(name));
    found.map(|(_, value)| value.trim())
}

pub fn tag(value: &str) -> Option<&str> {
    parameter(value, "tag").filter(|tag| !tag.is_empty())
}

/// The address in `"Name" <sip:a@b>;tag=x`, or in `sip:a@b;tag=x`.
pub fn address(value: &str) -> &str {
    let inside = value
        .split_once('<')
        .and_then(|(_, rest)| rest.split_once('>'));
    let bare = || value.split(';').next().unwrap_or_default().trim();
    inside.map_or_else(bare, |(address, _)| address)
}

/// `realm` of `Digest realm="x, y", nonce="z"`.
pub fn in_challenge(value: &str, name: &str) -> Option<String> {
    let mut rest = value.strip_prefix("Digest ")?;
    loop {
        let (is, after) = rest.split_once('=')?;
        let (found, next) = match after.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"')?,
            None => after.split_once(',').map_or((after, ""), |(v, _)| {
                (v, after.get(v.len()..).unwrap_or_default())
            }),
        };
        if is.trim().eq_ignore_ascii_case(name) {
            return Some(found.into());
        }
        rest = next.trim_start_matches([',', ' ']);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INVITE: &str = "INVITE sip:d1@192.168.1.101:5060;ob SIP/2.0\r\n\
        Via: SIP/2.0/UDP 192.168.1.2:5060;branch=z9hG4bKa;rport\r\n\
        Max-Forwards: 70\r\n\
        f: \"Zo; tag=no\" <sip:101@192.168.1.2;tag=no>;tag=one\r\n\
        To: <sip:102@192.168.1.2>\r\n\
        Call-ID: abc\r\n\
        CSeq: 1 INVITE\r\n\
        Contact: <sip:192.168.1.2:5060>\r\n\
        Content-Length: 0\r\n\r\n";

    #[test]
    fn reads_what_it_should() {
        let message = Message::read(INVITE.as_bytes()).unwrap();
        assert_eq!(message.method(), "INVITE");
        assert_eq!(message.branch(), Some("z9hG4bKa"));
        assert_eq!(tag(message.need("from")), Some("one"));
        assert_eq!(address(message.need("From")), "sip:101@192.168.1.2;tag=no");
        assert_eq!(message.cseq(), Some((1, "INVITE")));
        assert_eq!(Message::read(&message.write()).unwrap(), message);
        assert_eq!(tag("sip:101@192.168.1.2;tag=x"), Some("x"));
    }

    #[test]
    fn refuses_what_a_phone_could_not_use() {
        for (from, to) in [
            ("Max-Forwards: 70\r\n", ""),
            ("z9hG4bKa", "a"),
            (";tag=one", ""),
            ("Content-Length: 0", "Content-Length: 1"),
            ("Content-Length: 0\r\n", ""),
            ("1 INVITE", "1 BYE"),
            ("1 INVITE", "4294967296 INVITE"),
            ("Call-ID: abc\r\n", "Call-ID: abc\r\ni: abc\r\n"),
            ("To: ", " To: "),
            ("Contact: <sip:192.168.1.2:5060>\r\n", ""),
            ("Call-ID: abc", "Call-ID: abc\ndef"),
            ("SIP/2.0\r\nVia", "SIP/3.0\r\nVia"),
        ] {
            let wrong = INVITE.replacen(from, to, 1);
            assert_ne!(wrong, INVITE, "{from}");
            assert!(
                Message::read(wrong.as_bytes()).is_err(),
                "{from} became {to}"
            );
        }
    }

    #[test]
    fn a_phone_may_write_what_we_may_not() {
        for (from, to) in [
            ("sip:d1@192.168.1.101:5060;ob", "urn:service:sos"),
            ("Contact: ", "Contact: <sip:192.0.2.1>\r\nContact: "),
            ("Content-Length: 0\r\n\r\n", "Content-Length: 1\r\n\r\n "),
        ] {
            let rare = INVITE.replacen(from, to, 1);
            assert_ne!(rare, INVITE, "{from}");
            assert!(Message::read(rare.as_bytes()).is_err(), "{to}");
            assert!(Message::read_any(rare.as_bytes()).is_ok(), "{to}");
        }
    }

    #[test]
    fn parts_of_a_challenge() {
        let text =
            "Digest realm=\"a, nonce=b\", algorithm=MD5, qop=\"auth\",nonce=\"c\", stale=true";
        for (name, value) in [
            ("realm", "a, nonce=b"),
            ("algorithm", "MD5"),
            ("qop", "auth"),
            ("nonce", "c"),
            ("stale", "true"),
        ] {
            assert_eq!(in_challenge(text, name).as_deref(), Some(value), "{name}");
        }
        assert_eq!(in_challenge(text, "opaque"), None);
        assert_eq!(in_challenge("Basic realm=\"a\"", "realm"), None);
    }
}
