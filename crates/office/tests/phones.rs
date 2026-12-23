//! The made-up phones call each other directly, without the parts under test. So a fault that shows
//! up here is one of the phones, and what they complain about is something that phones complain
//! about.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::{collections::BTreeMap, net::SocketAddr, time::Duration};

use office::{
    End, State, TakesCalls, Weather,
    message::Message,
    network::{Network, Packet},
    phone::{Login, Phone, Port},
};

const SECOND: Duration = Duration::from_secs(1);

type Change = Box<dyn FnMut(&Packet, String) -> Option<String>>;

struct Line {
    now: Duration,
    network: Network,
    phones: [Phone; 2],
    due: BTreeMap<(Duration, u64), Packet>,
    count: u64,
    /// Changes a message on the way, or takes it out.
    change: Change,
    trace: Vec<String>,
}

fn line(weather: Weather, seed: u64) -> Line {
    let address = |n: u8| SocketAddr::from(([192, 168, 1, n], 5060));
    let phone = |who: u16, here, there| {
        let login = Login {
            user: format!("phone{who}"),
            password: String::new(),
        };
        Phone::new(
            who,
            login,
            address(here),
            address(there),
            seed * 2 + u64::from(who),
        )
    };
    Line {
        now: Duration::ZERO,
        network: Network::new(weather, seed),
        phones: [phone(0, 1, 2), phone(1, 2, 1)],
        due: BTreeMap::new(),
        count: 0,
        change: Box::new(|_, text| Some(text)),
        trace: Vec::new(),
    }
}

impl Line {
    fn dial(&mut self) {
        let to = self.phones[1].contact();
        self.phones[0].dial_address(self.now, to);
        self.send();
    }

    fn send(&mut self) {
        for phone in &mut self.phones {
            let sound = phone.sound_address();
            for (port, to, mut bytes) in std::mem::take(&mut phone.out) {
                let port = match port {
                    Port::Sip => phone.address.port(),
                    Port::Sound => sound.port(),
                    Port::Reports => sound.port() + 1,
                };
                let from = SocketAddr::new(phone.address.ip(), port);
                let mut packet = Packet { from, to, bytes };
                if port == 5060 {
                    let text = String::from_utf8(packet.bytes.clone()).unwrap();
                    let Some(text) = (self.change)(&packet, text) else {
                        continue;
                    };
                    bytes = text.into_bytes();
                    packet.bytes = bytes;
                    let what = Message::read(&packet.bytes).map_or_else(|e| e, |m| m.summary());
                    self.trace.push(format!("{:?} {from} {what}", self.now));
                }
                for delay in self.network.carry(&packet) {
                    self.count += 1;
                    self.due
                        .insert((self.now + delay, self.count), packet.clone());
                }
            }
        }
    }

    fn run(&mut self, time: Duration) {
        let end = self.now + time;
        loop {
            let first = self.due.first_key_value().map(|((at, _), _)| *at);
            let phones = self.phones.iter().filter_map(Phone::next_due);
            let Some(at) = phones.chain(first).min().filter(|at| *at <= end) else {
                break;
            };
            self.now = self.now.max(at);
            if first.is_some_and(|at| at <= self.now) {
                let (_, packet) = self.due.pop_first().unwrap();
                let there = usize::from(packet.to.ip() == self.phones[1].address.ip());
                let phone = &mut self.phones[there];
                match packet.to.port() {
                    5060 => phone.received(self.now, packet.from, &packet.bytes),
                    port => phone.heard(self.now, packet.from, port % 2 == 1, &packet.bytes),
                }
            } else {
                for phone in &mut self.phones {
                    phone.due(self.now);
                }
            }
            self.send();
        }
        self.now = end;
    }

    fn states(&self) -> [Option<State>; 2] {
        [0, 1].map(|n| self.phones[n].calls.last().map(|call| call.state))
    }

    fn complaints(&self) -> String {
        let all = self.phones.iter().flat_map(|phone| &phone.complaints);
        all.cloned().collect::<Vec<_>>().join("\n")
    }

