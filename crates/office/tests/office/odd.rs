//! Messages that are allowed and hardly ever seen, and messages with mistakes that somebody has
//! really made. `tests/calltest/odd_messages.txt` has them all and says what has to come back.

use std::net::SocketAddr;

use md5::{Digest, Md5};
use office::{Office, Setup, Weather, message::in_challenge};

use crate::common::{SECOND, check_sound, close, connect, open};

const CASES: &str = include_str!("../../../../tests/calltest/odd_messages.txt");
const SIP: u16 = 5060;
/// The phone whose name and password the messages are signed with.
const SIGNS: usize = 2;

struct Case {
    name: &'static str,
    /// What a stranger gets, and what a phone gets that has signed the message. 0: nothing.
    codes: Vec<u16>,
    has: Vec<&'static str>,
    message: &'static str,
}

fn cases() -> impl Iterator<Item = Case> {
    let cases = CASES.split("\n=== ").skip(1);
    // The one in the description at the top.
    cases.skip(1).map(|case| {
        let (first, mut message) = case.split_once('\n').unwrap();
        let mut parts = first.split(" | ");
        let name = parts.next().unwrap();
        let code = |code: &str| match code {
            "nothing" => 0,
            code => code.parse().expect(name),
        };
        let mut codes: Vec<u16> = parts.map(code).collect();
        let mut has = Vec::new();
        loop {
            let (line, rest) = message.split_once('\n').expect(name);
            if let Some(wanted) = line.strip_prefix("= has ") {
                has.push(wanted);
            } else if let Some(still) = line.strip_prefix("= still ") {
                (codes, has) = (vec![code(still)], Vec::new());
            } else if !line.starts_with("# ") {
                break;
            }
            message = rest;
        }
        Case {
            name,
            codes,
            has,
            message,
        }
    })
}

struct Sender {
    at: SocketAddr,
    user: String,
    password: String,
    /// The number of the message.
    n: usize,
}

impl Sender {
    fn fill(&self, text: &str) -> String {
        let ip = self.at.ip();
        let sdp = format!(
            "v=0\r\no=- 1 1 IN IP4 {ip}\r\ns=-\r\nc=IN IP4 {ip}\r\nt=0 0\r\n\
             m=audio 30000 RTP/AVP 8 0\r\na=sendrecv"
        );
        text.replace("{office}", "192.168.1.2")
            .replace("{me}", &self.at.to_string())
            .replace("{user}", &self.user)
            .replace("{n}", &self.n.to_string())
            .replace("{long}", &"abcdefghij".repeat(10))
            .replace("{sdp}", &sdp)
    }

    fn write(&self, case: &Case, challenge: Option<&str>) -> Vec<u8> {
        let message = format!("{}\n", case.message.trim_end_matches('\n'));
        let (head, body) = message.split_once("\n\n").unwrap_or((&message, ""));
        let body = self.fill(body);
        // There is one line end too many when the message has no body.
        let head = self.fill(head.trim_end());
        let mut words = head.split(' ');
        let signature = challenge.map(|challenge| {
            self.sign(challenge, words.next().unwrap(), words.next().unwrap()) + "\n"
        });
        let head = head.replace("{sign}\n", &signature.unwrap_or_default());
        let body = bytes(&body);
        let head = head.replace("{length}", &body.len().to_string());
        [bytes(&(head + "\n\n")), body].concat()
    }

    fn sign(&self, challenge: &str, method: &str, uri: &str) -> String {
        let nonce = in_challenge(challenge, "nonce").unwrap();
        let hash = |text: String| -> String {
            let digest = Md5::digest(text);
            digest.iter().map(|byte| format!("{byte:02x}")).collect()
        };
        let secret = hash(format!("{}:rusterisk:{}", self.user, self.password));
        let asked = hash(format!("{method}:{uri}"));
        let response = hash(format!("{secret}:{nonce}:00000001:once:auth:{asked}"));
        format!(
            "Authorization: Digest username=\"{}\", realm=\"rusterisk\", nonce=\"{nonce}\", \
             uri=\"{uri}\", response=\"{response}\", algorithm=MD5, cnonce=\"once\", qop=auth, \
             nc=00000001",
            self.user
        )
    }

