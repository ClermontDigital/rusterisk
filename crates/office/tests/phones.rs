//! The made-up phones call each other directly, without the parts under test. So a fault that shows
//! up here is one of the phones, and what they complain about is something that phones complain
//! about.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::{cell::RefCell, collections::BTreeMap, net::SocketAddr, rc::Rc, time::Duration};

use office::{
    End, State, TakesCalls, Weather,
    message::Message,
    network::{Network, Packet},
    phone::{Call, Change, Direction, Login, Phone, TakesChanges},
    talk,
};

const SECOND: Duration = Duration::from_secs(1);

type OnTheWay = Box<dyn FnMut(&Packet, String) -> Option<String>>;

struct Line {
    now: Duration,
    network: Network,
    phones: [Phone; 2],
    due: BTreeMap<(Duration, u64), Packet>,
    count: u64,
    /// Changes a message on the way, or takes it out.
    change: OnTheWay,
    trace: Vec<String>,
    /// The last sound that each phone has sent.
    sound: [Option<Packet>; 2],
    /// Packets to a port where nobody waits for them.
    astray: Vec<String>,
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
        sound: [None, None],
        astray: Vec::new(),
    }
}

/// Both talk, and the weather begins only now.
fn talking(weather: Weather, seed: u64) -> Line {
    let mut line = line(Weather::Fine, seed);
    line.phones[1].habits.takes_calls = TakesCalls::After(SECOND);
    line.dial();
    line.run(3 * SECOND);
    assert_eq!(line.states(), [Some(State::Talking); 2]);
    line.network.change(weather);
    line
}

impl Line {
    fn dial(&mut self) {
        let to = self.phones[1].contact();
        self.phones[0].dial_address(self.now, to);
        self.send();
    }

    fn wants(&mut self, who: usize, change: Change) {
        self.phones[who].offer_again(self.now, 0, change);
        self.send();
    }

    fn hang_up(&mut self, who: usize) {
        self.phones[who].hang_up(self.now, 0);
        self.send();
    }