    /// Both have forgotten everything about the call.
    fn close(&mut self, seed: u64) {
        self.run(70 * SECOND);
        let trace = || self.trace.join("\n");
        assert_eq!(self.complaints(), "", "seed {seed}\n{}", trace());
        for phone in &self.phones {
            assert!(phone.is_idle(), "seed {seed}: {}\n{}", phone.user, trace());
        }
    }
}

fn ended(line: &Line, seed: u64) -> [End; 2] {
    line.states().map(|state| match state {
        Some(State::Ended(end)) => end,
        other => panic!("seed {seed}: {other:?}\n{}", line.trace.join("\n")),
    })
}

/// Counts what happened over many seeds. A storm can lose every copy of a message, but not often.
#[derive(Default)]
struct Count {
    good: u32,
    all: u32,
}

impl Count {
    fn add(&mut self, is_good: bool) {
        self.good += u32::from(is_good);
        self.all += 1;
    }

    fn check(&self, weather: Weather) {
        let Self { good, all } = *self;
        let enough = if weather == Weather::Storm {
            all * 9 / 10
        } else {
            all
        };
        assert!(
            good >= enough,
            "{weather:?}: only {good} of {all} went well"
        );
    }
}

const WEATHERS: [(Weather, u64); 3] = [
    (Weather::Fine, 2),
    (Weather::EveryThird, 50),
    (Weather::Storm, 200),
];

#[test]
fn they_talk_until_one_hangs_up() {
    for (weather, seeds) in WEATHERS {
        let mut count = Count::default();
        for seed in 0..seeds {
            let mut line = line(weather, seed);
            let who = usize::from(seed % 2 == 1);
            line.phones[1].habits.takes_calls = TakesCalls::After(2 * SECOND);
            line.dial();
            line.run(40 * SECOND);
            let is_good = line.states() == [Some(State::Talking); 2];
            if is_good {
                for (listener, speaker) in [(0, 1), (1, 0)] {
                    let heard = &line.phones[listener].calls[0].ear.heard[&speaker];
                    assert!(heard.packets > 200, "seed {seed}: heard {}", heard.packets);
                }
                line.phones[who].hang_up(line.now, 0);
                line.send();
                line.run(35 * SECOND);
                let ends = ended(&line, seed);
                assert_eq!(ends[who], End::HungUpHere, "seed {seed}");
                assert_eq!(ends[1 - who], End::HungUpThere, "seed {seed}");
            }
            count.add(is_good);
            for phone in [0, 1] {
                line.phones[phone].hang_up(line.now, 0);
            }
            line.send();
            line.close(seed);
        }
        count.check(weather);
    }
}

#[test]
fn the_caller_gives_up() {
    for (weather, seeds) in WEATHERS {
        let mut count = Count::default();
        for seed in 0..seeds {
            let mut line = line(weather, seed);
            // From before the first reply until just around the answer.
            let wait = Duration::from_millis(40 * seed);
            line.phones[1].habits.takes_calls = TakesCalls::After(4 * SECOND);
            line.dial();
            line.run(wait);
            line.phones[0].hang_up(line.now, 0);
            line.send();
            line.run(80 * SECOND);
            let callee = line.states()[1];
            let good = [
                Some(State::Ended(End::Cancelled)),
                Some(State::Ended(End::HungUpThere)),
            ];
            count.add(good.contains(&callee));
            ended(&line, seed);
            line.close(seed);
        }
        count.check(weather);
    }
}

#[test]
fn a_phone_that_does_not_take_the_call() {
    for (takes_calls, wanted) in [
        (TakesCalls::Never(486), End::Refused(486)),
        (TakesCalls::Never(603), End::Refused(603)),
        (TakesCalls::Silent, End::NoReply),
    ] {
        for (weather, seeds) in WEATHERS {
            let mut count = Count::default();
            for seed in 0..seeds {
                let mut line = line(weather, seed);
                line.phones[1].habits.takes_calls = takes_calls;
                line.dial();
                line.run(100 * SECOND);
                count.add(ended(&line, seed)[0] == wanted);
                line.close(seed);
            }
            count.check(weather);
        }
    }
}

