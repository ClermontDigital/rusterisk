use std::{sync::LazyLock, time::Instant};

use proptest::prelude::*;
use types::Repeatable;

use super::*;
use crate::browser::{Browser, Heard};

/// Making one takes a moment, and they do not change.
static IDENTITIES: LazyLock<[Arc<Identity>; 3]> =
    LazyLock::new(|| [(); 3].map(|()| Arc::new(Identity::new(Instant::now()).unwrap())));

const HOME: &str = "203.0.113.5:50000";
const CAFE: &str = "198.51.100.9:40000";

fn at(place: &str) -> SocketAddr {
    place.parse().unwrap()
}

fn sound(number: u16) -> Vec<u8> {
    let mut packet = vec![0x80, 8];
    packet.extend(number.to_be_bytes());
    packet.extend([0, 0, 0, 1, 0, 0, 0, 2]);
    packet.extend([0xd5; 160]);
    packet
}

fn report() -> Vec<u8> {
    vec![0x80, 201, 0, 1, 0, 0, 0, 2]
}

/// One of ours and one browser, with nothing in between.
struct World {
    now: Duration,
    random: Repeatable,
    door: Door,
    browser: Browser,
    /// What the browser has heard.
    heard: Vec<Heard>,
    /// How many packets went to which address.
    sent: Vec<(SocketAddr, Vec<u8>)>,
}

impl World {
    /// Both have the SDP of the other.
    fn new() -> Self {
        let mut world = Self::unknown();
        world.tell();
        world
    }

    fn unknown() -> Self {
        let mut random = Repeatable::new(1);
        let [ours, theirs, _] = &*IDENTITIES;
        let words = Words::new(&mut random);
        let mut browser = Browser::new(theirs, at(HOME), Words::new(&mut random));
        browser.knows(words.clone(), ours.print());
        Self {
            now: Duration::from_secs(100),
            door: Door::new(ours, words),
            random,
            browser,
            heard: Vec::new(),
            sent: Vec::new(),
        }
    }

    fn tell(&mut self) {
        self.door
            .knows(self.browser.words.clone(), self.browser.print());
    }

    fn wait(&mut self, seconds: f64) {
        self.now += Duration::from_secs_f64(seconds);
    }

    /// A packet comes to us from there. What we send goes to the browser if it is there.
    fn comes(&mut self, from: SocketAddr, packet: &[u8]) -> Result<Got, Failed> {
        let mut out = Vec::new();
        let mut got = Got::Nothing;
        if named(packet).is_some() {
            let fresh = self.fresh();
            self.door.asked(self.now, from, packet, fresh, &mut out);
        } else if is_answer(packet) {
            self.door.answered(self.now, from, packet);
        } else {
            let mut packet = packet.to_vec();
            got = self.door.received(self.now, from, &mut packet, &mut out)?;
        }
        let later = self.goes(out)?;
        Ok(if later == Got::Nothing { got } else { later })
    }

    fn fresh(&mut self) -> Id {
        let mut fresh = Id::default();
        self.random.fill(&mut fresh);
        fresh
    }

    fn goes(&mut self, out: Vec<(SocketAddr, Vec<u8>)>) -> Result<Got, Failed> {
        let mut got = Got::Nothing;
        for (to, packet) in out {
            self.sent.push((to, packet.clone()));
            if to != self.browser.address {
                continue;
            }
            let mut replies = Vec::new();
            let heard = self
                .browser
                .receive(self.now, &packet, &mut replies)
                .unwrap();
            self.heard.push(heard);
            for reply in replies {
                let more = self.comes(to, &reply)?;
                if more != Got::Nothing {
                    got = more;
                }
            }
        }
        Ok(got)
    }

    fn ask(&mut self) {
        let question = self.browser.ask();
        assert_eq!(
            self.comes(self.browser.address, &question),
            Ok(Got::Nothing)
        );
    }