    /// The code of the last reply and all of it. 0 if there was none.
    fn say(&self, office: &mut Office, message: Vec<u8>) -> Result<(u16, String), String> {
        let before = office.came_back(self.at).len();
        let length = message.len();
        office.send_as(self.at, SIP, message);
        // Soon enough to be before anything is repeated.
        office.run(SECOND / 5);
        let mut last = (0, String::new());
        for reply in &office.came_back(self.at)[before..] {
            let reply = String::from_utf8(reply.clone()).map_err(|e| e.to_string())?;
            // The phone has moved here, so it is asked here whether it is there.
            if reply.starts_with("OPTIONS ") {
                continue;
            }
            // It also gets again what it has not confirmed at its last place.
            if !reply.contains(&format!("\r\nCall-ID: odd-{}", self.n))
                && reply.contains("\r\nCall-ID: odd-")
            {
                continue;
            }
            let code = check(&reply, &format!("odd-{}", self.n))?;
            if code == 401 && reply.len() > 2 * length {
                return Err(format!("{} bytes for {length}", reply.len()));
            }
            if last.0 > 100 {
                return Err(format!("a second reply: {reply}"));
            }
            last = (code, reply);
        }
        Ok(last)
    }
}

/// `\x07` becomes that byte, and every line gets its whole end.
fn bytes(text: &str) -> Vec<u8> {
    let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
    let mut parts = text.split("\\x");
    let mut bytes = parts.next().unwrap().as_bytes().to_vec();
    for part in parts {
        let (byte, rest) = part.split_at(2);
        bytes.push(u8::from_str_radix(byte, 16).unwrap());
        bytes.extend(rest.as_bytes());
    }
    bytes
}

/// Whether a reply is whole, and belongs to this message.
fn check(reply: &str, call: &str) -> Result<u16, String> {
    let (head, body) = reply.split_once("\r\n\r\n").ok_or("it does not end")?;
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or_default();
    let code = first.strip_prefix("SIP/2.0 ").and_then(|it| it.get(..3));
    let code = code.and_then(|code| code.parse().ok());
    let is_good = body.is_empty()
        && lines.all(|line| line.contains(": ") && !line.contains(['\r', '\n']))
        && head.contains(&format!("\r\nCall-ID: {call}"));
    code.filter(|_| is_good)
        .ok_or(format!("a bad reply: {reply}"))
}

#[test]
fn every_case_of_rfc_4475_while_two_phones_talk() {
    let mut office = open(Setup {
        extensions: vec![("101", 1), ("102", 1), ("103", 1)],
        ..Setup::default()
    });
    assert!(connect(&mut office, 0, "102", 1));
    let (user, password) = {
        let phone = office.phone(SIGNS);
        (phone.user.clone(), phone.password.clone())
    };
    let mut wrong = Vec::new();
    let mut count = 0;
    for (case, port) in cases().zip(20_000..) {
        count += 1;
        let mut sender = Sender {
            at: ([192, 168, 1, 77], port).into(),
            user: user.clone(),
            password: password.clone(),
            n: 2 * count,
        };
        let mut challenge: Option<String> = None;
        let mut last = String::new();
        for wanted in &case.codes {
            let message = sender.write(&case, challenge.as_deref());
            match sender.say(&mut office, message) {
                Ok((code, reply)) if code == *wanted => last = reply,
                Ok((code, reply)) => {
                    wrong.push(format!("{}: {code}, not {wanted}. {reply}", case.name));
                }
                Err(why) => wrong.push(format!("{}: {why}", case.name)),
            }
            let line = last
                .lines()
                .find_map(|it| it.strip_prefix("WWW-Authenticate: "));
            challenge = line.map(str::to_owned);
            sender.n += 1;
        }
        // The number of the message that got the last reply.
        sender.n -= 1;
        for has in &case.has {
            if !last.contains(&sender.fill(has)) {
                wrong.push(format!("{}: no {has:?} in {last}", case.name));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(count >= 49, "the RFC has 49 cases, and there are {count}");
    check_sound(&mut office, 0, 1, Weather::Fine);
    assert_eq!(office.phones[1].calls.len(), 1, "one of them rang a phone");
    close(office);
}