/// What the RFC forbids, each time in one message. A phone has to notice.
#[test]
fn they_complain_about_what_is_wrong() {
    // The start of the message, what is replaced in it, and what one of them says about it.
    let cases = [
        (
            "INVITE",
            "SIP/2.0/UDP",
            "SIP/2.0/TCP",
            "Via is not what we sent",
        ),
        ("INVITE", ";branch=z9hG4bK", ";branch=", "the branch"),
        ("INVITE", "Max-Forwards: 70\r\n", "", "Max-Forwards"),
        (
            "INVITE",
            "INVITE sip:phone1@",
            "INVITE sip:101@",
            "not to our contact",
        ),
        ("INVITE", "m=audio 20000", "m=audio 20001", "m=audio"),
        (
            "SIP/2.0 180",
            "Call-ID: ",
            "Call-ID: x",
            "Call-ID is not what we sent",
        ),
        (
            "SIP/2.0 180",
            "From: <sip:phone0",
            "From: <sip:phone9",
            "From is not",
        ),
        ("SIP/2.0 200", "Contact: ", "X-Contact: ", "without Contact"),
        (
            "SIP/2.0 200",
            "RTP/AVP 8",
            "RTP/AVP 9",
            "which we did not offer",
        ),
        (
            "SIP/2.0 200",
            "192.168.1.2\r\nt=",
            "192.168.1.9\r\nt=",
            "not with the office",
        ),
        ("ACK", " ACK\r\n", "0 ACK\r\n", "another CSeq"),
        (
            "BYE",
            "BYE sip:phone1@",
            "BYE sip:101@",
            "not to our contact",
        ),
        (
            "BYE",
            "From: <sip:phone0@192.168.1.2>;tag=",
            "From: <sip:phone0@192.168.1.2>;tag=x",
            "someone else",
        ),
    ];
    for (start, from, to, wanted) in cases {
        let mut line = line(Weather::Fine, 1);
        line.change = Box::new(move |_, text| {
            let is_it = text.starts_with(start);
            Some(if is_it {
                text.replacen(from, to, 1)
            } else {
                text
            })
        });
        line.phones[1].habits.takes_calls = TakesCalls::After(SECOND);
        line.dial();
        line.run(5 * SECOND);
        line.phones[0].hang_up(line.now, 0);
        line.send();
        line.run(SECOND);
        let complaints = line.complaints();
        assert!(
            complaints.contains(wanted),
            "{start}: {from:?} became {to:?}: {complaints}"
        );
    }
}

/// One of them never sees a message of this kind, however often it is sent.
#[test]
fn a_message_that_never_arrives() {
    for (lost, from, wanted) in [
        ("ACK", 0, [End::HungUpThere, End::NoReply]),
        ("BYE", 0, [End::HungUpHere, End::HungUpHere]),
        ("SIP/2.0 200", 1, [End::NoReply, End::NoReply]),
        ("SIP/2.0 180", 1, [End::HungUpHere, End::HungUpThere]),
    ] {
        let mut line = line(Weather::Fine, 1);
        let sender = line.phones[from].address;
        line.change = Box::new(move |packet, text| {
            let is_lost = packet.from == sender && text.starts_with(lost);
            (!is_lost).then_some(text)
        });
        line.phones[1].habits.takes_calls = TakesCalls::After(SECOND);
        line.dial();
        line.run(40 * SECOND);
        line.phones[0].hang_up(line.now, 0);
        line.send();
        line.run(70 * SECOND);
        line.phones[1].hang_up(line.now, 0);
        line.send();
        assert_eq!(
            ended(&line, 1),
            wanted,
            "{lost} lost\n{}",
            line.trace.join("\n")
        );
    }
}