    fn shake(&mut self) -> Result<Got, Failed> {
        let mut out = Vec::new();
        self.browser.due(self.now, &mut out).unwrap();
        let mut got = Got::Nothing;
        for packet in out {
            let more = self.comes(self.browser.address, &packet)?;
            if more != Got::Nothing {
                got = more;
            }
        }
        Ok(got)
    }

    fn ready() -> Self {
        let mut world = Self::new();
        world.ask();
        assert_eq!(world.shake(), Ok(Got::Ready));
        assert!(world.browser.is_ready() && world.door.is_ready());
        world.sent.clear();
        world.heard.clear();
        world
    }

    /// We say something. Gives where it went.
    fn says(&mut self, number: u16) -> Option<SocketAddr> {
        let sealed = self.door.seal(self.now, sound(number))?;
        let to = sealed.0;
        self.goes(vec![sealed]).unwrap();
        Some(to)
    }

    /// The browser says something from there.
    fn hears(&mut self, from: SocketAddr, number: u16) -> Got {
        let sealed = self.browser.seal(sound(number)).unwrap();
        self.comes(from, &sealed).unwrap()
    }
}

#[test]
fn a_browser_finds_us_and_talks() {
    let mut world = World::new();
    assert_eq!(world.door.to(world.now), None);
    world.ask();
    // Our own question comes first.
    assert_eq!(world.heard, [Heard::Question, Heard::Answer(at(HOME))]);
    assert!(world.door.has_proven(world.now, at(HOME)));
    assert_eq!(world.says(1), None, "without a key");
    assert_eq!(world.shake(), Ok(Got::Ready));

    world.heard.clear();
    assert_eq!(world.says(1), Some(at(HOME)));
    let (to, sealed) = world.door.seal_report(world.now, report()).unwrap();
    assert_eq!(world.goes(vec![(to, sealed)]), Ok(Got::Nothing));
    let expected = [Heard::Sound(sound(1)), Heard::Report(report())];
    assert_eq!(world.heard, expected);

    assert_eq!(world.hears(at(HOME), 1), Got::Sound(sound(1).len()));
    let sealed = world.browser.seal_report(report()).unwrap();
    assert_eq!(
        world.comes(at(HOME), &sealed),
        Ok(Got::Report(report().len()))
    );
}

/// It can hear of us sooner than we do of it, and begins at once.
#[test]
fn a_browser_can_be_early() {
    let mut world = World::unknown();
    world.ask();
    assert_eq!(world.heard, [Heard::Answer(at(HOME))]);
    assert_eq!(world.shake(), Ok(Got::Nothing));
    assert!(!world.browser.is_ready());

    // Now we can ask whether it is there, and do not wait for its next question.
    world.tell();
    assert!(world.door.next_due().is_some_and(|due| due <= world.now));
    let mut out = Vec::new();
    assert_eq!(world.door.due(world.now, &mut out), Ok(Got::Nothing));
    assert_eq!(out.len(), 1);
    world.goes(out).unwrap();
    assert_eq!(world.heard.last(), Some(&Heard::Question));
    assert!(world.door.has_proven(world.now, at(HOME)));
    assert_eq!(world.door.next_due(), None);
    let mut got = Got::Nothing;
    for _ in 0..40 {
        world.wait(0.05);
        got = world.shake().unwrap();
        if got != Got::Nothing {
            break;
        }
    }
    assert_eq!(got, Got::Ready);
}