    fn send(&mut self) {
        for (phone, last) in self.phones.iter_mut().zip(&mut self.sound) {
            for (port, to, mut bytes) in std::mem::take(&mut phone.out) {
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
                } else if port % 2 == 0 {
                    *last = Some(packet.clone());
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
                    port if phone.listens_on(port) => {
                        phone.heard(self.now, packet.from, port, &packet.bytes);
                    }
                    _ => {
                        let Packet { from, to, .. } = packet;
                        let (now, what) = (self.now, "where nobody is");
                        self.astray
                            .push(format!("{now:?}: a packet from {from} to {to}, {what}"));
                    }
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

    /// Says whether it was so in time.
    fn wait(&mut self, limit: Duration, is_so: impl Fn(&Self) -> bool) -> bool {
        let end = self.now + limit;
        while !is_so(self) {
            if self.now >= end {
                return false;
            }
            self.run(Duration::from_millis(10));
        }
        true
    }

    fn states(&self) -> [Option<State>; 2] {
        [0, 1].map(|n| self.phones[n].calls.last().map(|call| call.state))
    }

    fn is_up(&self) -> bool {
        self.states() == [Some(State::Talking); 2]
    }

    fn call(&self, who: usize) -> &Call {
        &self.phones[who].calls[0]
    }

    /// What each phone does.
    fn ways(&self) -> [Direction; 2] {
        [0, 1].map(|who| self.call(who).terms.way)
    }

    /// What each phone hears in the next two seconds: everything that was not lost, or nothing.
    fn hears(&mut self) -> [bool; 2] {
        let heard = |line: &Self| {
            [(0, 1), (1, 0)].map(|(listener, speaker)| {
                let heard = line.call(listener).ear.heard.get(&speaker);
                heard.map_or(0, |heard| heard.packets)
            })
        };
        let before = heard(self);
        self.run(2 * SECOND);
        let after = heard(self);
        [0, 1].map(|who| match after[who] - before[who] {
            0 => false,
            40.. => true,
            few => panic!("phone {who} has heard {few} packets"),
        })
    }

    /// Although its call is over.
    fn invite_from_the_first(&mut self) {
        let phone = &mut self.phones[0];
        let contact = format!("<{}>", phone.contact());
        let invite = phone.request_in_call("INVITE", 0).unwrap();
        let bytes = invite.with("Contact", contact).write();
        let [from, to] = [0, 1].map(|who| self.phones[who].address);
        self.count += 1;
        let packet = Packet { from, to, bytes };
        self.due.insert((self.now, self.count), packet);
        self.run(SECOND / 10);
    }

    /// The phone gets the last packet of the other one again, this time there.
    fn send_sound_to(&mut self, who: usize, port: u16) {
        let mut packet = self.sound[1 - who].clone().unwrap();
        packet.to.set_port(port);
        self.arrives(packet);
    }

    fn arrives(&mut self, packet: Packet) {
        self.count += 1;
        self.due.insert((self.now, self.count), packet);
        self.run(Duration::ZERO);
    }

    /// How many messages have gone out that look like this.
    fn sent(&self, what: &str) -> usize {
        self.trace.iter().filter(|it| it.contains(what)).count()
    }

    fn complaints(&self) -> String {
        let all = self.phones.iter();
        let all = all.flat_map(|phone| phone.complaints.iter().chain(&phone.jumps));
        let all: Vec<_> = all.chain(&self.astray).cloned().collect();
        all.join("\n")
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

/// Longer than other phones ring that stop by themselves, and no longer than it was told.
#[test]
fn a_phone_that_keeps_to_the_time_in_an_invite() {
    let mut line = line(Weather::Fine, 1);
    line.phones[1].habits.keeps_to_expires = true;
    line.change = Box::new(|_, text| {
        let is_invite = text.starts_with("INVITE");
        let expires = "\r\nExpires: 90\r\nCSeq: ";
        Some(match is_invite {
            true => text.replacen("\r\nCSeq: ", expires, 1),
            false => text,
        })
    });
    line.dial();
    line.run(89 * SECOND);
    assert_eq!(line.states(), [Some(State::Ringing); 2]);
    line.run(2 * SECOND);
    assert_eq!(ended(&line, 1), [End::Refused(487); 2]);
    line.close(1);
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
            "ACK",
            "ACK sip:phone1@",
            "ACK sip:101@",
            "an ACK that is not to our contact",
        ),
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
    let [no_ack, no_reply, no_reply_to_bye] = [
        "no ACK for 200 to INVITE",
        "no final reply to INVITE",
        "no final reply to BYE",
    ];
    for (lost, from, wanted, unheard) in [
        ("ACK", 0, [End::HungUpThere, End::NoReply], ["", no_ack]),
        (
            "BYE",
            0,
            [End::HungUpHere, End::HungUpHere],
            [no_reply_to_bye, ""],
        ),
        (
            "SIP/2.0 200",
            1,
            [End::HungUpThere, End::NoReply],
            [no_reply, no_ack],
        ),
        (
            "SIP/2.0 180",
            1,
            [End::HungUpHere, End::HungUpThere],
            ["", ""],
        ),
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
        line.run(40 * SECOND);
        for (phone, wanted) in line.phones.iter().zip(unheard) {
            let found: Vec<_> = phone.unheard.iter().map(|(_, what)| what).collect();
            let is_it = match wanted {
                "" => found.is_empty(),
                wanted => found.len() == 1 && found[0].contains(wanted),
            };
            assert!(is_it, "{lost} lost, {}: {found:?}", phone.user);
        }
    }
}

// Changes during a call.

/// Longer than an INVITE can take in the second weather, also if it crosses another one.
const PATIENCE: Duration = Duration::from_secs(30);

/// One phone wants all that, one after the other. Then it does the first, and the other phone the
/// second.
fn check_changes(changes: &[(Change, Direction, Direction)]) {
    for (weather, seeds) in WEATHERS {
        let mut count = Count::default();
        for seed in 0..seeds {
            let mut line = talking(weather, seed);
            let who = usize::from(seed % 2 == 1);
            let mut is_good = true;
            for (n, (change, here, there)) in changes.iter().enumerate() {
                line.wants(who, *change);
                // An ACK that got lost in a storm can be the reason for a 491.
                let has = |line: &Line| {
                    let mut codes = line.call(who).later_offers.clone();
                    codes.retain(|code| *code != 491 || weather != Weather::Storm);
                    codes == vec![200; n + 1]
                };
                line.wait(PATIENCE, has);
                // The other phone knows it from the last message, and what was on its way before
                // that has arrived.
                line.run(3 * SECOND);
                is_good = line.is_up() && has(&line);
                if !is_good {
                    break;
                }
                let trace = || format!("seed {seed}, {change:?}:\n{}", line.trace.join("\n"));
                let ways = line.ways();
                assert_eq!((ways[who], ways[1 - who]), (*here, *there), "{}", trace());
                assert_eq!(line.call(1 - who).changes as usize, n + 1, "{}", trace());
                let hears = line.hears();
                let expected = [here, there].map(|way| way.hears);
                assert_eq!([hears[who], hears[1 - who]], expected, "seed {seed}");
            }
            count.add(is_good);
            line.hang_up(who);
            line.close(seed);
        }
        count.check(weather);
    }
}

#[test]
fn they_hold_the_call_and_go_on() {
    let (sends, hears) = (Direction::SENDS, Direction::HEARS);
    let (both, neither) = (Direction::BOTH, Direction::NEITHER);
    check_changes(&[
        (Change::Hold, sends, hears),
        (Change::GoOn, both, both),
        // Nothing new, as when a phone only wants to know whether the call is still there.
        (Change::GoOn, both, both),
        (Change::Hold, sends, hears),
        (Change::Hold, sends, hears),
        (Change::Pause, neither, neither),
        (Change::GoOn, both, both),
    ]);
}

#[test]
fn they_move_their_sound() {
    let (sends, hears) = (Direction::SENDS, Direction::HEARS);
    let both = Direction::BOTH;
    check_changes(&[
        (Change::Move, both, both),
        (Change::Hold, sends, hears),
        (Change::Move, sends, hears),
        (Change::GoOn, both, both),
    ]);
}

#[test]
fn they_ask_for_an_offer() {
    let (sends, hears) = (Direction::SENDS, Direction::HEARS);
    let both = Direction::BOTH;
    check_changes(&[
        (Change::Ask, both, both),
        (Change::Hold, sends, hears),
        (Change::Ask, sends, hears),
        (Change::GoOn, both, both),
    ]);
}

/// Each goes on for itself. As long as one of them holds the call, there is sound in one direction
/// at most.
#[test]
fn both_hold_the_call() {
    let (sends, hears) = (Direction::SENDS, Direction::HEARS);
    let (both, neither) = (Direction::BOTH, Direction::NEITHER);
    for first in [0, 1] {
        let mut line = talking(Weather::Fine, 1);
        let second = 1 - first;
        for (who, change, here, there) in [
            (first, Change::Hold, sends, hears),
            (second, Change::Hold, neither, neither),
            (first, Change::GoOn, hears, sends),
            (second, Change::Ask, hears, sends),
            (second, Change::GoOn, both, both),
        ] {
            line.wants(who, change);
            line.run(2 * SECOND);
            let ways = line.ways();
            assert_eq!([ways[first], ways[second]], [here, there], "{change:?}");
            let hears = line.hears();
            let expected = [here, there].map(|way| way.hears);
            assert_eq!([hears[first], hears[second]], expected, "{change:?}");
        }
        line.hang_up(0);
        line.close(first as u64);
    }
}

/// 14.1: the one that was called tries again first.
#[test]
fn both_want_something_at_once() {
    for (weather, seeds) in WEATHERS {
        let mut count = Count::default();
        for seed in 0..seeds {
            let mut line = talking(weather, seed);
            let start = line.now;
            line.wants(0, Change::Hold);
            line.wants(1, Change::Move);
            let has = |line: &Line, who: usize| line.call(who).later_offers.contains(&200);
            if weather == Weather::Fine {
                assert!(line.wait(3 * SECOND, |line| has(line, 1)));
                assert!(line.now <= start + 2 * SECOND + SECOND / 10);
                assert_eq!(line.call(0).later_offers, [491]);
                assert!(line.wait(3 * SECOND, |line| has(line, 0)));
                assert!(line.now >= start + 2 * SECOND + SECOND / 10);
                assert!(line.now <= start + 4 * SECOND + SECOND / 10);
                for who in [0, 1] {
                    assert_eq!(line.call(who).later_offers, [491, 200]);
                }
            } else {
                line.wait(2 * PATIENCE, |line| {
                    has(line, 0) && has(line, 1) || !line.is_up()
                });
            }
            line.run(3 * SECOND);
            let is_good = line.is_up() && has(&line, 0) && has(&line, 1);
            if is_good {
                for who in [0, 1] {
                    let (last, others) = line.call(who).later_offers.split_last().unwrap();
                    assert_eq!(*last, 200, "seed {seed}");
                    assert!(others.iter().all(|code| *code == 491), "seed {seed}");
                }
                assert_eq!(line.ways(), [Direction::SENDS, Direction::HEARS]);
                assert_eq!(line.hears(), [false, true], "seed {seed}");
            }
            count.add(is_good);
            line.hang_up(0);
            line.close(seed);
        }
        count.check(weather);
    }
}

#[test]
fn a_change_that_the_other_phone_does_not_want() {
    for change in [Change::Hold, Change::Move, Change::Ask] {
        for (weather, seeds) in WEATHERS {
            let mut count = Count::default();
            for seed in 0..seeds {
                let mut line = talking(weather, seed);
                let who = usize::from(seed % 2 == 1);
                line.phones[1 - who].habits.takes_changes = TakesChanges::Never(488);
                line.wants(who, change);
                line.wait(PATIENCE, |line| !line.call(who).later_offers.is_empty());
                line.run(3 * SECOND);
                let mut is_good = line.is_up() && line.call(who).later_offers == [488];
                if is_good {
                    assert_eq!(line.ways(), [Direction::BOTH; 2], "seed {seed}");
                    assert_eq!(line.hears(), [true; 2], "seed {seed}");
                    // The next one has the next number all the same.
                    line.phones[1 - who].habits.takes_changes = TakesChanges::Always;
                    line.wants(who, change);
                    line.wait(PATIENCE, |line| line.call(who).later_offers.len() == 2);
                    line.run(3 * SECOND);
                    is_good = line.is_up() && line.call(who).later_offers == [488, 200];
                }
                count.add(is_good);
                line.hang_up(who);
                line.close(seed);
            }
            count.check(weather);
        }
    }
}

/// RFC 3264, 8.3.1: the old place counts until the other side uses the new one. Nobody may send
/// anything to a place that was not agreed on.
#[test]
fn where_a_phone_listens() {
    let lost = "where nobody is";
    for who in [0, 1] {
        let mut line = talking(Weather::Fine, 1);
        let old = line.call(who).sound_port;
        line.send_sound_to(who, old + 1000);
        assert!(line.complaints().contains(lost), "before anyone wanted it");
        line.astray.clear();

        // The offer is on its way, so both places count.
        line.wants(who, Change::Move);
        line.send_sound_to(who, old);
        line.send_sound_to(who, old + 1000);
        assert!(line.call(who).later_offers.is_empty());
        line.run(SECOND / 2);
        assert_eq!(line.call(who).later_offers, [200]);
        assert_eq!(line.call(who).sound_port, old + 1000);
        line.send_sound_to(who, old);
        assert_eq!(line.complaints(), "");
        line.run(SECOND);
        line.send_sound_to(who, old);
        assert!(line.complaints().contains(lost), "long after the answer");
        line.astray.clear();

        // The other phone refuses, does not reply, or wants something itself.
        let new = old + 2000;
        line.phones[1 - who].habits.takes_changes = TakesChanges::Never(488);
        line.wants(who, Change::Move);
        line.send_sound_to(who, new);
        assert_eq!(line.complaints(), "");
        line.run(SECOND);
        assert_eq!(line.call(who).later_offers, [200, 488]);
        line.send_sound_to(who, old + 1000);
        assert_eq!(line.complaints(), "");
        line.send_sound_to(who, new);
        assert!(line.complaints().contains(lost), "long after the refusal");
        line.astray.clear();

        line.phones[1 - who].habits.takes_changes = TakesChanges::Silent;
        line.wants(who, Change::Move);
        line.run(30 * SECOND);
        line.send_sound_to(who, new);
        assert_eq!(line.complaints(), "");
        // It gives up after 32 seconds. What was on its way when it hung up may still arrive.
        line.run(4 * SECOND);
        line.send_sound_to(who, new);
        let complaints = line.complaints();
        assert!(complaints.contains("sound without a call"), "{complaints}");
    }
    let mut line = talking(Weather::Fine, 1);
    let new = line.call(0).sound_port + 1000;
    line.wants(0, Change::Move);
    line.wants(1, Change::Hold);
    line.run(SECOND / 10);
    assert_eq!(line.call(0).later_offers, [491]);
    line.send_sound_to(0, new);
    assert!(line.complaints().contains(lost), "after a crossing");
}

/// RFC 3264, 8.4 and 5.1: what was on its way may arrive, and nothing after that.
#[test]
fn a_phone_that_holds_the_call_does_not_listen() {
    let mut line = talking(Weather::Fine, 1);
    let port = line.call(0).sound_port;
    line.wants(0, Change::Hold);
    line.run(SECOND / 2);
    line.send_sound_to(0, port);
    assert_eq!(line.complaints(), "");
    line.run(SECOND);
    line.send_sound_to(0, port);
    assert!(line.complaints().contains("does not listen"));
    // As soon as it wants to go on, the other one may speak, also before the answer is here.
    let mut line = talking(Weather::Fine, 1);
    line.wants(0, Change::Hold);
    line.run(3 * SECOND);
    line.wants(0, Change::GoOn);
    line.send_sound_to(0, port);
    assert!(line.call(0).later_offers.len() == 1);
    assert_eq!(line.complaints(), "");
    // An offer that it has turned away meanwhile changes nothing about that.
    let mut line = talking(Weather::Fine, 1);
    line.wants(0, Change::Hold);
    line.run(3 * SECOND);
    line.change = Box::new(|_, text| (!text.starts_with("INVITE sip:phone1@")).then_some(text));
    line.wants(0, Change::GoOn);
    line.wants(1, Change::GoOn);
    line.run(SECOND / 10);
    assert_eq!(line.call(1).later_offers, [491]);
    line.send_sound_to(0, port);
    assert_eq!(line.complaints(), "");
    // But what the other one has refused does not count.
    let mut line = talking(Weather::Fine, 1);
    line.wants(0, Change::Hold);
    line.run(3 * SECOND);
    line.phones[1].habits.takes_changes = TakesChanges::Never(488);
    line.wants(0, Change::GoOn);
    line.run(SECOND / 10);
    assert_eq!(line.call(0).later_offers, [200, 488]);
    line.send_sound_to(0, port);
    assert!(line.complaints().contains("does not listen"));
    // Whoever has agreed to a pause knows that it has begun when the ACK is here.
    let mut line = talking(Weather::Fine, 1);
    let port = line.call(1).sound_port;
    line.wants(0, Change::Pause);
    line.run(SECOND / 2);
    line.send_sound_to(1, port);
    assert_eq!(line.complaints(), "");
    line.run(SECOND);
    line.send_sound_to(1, port);
    assert!(line.complaints().contains("does not listen"));
}

#[test]
fn sound_from_somewhere_else() {
    for (last, ports, is_right) in [(2, 0, true), (2, 10, false), (3, 0, false)] {
        let mut line = talking(Weather::Fine, 1);
        let mut packet = line.sound[1].clone().unwrap();
        packet.from = SocketAddr::from(([192, 168, 1, last], packet.from.port() + ports));
        line.arrives(packet);
        let complaints = line.complaints();
        assert_eq!(complaints.is_empty(), is_right, "{complaints}");
        let is_it = complaints.contains("but it was to go to");
        assert_eq!(is_it, !is_right, "{complaints}");
    }
}

/// Sound can be faster than the 200, but it has to come from where the 200 says.
#[test]
fn sound_before_the_answer() {
    for (last, port, kind, wanted) in [
        (2, 20002, talk::ALAW, ""),
        (3, 20002, talk::ALAW, "early sound from"),
        (2, 20004, talk::ALAW, "early sound came from"),
        (2, 20002, talk::ULAW, "early sound came from"),
    ] {
        let mut line = line(Weather::Fine, 1);
        line.phones[1].habits.takes_calls = TakesCalls::After(SECOND);
        line.dial();
        line.run(SECOND / 2);
        assert_eq!(line.call(0).state, State::Ringing);
        let to = SocketAddr::new(line.phones[0].address.ip(), line.call(0).sound_port);
        line.arrives(Packet {
            from: SocketAddr::from(([192, 168, 1, last], port)),
            to,
            bytes: vec![0x80, kind],
        });
        line.run(3 * SECOND);
        assert!(line.is_up());
        let complaints = line.complaints();
        assert_eq!(complaints.is_empty(), wanted.is_empty(), "{complaints}");
        assert!(complaints.contains(wanted), "{complaints}");
    }
}

/// Its answer names both codecs, and then either of them is right.
#[test]
fn an_answer_with_several_codecs() {
    let mut line = line(Weather::Fine, 1);
    line.phones[1].habits.takes_calls = TakesCalls::After(SECOND);
    line.phones[1].habits.answers_all = true;
    line.dial();
    line.run(3 * SECOND);
    let codec = |who| line.call(who).voice.as_ref().unwrap().codec;
    assert_eq!([codec(0), codec(1)], [talk::ALAW, talk::ULAW]);
    assert_eq!(line.hears(), [true, true]);
    line.hang_up(0);
    line.close(1);
}

/// 14.1.
#[test]
fn a_phone_wants_one_thing_after_the_other() {
    let mut line = talking(Weather::Fine, 1);
    let before = line.sent("INVITE sip:");
    line.wants(0, Change::Hold);
    line.wants(0, Change::GoOn);
    assert_eq!(line.sent("INVITE sip:"), before + 1);
    line.run(SECOND);
    assert_eq!(line.sent("INVITE sip:"), before + 2);
    assert_eq!(line.call(0).later_offers, [200, 200]);
    assert_eq!(line.ways(), [Direction::BOTH; 2]);
    assert_eq!(line.complaints(), "");
}

/// 14.2: it gets a 500 that says when to come again. After 32 seconds, whoever sent the first one
/// has given it up.
#[test]
fn a_second_invite_while_the_last_one_waits() {
    for (later, is_right) in [(Duration::ZERO, false), (33 * SECOND, true)] {
        let mut line = talking(Weather::Fine, 1);
        line.phones[1].habits.takes_changes = TakesChanges::Silent;
        let replies = Rc::new(RefCell::new(Vec::new()));
        let all = Rc::clone(&replies);
        line.change = Box::new(move |_, text| {
            if text.starts_with("SIP/2.0 ") {
                all.borrow_mut().push(text.clone());
            }
            Some(text)
        });
        line.invite_from_the_first();
        assert!(line.phones[1].complaints.is_empty());
        assert!(replies.borrow().is_empty());
        line.run(later);
        line.invite_from_the_first();
        let complaints = line.phones[1].complaints.join("\n");
        let is_it = complaints.contains("while the last one still waits");
        assert_eq!((complaints.is_empty(), is_it), (is_right, !is_right));
        let replies = replies.borrow();
        assert_eq!(replies.is_empty(), is_right);
        for reply in replies.iter() {
            assert!(reply.starts_with("SIP/2.0 500 "), "{reply}");
            assert!(reply.contains("\r\nRetry-After: 5\r\n"), "{reply}");
        }
    }
}

/// 15.1.2, and 17.1.1.2: after a 100, a phone waits for the answer without an end. But not when the
/// call is over.
#[test]
fn an_open_change_ends_with_the_call() {
    let mut line = talking(Weather::Fine, 1);
    line.change = Box::new(|_, text| {
        let is_it = text.starts_with("SIP/2.0 200 ") && text.contains(" INVITE\r\n");
        Some(if is_it {
            text.replacen("200 OK", "100 Trying", 1)
        } else {
            text
        })
    });
    line.wants(0, Change::Hold);
    line.run(SECOND);
    line.hang_up(0);
    line.run(30 * SECOND);
    assert!(line.call(0).later_offers.is_empty());
    line.run(5 * SECOND);
    assert_eq!(line.call(0).later_offers, [0]);
    assert!(line.phones[0].is_idle());
}

/// 17.1.1.3: whoever refuses repeats it until the ACK is here.
#[test]
fn a_refusal_gets_its_ack_at_once() {
    let mut line = talking(Weather::Fine, 1);
    line.phones[1].habits.takes_changes = TakesChanges::Never(488);
    line.wants(0, Change::Hold);
    line.run(5 * SECOND);
    assert_eq!(line.call(0).later_offers, [488]);
    assert_eq!(line.sent(" 488 "), 1);
}

#[test]
fn a_phone_that_does_not_reply_to_a_change() {
    for (weather, seeds) in WEATHERS {
        for seed in 0..seeds {
            let mut line = talking(weather, seed);
            let who = usize::from(seed % 2 == 1);
            line.phones[1 - who].habits.takes_changes = TakesChanges::Silent;
            line.wants(who, Change::Hold);
            line.run(31 * SECOND);
            assert!(line.is_up() && line.call(who).later_offers.is_empty());
            line.run(2 * SECOND);
            assert_eq!(line.call(who).later_offers, [0]);
            assert_eq!(line.call(who).state, State::Ended(End::NoReply));
            let unheard = &line.phones[who].unheard;
            assert!(
                unheard.len() == 1 && unheard[0].1.contains("no final reply"),
                "seed {seed}: {unheard:?}"
            );
            line.close(seed);
            let other = ended(&line, seed)[1 - who];
            assert_eq!(other, End::HungUpThere, "seed {seed}");
        }
    }
}

/// 12.2.1.2: the other phone does not know the call any more, or nobody has reached it.
#[test]
fn a_phone_that_has_lost_the_call() {
    for code in [408, 481] {
        let mut line = talking(Weather::Fine, 1);
        line.phones[1].habits.takes_changes = TakesChanges::Never(code);
        line.wants(0, Change::Hold);
        line.run(SECOND);
        assert_eq!(line.call(0).later_offers, [code]);
        assert_eq!(ended(&line, 1), [End::NoReply, End::HungUpThere]);
        line.close(1);
    }
}

/// 12.2: an INVITE during a call and its answer say where the next request has to go.
#[test]
fn a_contact_that_moves() {
    for (start, who) in [("INVITE", 1), ("SIP/2.0 200", 0)] {
        let mut line = talking(Weather::Fine, 1);
        line.change = Box::new(move |_, text| {
            let is_it = text.starts_with(start);
            Some(if is_it {
                in_line(&text, "Contact: ", ">", ";moved>")
            } else {
                text
            })
        });
        line.wants(0, Change::GoOn);
        line.run(SECOND);
        line.change = Box::new(|_, text| Some(text));
        // The ACK for that answer goes there already.
        let complaints = line.complaints();
        let has_ack = complaints.contains("an ACK that is not to our contact");
        assert_eq!(has_ack, start != "INVITE", "{complaints}");
        assert_eq!(complaints.is_empty(), !has_ack, "{complaints}");
        line.hang_up(who);
        line.run(SECOND);
        // The phone has not moved, so it wonders.
        let complaints = line.complaints();
        assert!(complaints.contains("a BYE that is not to our contact"));
        assert!(complaints.contains(";moved SIP/2.0"), "{complaints}");
    }
}

/// 14.2: the answer is repeated until the ACK is there, and after 32 seconds the call is over.
#[test]
fn an_answer_during_a_call_that_nobody_confirms() {
    for (change, who) in [(Change::Hold, 0), (Change::Ask, 1)] {
        let mut line = talking(Weather::Fine, 1);
        line.change = Box::new(|_, text| (!text.starts_with("ACK")).then_some(text));
        line.wants(who, change);
        line.run(31 * SECOND);
        assert!(line.is_up());
        assert_eq!(line.call(who).later_offers, [200]);
        let answers = line.trace.iter().filter(|line| line.contains(" 200 OK "));
        // At once, after 0.5, 1.5 and 3.5 seconds, and then every four seconds. One more is from
        // the beginning of the call.
        assert_eq!(answers.count(), 1 + 10);
        line.run(2 * SECOND);
        assert_eq!(ended(&line, 1)[1 - who], End::NoReply);
        assert_eq!(ended(&line, 1)[who], End::HungUpThere);
        let unheard = &line.phones[1 - who].unheard;
        assert!(
            unheard.len() == 1 && unheard[0].1.contains("no ACK for 200"),
            "{unheard:?}"
        );
    }
}

#[test]
fn a_call_that_ends_during_a_change() {
    for (weather, seeds) in WEATHERS {
        for seed in 0..seeds.max(60) {
            let mut line = talking(weather, seed);
            let n = seed as usize;
            let change = [Change::Hold, Change::Move, Change::Ask][n % 3];
            let (who, ends) = (n % 2, n / 2 % 2);
            line.wants(who, change);
            line.run(Duration::from_millis([0, 1, 2, 30, 700][n % 5]));
            line.hang_up(ends);
            line.run(35 * SECOND);
            assert_eq!(ended(&line, seed)[ends], End::HungUpHere, "seed {seed}");
            line.close(seed);
        }
    }
}

/// One line of a message.
fn in_line(text: &str, name: &str, from: &str, to: &str) -> String {
    let lines = text.split("\r\n").map(|line| match line {
        line if line.starts_with(name) => line.replacen(from, to, 1),
        line => line.to_owned(),
    });
    lines.collect::<Vec<_>>().join("\r\n")
}

fn with_body(text: &str, change: impl FnOnce(&str) -> String) -> String {
    let mut message = Message::read(text.as_bytes()).unwrap();
    message.body = change(&message.body);
    String::from_utf8(message.write()).unwrap()
}

fn with_number(text: &str, change: impl Fn(u64) -> u64) -> String {
    let message = Message::read(text.as_bytes()).unwrap();
    let number = message.cseq().unwrap().0;
    let [from, to] = [number, change(number)].map(|number| number.to_string());
    in_line(text, "CSeq: ", &from, &to)
}

/// The same as at the beginning of a call, and what only a change can do wrong.
#[test]
fn they_complain_about_a_wrong_change() {
    type Wrong = fn(&str) -> String;
    let cases: [(Change, &str, Wrong, &str); 21] = [
        (
            Change::Hold,
            "INVITE",
            |it| with_number(it, |_| 1),
            "CSeq is not higher",
        ),
        (
            Change::Hold,
            "INVITE",
            |it| with_number(it, |number| number - 1),
            "CSeq is not higher",
        ),
        (
            Change::Hold,
            "INVITE",
            |it| in_line(it, "From: ", ";tag=", ";tag=x"),
            "a second INVITE for a call that we know",
        ),
        (
            Change::Hold,
            "INVITE",
            |it| in_line(it, "To: ", ";tag=", ";tag=x"),
            "a second INVITE for a call that we know",
        ),
        (
            Change::Hold,
            "INVITE",
            |it| it.replacen("INVITE sip:phone1@", "INVITE sip:101@", 1),
            "not to our contact",
        ),
        (
            Change::Hold,
            "INVITE",
            |it| it.replacen("o=- 7 2 ", "o=- 7 1 ", 1),
            "its number went from 1 to 1",
        ),
        (
            Change::Hold,
            "INVITE",
            |it| it.replacen("o=- 7 2 ", "o=- 7 0 ", 1),
            "its number went from 1 to 0",
        ),
        (
            Change::Hold,
            "INVITE",
            |it| it.replacen("o=- 7 2 ", "o=- 7 3 ", 1),
            "its number went from 1 to 3",
        ),
        (
            Change::GoOn,
            "INVITE",
            |it| it.replacen("o=- 7 1 ", "o=- 7 2 ", 1),
            "the number 2 for what was said before",
        ),
        (
            Change::Hold,
            "INVITE",
            |it| it.replacen("o=- 7 ", "o=- 8 ", 1),
            "the origin",
        ),
        (
            Change::Hold,
            "INVITE",
            |it| it.replacen("c=IN IP4 192.168.1.1", "c=IN IP4 192.168.1.9", 1),
            "our sound is to go to 192.168.1.9",
        ),
        (
            Change::Hold,
            "SIP/2.0 200",
            |it| it.replacen("RTP/AVP 8 101", "RTP/AVP 9 101", 1),
            "codec 9, which we did not offer",
        ),
        (
            Change::Hold,
            "SIP/2.0 200",
            |it| it.replacen("a=recvonly", "a=inactive", 1),
            "a=inactive is no answer to a=sendonly",
        ),
        (
            Change::Hold,
            "SIP/2.0 200",
            |it| it.replacen("o=- 7 2 ", "o=- 7 9 ", 1),
            "its number went from 1 to 9",
        ),
        (
            Change::Hold,
            "SIP/2.0 200",
            |it| it.replacen("Contact: ", "X-Contact: ", 1),
            "without Contact",
        ),
        (
            Change::Hold,
            "ACK",
            |it| {
                let to = "192.168.1.1:20000".parse().unwrap();
                with_body(it, |_| talk::describe(to, &[8, talk::KEYS], 20, 2))
            },
            "a description that nobody has asked for",
        ),
        (
            Change::Hold,
            "ACK",
            |it| in_line(it, "CSeq: ", " ACK", "0 ACK"),
            "another CSeq",
        ),
        (
            Change::Ask,
            "SIP/2.0 200",
            |it| with_body(it, |_| String::new()),
            "no end of line",
        ),
        (
            Change::Ask,
            "ACK",
            |it| with_body(it, |_| String::new()),
            "without the answer to our offer",
        ),
        (
            Change::Ask,
            "ACK",
            |it| it.replacen("RTP/AVP 8 101", "RTP/AVP 9 101", 1),
            "codec 9, which we did not offer",
        ),
        (
            Change::Ask,
            "ACK",
            |it| it.replacen("a=sendrecv", "a=recvonly", 1),
            "a=recvonly is no answer to a=sendrecv",
        ),
    ];
    for (n, (change, start, wrong, wanted)) in cases.into_iter().enumerate() {
        let mut line = talking(Weather::Fine, 1);
        line.wants(0, change);
        // Without the fault, nobody complains.
        line.run(SECOND);
        assert_eq!(line.complaints(), "", "{n}");

        let mut line = talking(Weather::Fine, 1);
        line.change = Box::new(move |_, text| {
            let is_it = text.starts_with(start);
            Some(if is_it { wrong(&text) } else { text })
        });
        line.wants(0, change);
        line.run(SECOND);
        let complaints = line.complaints();
        assert!(complaints.contains(wanted), "{n}, {wanted}: {complaints}");
    }
}

/// The office does that when offers cross, so a test can allow it. Nothing else changes.
#[test]
fn a_number_that_jumps_is_counted_on_its_own() {
    // Something new has the number 2. What was said before still has the number 1.
    let new = [0, 1, 2, 3, 9].map(|number| (Change::Hold, 2, number, number > 1));
    let same = [0, 1, 2, 3, 9].map(|number| (Change::GoOn, 1, number, number % 2 == 1));
    for (change, right, number, is_good) in new.into_iter().chain(same) {
        let mut line = talking(Weather::Fine, 1);
        line.change = Box::new(move |_, text| {
            let is_it = text.starts_with("INVITE");
            let (from, to) = (format!("o=- 7 {right} "), format!("o=- 7 {number} "));
            Some(if is_it {
                text.replacen(&from, &to, 1)
            } else {
                text
            })
        });
        line.wants(0, change);
        line.run(SECOND);
        let phone = &line.phones[1];
        let what = format!("{change:?}, {number}");
        assert_eq!(phone.jumps.len(), usize::from(number > 2), "{what}");
        assert_eq!(phone.complaints.is_empty(), is_good, "{what}");
        let holds = is_good && change == Change::Hold;
        let way = [Direction::BOTH, Direction::HEARS][usize::from(holds)];
        assert_eq!(line.call(1).terms.way, way, "{what}");
    }
}

/// An INVITE that never came had a CSeq of its own, and what was in it may have had a number.
#[test]
fn what_got_lost_explains_a_number() {
    for (lost, number, is_jump) in [(0, 3, true), (1, 3, false), (1, 4, true), (2, 4, false)] {
        let mut line = talking(Weather::Fine, 1);
        line.change = Box::new(move |_, text| {
            if !text.starts_with("INVITE") {
                return Some(text);
            }
            let text = with_number(&text, |number| number + lost);
            let next = format!("o=- 7 {number} ");
            Some(text.replacen("o=- 7 2 ", &next, 1))
        });
        line.wants(0, Change::Hold);
        line.run(SECOND / 10);
        let phone = &line.phones[1];
        assert!(phone.complaints.is_empty(), "{:?}", phone.complaints);
        assert_eq!(phone.jumps.len(), usize::from(is_jump), "{lost}, {number}");
    }
}

/// One that was sent before the other phone knew the end is nobody's fault.
#[test]
fn an_invite_for_a_call_that_is_over() {
    for (ends, before, has_sent_one) in [
        // The phone that sends it has hung up itself.
        (0, 0, false),
        // It has heard long ago that the other one has hung up.
        (1, 33, false),
        (1, 0, true),
    ] {
        let mut line = talking(Weather::Fine, 1);
        line.hang_up(ends);
        line.run(before * SECOND);
        line.run(SECOND);
        if has_sent_one {
            line.invite_from_the_first();
        }
        assert!(line.phones[1].complaints.is_empty(), "{before}");
        line.invite_from_the_first();
        let complaints = line.phones[1].complaints.join("\n");
        assert!(complaints.contains("a call that is over"), "{complaints}");
    }
}