#[test]
fn whoever_does_not_know_the_password_gets_nothing() {
    let mut world = World::ready();
    let us = world.door.ours().clone();
    let them = world.browser.words.clone();
    let good = (us.name.as_str(), them.name.as_str());
    let wrong = "x".repeat(24);
    for (names, password) in [
        (good, wrong.as_str()),
        (good, them.password.as_str()),
        ((us.name.as_str(), "someone"), us.password.as_str()),
        (("someone", them.name.as_str()), us.password.as_str()),
        ((them.name.as_str(), us.name.as_str()), us.password.as_str()),
    ] {
        let question = stun::question([1; 12], names, password, true);
        world.comes(at(CAFE), &question).unwrap();
        assert_eq!(world.sent, [], "{names:?}");
        assert_eq!(world.door.addresses().collect::<Vec<_>>(), [at(HOME)]);
    }
    // Neither with sound nor with a handshake from elsewhere.
    assert_eq!(world.hears(at(CAFE), 1), Got::Nothing);
    assert_eq!(world.comes(at(CAFE), &[22; 100]), Ok(Got::Nothing));
    assert_eq!(world.sent, []);
}

/// Somebody who knows a call could give the address of somebody else, who would get the sound.
/// And a question can be sent again by whoever has seen it, from one address or from many.
#[test]
fn an_address_that_does_not_answer_gets_no_sound() {
    let mut world = World::ready();
    let us = world.door.ours().clone();
    let theirs = world.browser.words.name.clone();
    // Each has a question of its own: the same one from two addresses would be a repeated one.
    let ask = |id: u8| stun::question([id; 12], (&us.name, &theirs), &us.password, true);
    let question = ask(1);
    world.wait(1.0);
    for port in 0..20 {
        world.comes(at(CAFE), &question).unwrap();
        let from = SocketAddr::from(([198, 51, 100, 9], 1000 + u16::from(port)));
        world.comes(from, &ask(port + 2)).unwrap();
        world.wait(0.05);
    }
    assert!(!world.door.has_proven(world.now, at(CAFE)));
    assert_eq!(world.door.addresses().count(), APP_ADDRESSES_PER_LEG);
    let went: Vec<_> = (0..50).filter_map(|number| world.says(number)).collect();
    assert_eq!(went, vec![at(HOME); 50]);

    // Nor when the one that has answered has been silent for too long.
    world.wait(APP_ADDRESS_GOOD_FOR.as_secs_f64() - 3.0);
    world.comes(at(CAFE), &question).unwrap();
    assert_eq!(world.says(50), Some(at(HOME)));
    world.wait(1.0);
    world.comes(at(CAFE), &question).unwrap();
    assert_eq!(world.says(51), None);
    // All that has gone elsewhere are our answers and our own questions.
    let elsewhere = world.sent.iter().filter(|(to, _)| *to != at(HOME));
    let (mut answers, mut questions) = (0, 0);
    for (_, packet) in elsewhere {
        match (is_answer(packet), named(packet).is_some()) {
            (true, _) => answers += 1,
            (_, true) => questions += 1,
            _ => panic!("something else has gone to an address that has not answered"),
        }
    }
    assert_eq!(answers, 42);
    assert!(questions > 0);
}

/// A browser never sends one question from two addresses. Whoever has overheard one and sends it
/// again from elsewhere takes no place and none of the questions that we have for new addresses,
/// so a page that has moved is still asked at once.
#[test]
fn a_question_that_is_repeated_from_elsewhere_gets_nothing() {
    let mut world = World::ready();
    world.wait(1.0);
    let question = world.browser.ask();
    world.comes(at(HOME), &question).unwrap();
    world.sent.clear();
    for port in 0..100 {
        let from = SocketAddr::from(([198, 51, 100, 9], 1000 + port));
        assert_eq!(world.comes(from, &question), Ok(Got::Nothing));
    }
    assert_eq!(world.sent, []);
    assert_eq!(world.door.addresses().collect::<Vec<_>>(), [at(HOME)]);
    // From where it came first, the same one is answered again.
    world.comes(at(HOME), &question).unwrap();
    assert!(world.sent.iter().any(|(_, packet)| is_answer(packet)));
    // And the page is asked at once where it is next.
    world.browser.address = at(CAFE);
    world.ask();
    assert!(world.door.has_proven(world.now, at(CAFE)));
}

/// Nor after many other questions, which is some minutes of a call.
#[test]
fn a_question_is_still_known_after_many_others() {
    let mut world = World::ready();
    world.wait(1.0);
    let first = world.browser.ask();
    world.comes(at(HOME), &first).unwrap();
    for _ in 0..200 {
        let question = world.browser.ask();
        world.comes(at(HOME), &question).unwrap();
    }
    world.sent.clear();
    assert_eq!(world.comes(at(CAFE), &first), Ok(Got::Nothing));
    assert_eq!(world.sent, []);
    assert_eq!(world.door.addresses().collect::<Vec<_>>(), [at(HOME)]);
}

/// However many addresses ask, a call has only so many questions of ours in a second for those
/// that have not answered. Each gets its answer.
#[test]
fn many_addresses_together_are_asked_little() {
    let mut world = World::new();
    world.ask();
    let us = world.door.ours().clone();
    let theirs = world.browser.words.name.clone();
    let ask = |id: u8| stun::question([id; 12], (&us.name, &theirs), &us.password, false);
    world.wait(1.0);
    world.sent.clear();
    for port in 0..100 {
        let from = SocketAddr::from(([198, 51, 100, 9], 1000 + u16::from(port)));
        world.comes(from, &ask(port + 1)).unwrap();
    }
    let ours = |sent: &[(SocketAddr, Vec<u8>)]| {
        let questions = sent.iter().filter(|(_, packet)| named(packet).is_some());
        questions.count()
    };
    let most = usize::from(UNPROVEN_CHECKS_PER_SECOND);
    assert_eq!(ours(&world.sent), most);
    assert_eq!(world.sent.len(), 100 + most);

    // What is repeated counts among them, and it ends.
    world.sent.clear();
    let begun = world.now;
    while let Some(due) = world.door.next_due() {
        assert!(due > world.now);
        world.now = due;
        let mut out = Vec::new();
        assert_eq!(world.door.due(world.now, &mut out), Ok(Got::Nothing));
        world.sent.extend(out);
    }
    assert!(world.now - begun < Duration::from_secs(4));
    assert_eq!(ours(&world.sent), world.sent.len());
    assert!(
        (1..=4 * most).contains(&world.sent.len()),
        "{}",
        world.sent.len()
    );
    // The one that has answered is asked as before.
    world.wait(ASK_AGAIN.as_secs_f64());
    world.heard.clear();
    world.ask();
    assert_eq!(world.heard, [Heard::Question, Heard::Answer(at(HOME))]);
}

/// Keys alone do not say that somebody hears us. An address has to have answered as well, and
/// not too long ago.
#[test]
fn nobody_hears_us_unless_an_address_has_answered_lately() {
    let mut world = World::ready();
    assert!(world.door.is_heard(world.now));
    world.wait(APP_ADDRESS_GOOD_FOR.as_secs_f64());
    assert!(world.door.is_ready() && !world.door.is_heard(world.now));
    // That it asks does not say it either.
    world.browser.answers = false;
    world.ask();
    assert!(!world.door.is_heard(world.now));
    world.browser.answers = true;
    world.wait(REPEAT_AFTER.as_secs_f64());
    world.ask();
    assert!(world.door.is_heard(world.now));
}

/// A question shows nothing about who has sent it. So it begins no handshake, and what the
/// browser repeats counts once it has answered ours.
#[test]
fn a_handshake_begins_only_where_somebody_has_answered() {
    let mut world = World::new();
    world.browser.answers = false;
    world.ask();
    assert_eq!(world.shake(), Ok(Got::Nothing));
    assert!(!world.door.is_ready() && !world.browser.is_ready());
    assert!(world.sent.iter().all(|(_, packet)| stun::is_stun(packet)));
    assert_eq!(world.sent.len(), 2);

    world.browser.answers = true;
    world.wait(REPEAT_AFTER.as_secs_f64());
    world.ask();
    assert!(world.door.has_proven(world.now, at(HOME)));
    let mut got = Got::Nothing;
    for _ in 0..40 {
        world.wait(0.05);
        got = world.shake().unwrap();
        if got != Got::Nothing {
            break;
        }
    }
    assert_eq!(got, Got::Ready);
    assert_eq!(world.says(1), Some(at(HOME)));
}

/// An answer that it could not have has to be made up.
#[test]
fn an_answer_needs_our_question_and_the_password() {
    let mut world = World::new();
    world.browser.answers = false;
    world.ask();
    let asked = world.sent[0].1.clone();
    let id = Message::read(&asked).unwrap().id;
    let password = world.browser.words.password.clone();
    let us = world.door.ours().password.clone();
    for (from, id, password) in [
        (HOME, id, us.as_str()),
        (HOME, [0; 12], password.as_str()),
        (CAFE, id, password.as_str()),
    ] {
        let answer = stun::answer(id, at(HOME), password);
        assert!(!world.door.answered(world.now, at(from), &answer));
    }
    // Until then the same question is asked again. Not at once: ours has its own times.
    world.ask();
    assert_eq!(world.sent.len(), 3);
    world.wait(REPEAT_AFTER.as_secs_f64());
    world.ask();
    assert_eq!(world.sent[3].1, asked);
    let answer = stun::answer(id, at(HOME), &password);
    assert!(world.door.answered(world.now, at(HOME), &answer));
    // It counts once.
    assert!(!world.door.answered(world.now, at(HOME), &answer));
    world.sent.clear();
    world.ask();
    assert_eq!(world.sent.len(), 1);
    world.wait(ASK_AGAIN.as_secs_f64());
    world.ask();
    assert_eq!(world.sent.len(), 3);
    assert_ne!(Message::read(&world.sent[1].1).unwrap().id, id);
}

/// Our question or its answer can get lost, and a browser that has its answer asks again only
/// seconds later.
#[test]
fn our_question_goes_again_until_it_is_answered() {
    let mut world = World::new();
    world.browser.answers = false;
    world.ask();
    let asked = world.sent[0].clone();
    assert_eq!(asked.0, at(HOME));
    world.sent.clear();
    let begun = world.now;
    let mut after = Vec::new();
    while let Some(due) = world.door.next_due() {
        assert!(due > world.now);
        world.now = due;
        let mut out = Vec::new();
        assert_eq!(world.door.due(world.now, &mut out), Ok(Got::Nothing));
        // The same one, so that an answer to any of them counts.
        assert_eq!(out, std::slice::from_ref(&asked));
        after.push((world.now - begun).as_millis());
    }
    assert_eq!(after, [250, 500, 1000, 1500, 2500, 3500]);
    assert_eq!(after.len(), usize::from(CHECKS_AGAIN));
    assert!(!world.door.has_proven(world.now, at(HOME)));

    // The next question of theirs begins it anew, and an answer ends it.
    world.ask();
    assert_eq!(world.sent[0], asked);
    assert_eq!(world.door.next_due(), Some(world.now + REPEAT_AFTER));
    world.browser.answers = true;
    world.now += REPEAT_AFTER;
    let mut out = Vec::new();
    world.door.due(world.now, &mut out).unwrap();
    world.goes(out).unwrap();
    assert!(world.door.has_proven(world.now, at(HOME)));
    assert_eq!(world.door.next_due(), None);
}

/// Nothing goes on to an address from which nothing has come for too long.
#[test]
fn our_question_does_not_go_to_whoever_is_silent() {
    let mut world = World::unknown();
    world.ask();
    world.wait(APP_ADDRESS_GOOD_FOR.as_secs_f64());
    world.tell();
    let mut out = Vec::new();
    assert_eq!(world.door.due(world.now, &mut out), Ok(Got::Nothing));
    assert_eq!(out, []);
    assert_eq!(world.door.next_due(), None);
}

#[test]
fn a_phone_that_goes_from_one_network_to_the_other_takes_its_sound_along() {
    let mut world = World::ready();
    assert_eq!(world.says(1), Some(at(HOME)));
    world.wait(1.0);
    // It looks whether there is a way first.
    world.browser.address = at(CAFE);
    world.browser.nominates = false;
    world.ask();
    assert_eq!(world.says(2), Some(at(HOME)));
    assert_eq!(world.hears(at(CAFE), 1), Got::Sound(172));
    world.browser.nominates = true;
    world.ask();
    assert_eq!(world.says(3), Some(at(CAFE)));
    // And back.
    world.wait(1.0);
    world.browser.address = at(HOME);
    world.ask();
    assert_eq!(world.says(4), Some(at(HOME)));
}

#[test]
fn whoever_is_silent_for_too_long_gets_nothing_any_more() {
    let mut world = World::ready();
    for number in 0..10 {
        world.wait(5.0);
        world.ask();
        assert_eq!(world.says(number), Some(at(HOME)));
    }
    world.wait(29.0);
    assert_eq!(world.says(20), Some(at(HOME)));
    world.wait(1.0);
    assert_eq!(world.says(21), None);
    // Its questions alone do not help, somebody else can have the address by now.
    world.browser.answers = false;
    world.ask();
    assert_eq!(world.says(22), None);
    world.browser.answers = true;
    world.wait(REPEAT_AFTER.as_secs_f64());
    world.ask();
    assert_eq!(world.says(23), Some(at(HOME)));
}

#[test]
fn there_are_never_too_many_addresses() {
    let mut world = World::ready();
    let us = world.door.ours().clone();
    let theirs = world.browser.words.name.clone();
    let mut known = vec![at(HOME)];
    for port in 1..100 {
        world.wait(0.01);
        let from = SocketAddr::from(([198, 51, 100, 9], u16::from(port)));
        let question = stun::question([port; 12], (&us.name, &theirs), &us.password, false);
        let mut out = Vec::new();
        let (now, fresh) = (world.now, world.fresh());
        let asked = world
            .door
            .asked(now, from, &question, fresh, &mut out)
            .unwrap();
        known.push(from);
        known.retain(|address| Some(*address) != asked.gone);
        assert_eq!(world.door.addresses().collect::<Vec<_>>(), known);
        assert!(known.len() <= APP_ADDRESSES_PER_LEG);
    }
    assert_eq!(known.len(), APP_ADDRESSES_PER_LEG);
    // The one in use has stayed.
    assert_eq!(world.says(1), Some(at(HOME)));
}

#[test]
fn a_restart_keeps_the_sound_until_the_new_words_are_used() {
    let mut world = World::ready();
    let old = world.door.ours().clone();
    let new = Words::new(&mut world.random);
    let theirs = Words::new(&mut world.random);
    assert!(!world.door.is_restart(&world.browser.words));
    assert!(world.door.is_restart(&theirs));
    world.door.restart(new.clone());
    assert_eq!(world.door.ours(), &new);
    let names: Vec<_> = world.door.names().map(str::to_owned).collect();
    assert_eq!(names, [old.name.clone(), new.name.clone()]);
    // It has not heard of it yet.
    world.wait(5.0);
    world.ask();
    assert_eq!(world.says(1), Some(at(HOME)));

    world.browser.words = theirs;
    let print = IDENTITIES[0].print();
    world.browser.knows(new.clone(), print);
    world.tell();
    world.browser.address = at(CAFE);
    world.ask();
    assert_eq!(world.says(2), Some(at(CAFE)));
    assert_eq!(
        world.heard.last(),
        Some(&Heard::Sound(sound(2))),
        "the same keys"
    );
    assert_eq!(world.door.names().collect::<Vec<_>>(), [new.name.as_str()]);
    let old = stun::question(
        [1; 12],
        (&old.name, &world.browser.words.name),
        &old.password,
        true,
    );
    world.sent.clear();
    world.comes(at(HOME), &old).unwrap();
    assert_eq!(world.sent, []);
}

/// Such as a page that was loaded anew in a call.
#[test]
fn another_certificate_means_other_keys() {
    let mut world = World::ready();
    let old = world.browser.seal(sound(1)).unwrap();
    let mut browser = Browser::new(&IDENTITIES[2], at(CAFE), Words::new(&mut world.random));
    let new = Words::new(&mut world.random);
    world.door.restart(new.clone());
    browser.knows(new, IDENTITIES[0].print());
    world.browser = browser;
    world.tell();
    // Until then the old one can be heard.
    assert_eq!(world.comes(at(HOME), &old), Ok(Got::Sound(172)));
    world.ask();
    assert_eq!(world.shake(), Ok(Got::Ready));
    world.heard.clear();
    assert_eq!(world.says(1), Some(at(CAFE)));
    assert_eq!(world.heard, [Heard::Sound(sound(1))]);
    assert_eq!(world.hears(at(CAFE), 1), Got::Sound(172));
}

#[test]
fn a_wrong_certificate_ends_it() {
    let mut world = World::unknown();
    let words = world.browser.words.clone();
    world.door.knows(words, IDENTITIES[2].print());
    world.ask();
    assert_eq!(world.shake(), Err(Failed::WrongCertificate));
    assert!(!world.door.is_ready());
}

#[test]
fn a_handshake_that_stops_is_repeated_and_then_ends() {
    let mut world = World::new();
    world.ask();
    let mut out = Vec::new();
    world.browser.due(world.now, &mut out).unwrap();
    // The browser hears nothing of it.
    let address = std::mem::replace(&mut world.browser.address, at(CAFE));
    for packet in out {
        assert_eq!(world.comes(address, &packet), Ok(Got::Nothing));
    }
    let first = world.sent.len();
    let result = loop {
        world.now = world.door.next_due().unwrap();
        let mut out = Vec::new();
        let done = world.door.due(world.now, &mut out);
        world.goes(out).unwrap();
        if done != Ok(Got::Nothing) {
            break done;
        }
    };
    assert_eq!(result, Err(Failed::Handshake));
    assert!(world.sent.len() > first);
    assert!(world.sent.iter().all(|(to, _)| *to == address));
}

#[test]
fn words_are_as_the_rfc_wants_them() {
    let mut random = Repeatable::new(3);
    let words = Words::new(&mut random);
    assert_eq!((words.name.len(), words.password.len()), (8, 24));
    assert_ne!(words, Words::new(&mut random));
    assert_eq!(
        Words::read(&words.name, &words.password),
        Some(words.clone())
    );
    let text = format!("{words:?}");
    assert!(text.contains(&words.name) && !text.contains(&words.password));
    let good = "a".repeat(22);
    for (name, password) in [
        ("abc", good.as_str()),
        ("abcd", &good[1..]),
        ("ab:d", &good),
        ("ab d", &good),
        ("abcd", "aaaaaaaaaaaaaaaaaaaaaa\r"),
        (&"a".repeat(257), &good),
        ("abcd", &"a".repeat(257)),
    ] {
        assert_eq!(Words::read(name, password), None, "{name}");
    }
    assert!(Words::read("ab+/", &good).is_some());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn nothing_breaks_it(
        packets in proptest::collection::vec(
            (any::<bool>(), proptest::collection::vec(any::<u8>(), 0..120)), 0..20,
        ),
    ) {
        let mut world = World::ready();
        for (is_home, packet) in packets {
            let from = at(if is_home { HOME } else { CAFE });
            let got = world.comes(from, &packet);
            prop_assert_eq!(got, Ok(Got::Nothing));
            prop_assert_eq!(world.door.addresses().count(), 1);
        }
        // It goes on all the same.
        prop_assert_eq!(world.hears(at(HOME), 9), Got::Sound(172));
        prop_assert_eq!(world.says(9), Some(at(HOME)));
    }
}
