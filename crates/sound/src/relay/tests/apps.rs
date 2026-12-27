//! Apps and browsers. Everything of theirs comes to one port, sealed, and from wherever they are.

use std::{sync::LazyLock, time::Instant};

use sealed::{
    Print,
    browser::{self, Browser},
};

use types::limits::{CHECKS_AGAIN, CUT_OFF_FOR, QUIET_BEFORE_ASKING};

use super::*;

/// Ours, and those of two browsers. Making one takes a moment.
static IDENTITIES: LazyLock<[Arc<Identity>; 3]> =
    LazyLock::new(|| [(); 3].map(|()| Arc::new(Identity::new(Instant::now()).unwrap())));

const PUBLIC: &str = "203.0.113.1";
const HOME: &str = "198.51.100.5:50000";
const CAFE: &str = "198.51.100.9:40000";

/// A browser in a call. It talks as soon as it has the keys.
struct Page {
    browser: Browser,
    heard: Vec<browser::Heard>,
    /// How many packets it has said.
    said: u16,
}

impl Page {
    fn new(who: usize, at: &str) -> Self {
        let words = Words::new(&mut Repeatable::new(who as u64));
        Self {
            browser: Browser::new(&IDENTITIES[who], at.parse().unwrap(), words),
            heard: Vec::new(),
            said: 0,
        }
    }

    /// Its offer, or its answer if it is `active`.
    fn sdp(&self, setup: &str) -> String {
        let Words { name, password } = &self.browser.words;
        let print = self.browser.print();
        format!(
            "v=0\r\no=- 1 1 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\na=group:BUNDLE 0\r\n\
             m=audio 9 UDP/TLS/RTP/SAVPF 8 0 101\r\nc=IN IP4 0.0.0.0\r\na=ice-ufrag:{name}\r\n\
             a=ice-pwd:{password}\r\na=fingerprint:sha-256 {print}\r\na=setup:{setup}\r\n\
             a=mid:0\r\na=sendrecv\r\na=rtcp-mux\r\na=rtpmap:101 telephone-event/8000\r\n"
        )
    }

    /// What we have told it.
    fn reads(&mut self, sdp: &str) {
        let value = |name: &str| line(sdp, name)[name.len()..].to_owned();
        let words = Words::read(&value("a=ice-ufrag:"), &value("a=ice-pwd:")).unwrap();
        let print = Print::read(&value("a=fingerprint:sha-256 ")).unwrap();
        self.browser.knows(words, print);
    }

    fn at(&self) -> SocketAddr {
        self.browser.address
    }

    /// The next packet of what somebody says there, in A-law, and its sound.
    fn speaks(&mut self) -> (Vec<u8>, Vec<u8>) {
        self.said += 1;
        let sound = vec![self.said as u8; 160];
        let packet = rtp(8, self.said, u32::from(self.said) * 160, 9, &sound);
        (self.browser.seal(packet).unwrap(), sound)
    }

    /// The sound that has come since the last time.
    fn hears(&mut self) -> Vec<Vec<u8>> {
        let heard = std::mem::take(&mut self.heard);
        let sound = heard.into_iter().filter_map(|heard| match heard {
            browser::Heard::Sound(packet) => Some(packet[12..].to_vec()),
            _ => None,
        });
        sound.collect()
    }
}

impl Bench {
    fn with_apps(ports: impl IntoIterator<Item = u16>) -> Self {
        let mut bench = Self::new(ports);
        bench.sound.identity = Some(Arc::clone(&IDENTITIES[0]));
        bench.sound.public(Some(ip(PUBLIC)));
        bench
    }

    fn open_app(&mut self, leg: LegId, browser_at: Option<&str>) {
        let kind = SoundKind::App {
            browser_at: browser_at.map(|at| at.parse::<SocketAddr>().unwrap().ip()),
        };
        let wait = false;
        assert_eq!(self.order(SoundOrder::Open { leg, kind, wait }), []);
    }

    fn page_sends(&mut self, at: SocketAddr, mut packet: Vec<u8>) {
        let now = self.now();
        let port = APP_SOUND_PORT;
        self.sound
            .received(now, port, at, &mut packet, &mut self.out);
    }

    /// Carries everything between us and the pages until nobody has anything to say. What is for
    /// others stays in `out`.
    fn carry(&mut self, pages: &mut [&mut Page]) -> Vec<SoundEvent> {
        let mut others = Vec::new();
        loop {
            let mut back = Vec::new();
            for (port, to, packet) in std::mem::take(&mut self.out.packets) {
                let mut pages = pages.iter_mut();
                let Some(page) = pages.find(|page| page.at() == to) else {
                    others.push((port, to, packet));
                    continue;
                };
                assert_eq!(port, APP_SOUND_PORT);
                let mut replies = Vec::new();
                let heard = page.browser.receive(self.now, &packet, &mut replies);
                page.heard.push(heard.unwrap());
                back.extend(replies.into_iter().map(|reply| (to, reply)));
            }
            if back.is_empty() {
                self.out.packets = others;
                return std::mem::take(&mut self.out.events);
            }
            for (from, packet) in back {
                self.page_sends(from, packet);
            }
        }
    }

    /// It finds the way to us.
    fn finds(&mut self, page: &mut Page) -> Vec<SoundEvent> {
        let question = page.browser.ask();
        self.page_sends(page.at(), question);
        self.carry(&mut [page])
    }

    /// The same, and then both have keys.
    fn connects(&mut self, page: &mut Page) -> Vec<SoundEvent> {
        let mut events = self.finds(page);
        let mut out = Vec::new();
        page.browser.due(self.now, &mut out).unwrap();
        for packet in out {
            self.page_sends(page.at(), packet);
        }
        events.extend(self.carry(&mut [page]));
        assert!(page.browser.is_ready());
        events
    }

    /// A page calls the phone B, which has answered. The page has not looked for us yet.
    fn page_calls(&mut self, page: &mut Page) -> String {
        self.open_app(A, Some(&page.at().to_string()));
        self.take_offer(A, &page.sdp("actpass"));
        self.open(B, B_IP);
        let offer = self.make_offer(B, A);
        assert_eq!(line(&offer, "m="), "m=audio 10002 RTP/AVP 8 0 101");
        self.take_answer(B, &sdp(B_IP, 6000, "8 0 101"));
        let answer = self.make_answer(A, B);
        page.reads(&answer);
        self.join(A, B);
        answer
    }

    /// Whether the page and the phone B hear each other, and nobody else anything.
    fn hear_page_and_phone(&mut self, page: &mut Page) {
        self.now += PACKET;
        page.hears();
        self.spoken += 1;
        let packet = rtp(8, self.spoken, u32::from(self.spoken) * 160, 1, &[7; 160]);
        let (now, at) = (self.now(), B_AT.parse().unwrap());
        let mut bytes = packet;
        self.sound
            .received(now, 10002, at, &mut bytes, &mut self.out);
        self.carry(&mut [page]);
        assert_eq!(page.hears(), [vec![7; 160]]);

        let (sealed, sound) = page.speaks();
        self.page_sends(page.at(), sealed);
        self.out.events.clear();
        let packets = std::mem::take(&mut self.out.packets);
        let [packet] = &packets[..] else {
            panic!("{packets:?}");
        };
        let heard = Heard::read(packet);
        assert_eq!((heard.port, heard.to.as_str()), (10002, B_AT));
        assert_eq!(heard.sound, sound);
    }
}

#[test]
fn a_browser_and_a_phone_hear_each_other() {
    let mut bench = Bench::with_apps([10000, 10002]);
    let mut page = Page::new(1, HOME);
    let answer = bench.page_calls(&mut page);
    assert_eq!(
        line(&answer, "m="),
        "m=audio 3478 UDP/TLS/RTP/SAVPF 8 0 101"
    );
    assert_eq!(line(&answer, "c="), "c=IN IP4 203.0.113.1");
    assert_eq!(line(&answer, "a=setup:"), "a=setup:passive");
    // Nothing goes to it before it has shown where it is.
    let packet = rtp(8, 1, 0, 1, b"1");
    assert_eq!(bench.packet(10002, B_AT, &packet), []);
    assert_eq!(bench.connects(&mut page), []);
    bench.hear_page_and_phone(&mut page);

    // The goodbye is sealed as well.
    bench.order(SoundOrder::Close { leg: A });
    bench.carry(&mut [&mut page]);
    let [browser::Heard::Report(report)] = &page.heard[..] else {
        panic!("{:?}", page.heard);
    };
    assert_eq!(report[1], 200);
    bench.close(B);
    assert!(bench.is_empty());
    assert!(bench.sound.names.is_empty() && bench.sound.places.is_empty());
}

/// A browser is told the address on whose side it is, and an app both.
#[test]
fn who_is_told_which_address() {
    let candidates = |browser_at: Option<&str>| {
        let mut bench = Bench::with_apps([10000]);
        bench.open_app(A, browser_at);
        let offer = bench.ours(A, OURS, None);
        assert_eq!(line(&offer, "a=setup:"), "a=setup:actpass");
        let lines = offer.lines().filter(|line| line.starts_with("a=candidate"));
        let addresses = lines.map(|line| line.split(' ').nth(4).unwrap().to_owned());
        addresses.collect::<Vec<_>>()
    };
    assert_eq!(candidates(Some(HOME)), [PUBLIC]);
    assert_eq!(candidates(Some(A_AT)), [OFFICE]);
    assert_eq!(candidates(None), [PUBLIC, OFFICE]);
}

/// Everything here comes from somebody who has read nothing of what the two have told each other.
#[test]
fn strangers_get_nothing() {
    let mut bench = Bench::with_apps([10000, 10002]);
    let mut page = Page::new(1, HOME);
    let answer = bench.page_calls(&mut page);
    let stranger = CAFE.parse().unwrap();

    let mut other = Page::new(2, CAFE);
    let right = answer.replace("a=ice-pwd:", "a=ice-pwd:x");
    let unknown = answer.replace("a=ice-ufrag:", "a=ice-ufrag:x");
    for text in [right, unknown] {
        other.reads(&text);
        let question = other.browser.ask();
        bench.page_sends(stranger, question);
    }
    let mut hello = Vec::new();
    other.browser.due(bench.now, &mut hello).unwrap();
    for packet in hello {
        bench.page_sends(stranger, packet);
    }
    let plain = rtp(8, 1, 0, 1, b"1");
    bench.page_sends(stranger, plain.clone());
    assert_eq!(bench.out, Out::default());
    assert!(bench.sound.places.is_empty());

    // Neither where the page is nor at the port that is kept for it, nothing counts that is not
    // sealed.
    bench.connects(&mut page);
    bench.page_sends(page.at(), plain.clone());
    for (port, from) in [(10000, HOME), (10000, CAFE), (10001, HOME)] {
        assert_eq!(bench.packet(port, from, &plain), []);
    }
    let (sealed, _) = page.speaks();
    assert_eq!(bench.packet(10000, HOME, &sealed), []);
    bench.page_sends(stranger, sealed);
    assert_eq!(bench.out, Out::default());
    bench.hear_page_and_phone(&mut page);
}

/// What it was to hear waits until it can.
#[test]
fn a_tone_waits_for_the_keys() {
    let mut bench = Bench::with_apps([10000]);
    let mut page = Page::new(1, HOME);
    bench.open_app(A, Some(HOME));
    bench.take_offer(A, &page.sdp("actpass"));
    let answer = bench.ours(A, THEIRS, None);
    page.reads(&answer);
    let clips = vec![Clip::Ringing];
    let repeat = true;
    let events = bench.order(SoundOrder::Play {
        leg: A,
        clips,
        repeat,
    });
    assert_eq!(events, []);
    assert_eq!(bench.listen(PACKET * 10), []);
    assert_eq!(bench.connects(&mut page), [SoundEvent::Ready { leg: A }]);
    for _ in 0..10 {
        bench.now = bench.sound.next_due().unwrap();
        let now = bench.now();
        bench.sound.due(now, &mut bench.out);
        bench.carry(&mut [&mut page]);
    }
    assert!(page.hears().len() >= 9);
}

/// And until the page has shown that it is where it says. Before that nothing but our answer and
/// our question goes to its address, and nothing of a handshake counts from there.
#[test]
fn a_tone_waits_until_somebody_is_there() {
    let mut bench = Bench::with_apps([10000]);
    let mut page = Page::new(1, HOME);
    bench.open_app(A, Some(HOME));
    bench.take_offer(A, &page.sdp("actpass"));
    let answer = bench.ours(A, THEIRS, None);
    page.reads(&answer);
    let (clips, repeat) = (vec![Clip::Ringing], true);
    let events = bench.order(SoundOrder::Play {
        leg: A,
        clips,
        repeat,
    });
    assert_eq!(events, []);

    // It asks, and our answer reaches it. Our own question gets lost on the way, each time.
    let question = page.browser.ask();
    bench.page_sends(page.at(), question);
    let ours_get_lost = |bench: &mut Bench| {
        let is_ours = |packet: &[u8]| stun::is_stun(packet) && !sealed::is_answer(packet);
        bench.out.packets.retain(|(_, _, packet)| !is_ours(packet));
    };
    ours_get_lost(&mut bench);
    assert_eq!(bench.carry(&mut [&mut page]), []);
    // It begins the handshake, and gets no reply: whoever has only asked can be anybody.
    let mut out = Vec::new();
    page.browser.due(bench.now, &mut out).unwrap();
    assert!(!out.is_empty());
    for packet in out {
        bench.page_sends(page.at(), packet);
    }
    assert_eq!(bench.out, Out::default());
    // Our question goes again and again until it has gone often enough, and no answer comes.
    let until = bench.now + Duration::from_secs(4);
    while let Some(due) = bench.sound.next_due().filter(|due| *due <= until) {
        bench.now = due;
        let now = bench.now();
        bench.sound.due(now, &mut bench.out);
        ours_get_lost(&mut bench);
        assert_eq!(bench.carry(&mut [&mut page]), []);
    }
    assert_eq!(page.hears(), Vec::<Vec<u8>>::new());

    // It asks again, as a browser does, and this time it hears our question and answers it.
    assert_eq!(bench.finds(&mut page), []);
    // Now the handshake counts, which it repeats, and with the keys the tone begins.
    let mut events = Vec::new();
    for _ in 0..40 {
        bench.now += Duration::from_millis(50);
        let now = bench.now();
        bench.sound.due(now, &mut bench.out);
        let mut out = Vec::new();
        page.browser.due(bench.now, &mut out).unwrap();
        for packet in out {
            bench.page_sends(page.at(), packet);
        }
        events.extend(bench.carry(&mut [&mut page]));
        if page.browser.is_ready() {
            break;
        }
    }
    assert_eq!(events, [SoundEvent::Ready { leg: A }]);
    for _ in 0..10 {
        bench.now = bench.sound.next_due().unwrap();
        let now = bench.now();
        bench.sound.due(now, &mut bench.out);
        bench.carry(&mut [&mut page]);
    }
    assert!(page.hears().len() >= 9);
}

/// They come to the same port, and each hears the other one only.
#[test]
fn two_browsers_talk() {
    let mut bench = Bench::with_apps([10000, 10002, 10004, 10006]);
    let mut pages = [HOME, CAFE].map(|at| Page::new(1, at));
    let [one, other] = &mut pages;
    other.browser.words = Words::new(&mut Repeatable::new(2));
    bench.open_app(A, Some(HOME));
    bench.take_offer(A, &one.sdp("actpass"));
    bench.open_app(B, Some(CAFE));
    let offer = bench.make_offer(B, A);
    other.reads(&offer);
    bench.take_answer(B, &other.sdp("active"));
    let answer = bench.make_answer(A, B);
    one.reads(&answer);
    bench.join(A, B);
    bench.connects(one);
    bench.connects(other);
    for _ in 0..3 {
        bench.now += PACKET;
        let (from_one, says) = one.speaks();
        let (from_other, replies) = other.speaks();
        bench.page_sends(one.at(), from_one);
        bench.page_sends(other.at(), from_other);
        bench.carry(&mut [&mut *one, &mut *other]);
        assert_eq!(one.hears(), [replies]);
        assert_eq!(other.hears(), [says]);
    }
}

/// It goes from the office to the street in the middle of a call. Until it has asked from there with
/// its new words, everything goes on as it was.
#[test]
fn a_browser_changes_its_network() {
    let mut bench = Bench::with_apps([10000, 10002]);
    let mut page = Page::new(1, HOME);
    let before = bench.page_calls(&mut page);
    bench.connects(&mut page);
    bench.hear_page_and_phone(&mut page);

    // An offer with the same words changes nothing.
    let same = page.sdp("actpass").replace("sendrecv", "sendrecv ");
    let words = |sdp: &str| line(sdp, "a=ice-ufrag:").to_owned();
    assert_eq!(bench.order(take_offer(A, their(1), &same)), []);
    let answer = bench.ours(A, their(1), Some(B));
    assert_eq!(words(&answer), words(&before));

    page.browser.words = Words::new(&mut Repeatable::new(77));
    let new = page.sdp("actpass");
    assert_eq!(bench.order(take_offer(A, their(2), &new)), []);
    let answer = bench.ours(A, their(2), Some(B));
    assert_ne!(words(&answer), words(&before));
    bench.hear_page_and_phone(&mut page);

    page.reads(&answer);
    page.browser.address = CAFE.parse().unwrap();
    assert_eq!(bench.finds(&mut page), []);
    // The keys are still the same.
    bench.hear_page_and_phone(&mut page);
    assert_eq!(bench.sound.places.len(), 2);
    // Whoever has its old place now cannot be heard, and hears nothing.
    let plain = rtp(8, 1, 0, 1, b"1");
    bench.page_sends(HOME.parse().unwrap(), plain);
    assert_eq!(bench.out, Out::default());
    bench.close(A);
    assert!(bench.sound.names.is_empty() && bench.sound.places.is_empty());
}

/// It can have lost its network. A desk phone has longer.
#[test]
fn an_app_that_says_nothing_is_soon_told() {
    let mut bench = Bench::with_apps([10000, 10002]);
    let mut page = Page::new(1, HOME);
    bench.page_calls(&mut page);
    bench.connects(&mut page);
    bench.hear_page_and_phone(&mut page);
    let since = bench.now;
    let mut quiet = Vec::new();
    while let Some(due) = bench
        .sound
        .next_due()
        .filter(|due| *due <= since + QUIET_BEFORE_ASKING)
    {
        bench.now = due;
        let now = bench.now();
        bench.sound.due(now, &mut bench.out);
        let events = std::mem::take(&mut bench.out.events);
        quiet.extend(events.into_iter().map(|event| (due - since, event)));
    }
    let told = |leg, after| (after, SoundEvent::Quiet { leg, since });
    let expected = [
        told(A, CUT_OFF_FOR),
        told(A, CUT_OFF_FOR * 2),
        told(B, QUIET_BEFORE_ASKING),
    ];
    quiet.sort_by_key(|(after, event)| (event.leg(), *after));
    assert_eq!(quiet, expected);
}

/// Somebody between the two has a certificate of their own.
#[test]
fn a_wrong_certificate_ends_the_call() {
    let mut bench = Bench::with_apps([10000, 10002]);
    let mut page = Page::new(1, HOME);
    let theirs = Page::new(2, CAFE).browser.print().to_string();
    bench.open_app(A, Some(HOME));
    let offer = page.sdp("actpass");
    let print = page.browser.print().to_string();
    bench.take_offer(A, &offer.replace(&print, &theirs));
    let answer = bench.ours(A, THEIRS, None);
    page.reads(&answer);
    bench.finds(&mut page);
    let mut out = Vec::new();
    page.browser.due(bench.now, &mut out).unwrap();
    for packet in out {
        bench.page_sends(page.at(), packet);
    }
    assert_eq!(
        bench.carry(&mut [&mut page]),
        [SoundEvent::Failed { leg: A }]
    );
    // The page can believe that all is well, because it is checked last. Nothing of it counts.
    if page.browser.is_ready() {
        let (sealed, _) = page.speaks();
        bench.page_sends(page.at(), sealed);
        assert!(bench.out.packets.is_empty() && bench.out.events.is_empty());
    }
    bench.close(A);
    assert!(bench.is_empty());
}

/// It has begun, and then nothing of ours arrives. A few packets are repeated, and then it is over.
#[test]
fn a_handshake_that_nobody_ends() {
    let mut bench = Bench::with_apps([10000]);
    let mut page = Page::new(1, HOME);
    bench.open_app(A, Some(HOME));
    bench.take_offer(A, &page.sdp("actpass"));
    let answer = bench.ours(A, THEIRS, None);
    page.reads(&answer);
    bench.finds(&mut page);
    let mut out = Vec::new();
    page.browser.due(bench.now, &mut out).unwrap();
    for packet in out {
        bench.page_sends(page.at(), packet);
    }
    let mut sent = std::mem::take(&mut bench.out.packets);
    assert!(!sent.is_empty());
    let begun = bench.now;
    while bench.out.events.is_empty() {
        bench.now = bench.sound.next_due().unwrap();
        assert!(bench.now < begun + Duration::from_secs(60));
        let now = bench.now();
        bench.sound.due(now, &mut bench.out);
        sent.append(&mut bench.out.packets);
    }
    assert_eq!(bench.out.events, [SoundEvent::Failed { leg: A }]);
    // All of it went to where the page has answered, and to nobody else.
    let is_to_page = |(port, to, _): &Packet| (*port, *to) == (APP_SOUND_PORT, page.at());
    assert!(sent.iter().all(is_to_page));
}

/// A page that has only asked has not shown where it is, and somebody else can send its question
/// again. From there no handshake begins, and nothing goes there for it.
#[test]
fn a_handshake_counts_only_from_where_somebody_has_answered() {
    let mut bench = Bench::with_apps([10000]);
    let mut page = Page::new(1, HOME);
    bench.open_app(A, Some(HOME));
    bench.take_offer(A, &page.sdp("actpass"));
    let answer = bench.ours(A, THEIRS, None);
    page.reads(&answer);
    page.browser.answers = false;
    assert_eq!(bench.finds(&mut page), []);
    let mut out = Vec::new();
    page.browser.due(bench.now, &mut out).unwrap();
    assert!(!out.is_empty());
    for packet in out {
        bench.page_sends(page.at(), packet);
    }
    assert_eq!(bench.out, Out::default());
    assert!(!page.browser.is_ready());
    // Only our question goes on, as often as to anybody who does not answer.
    let until = bench.now + Duration::from_secs(4);
    let mut asked = 0;
    while let Some(due) = bench.sound.next_due().filter(|due| *due <= until) {
        bench.now = due;
        let now = bench.now();
        bench.sound.due(now, &mut bench.out);
        let packets = std::mem::take(&mut bench.out.packets);
        let is_ours = |(_, to, packet): &Packet| *to == page.at() && stun::is_stun(packet);
        assert!(packets.iter().all(is_ours));
        asked += packets.len();
    }
    assert_eq!(asked, usize::from(CHECKS_AGAIN));
    assert_eq!(bench.out.events, []);
}

/// A router gives the place of a call that has broken off to the next one.
#[test]
fn a_place_that_somebody_else_has_now() {
    let mut bench = Bench::with_apps([10000, 10002, 10004, 10006]);
    let mut old = Page::new(1, HOME);
    bench.page_calls(&mut old);
    bench.connects(&mut old);
    bench.now += Duration::from_secs(5);

    let mut new = Page::new(2, HOME);
    let c = C;
    bench.open_app(c, Some(HOME));
    bench.take_offer(c, &new.sdp("actpass"));
    let answer = bench.ours(c, THEIRS, None);
    new.reads(&answer);
    bench.connects(&mut new);
    let place = HOME.parse().unwrap();
    assert_eq!(bench.sound.places[&place], [c, A]);
    let (sealed, _) = new.speaks();
    bench.page_sends(place, sealed);
    let first = [SoundEvent::FirstSound { leg: c }];
    assert_eq!(std::mem::take(&mut bench.out.events), first);
    // The older one is heard again when this one has gone.
    bench.close(c);
    assert_eq!(bench.sound.places[&place], [A]);
    bench.hear_page_and_phone(&mut old);
}

/// A phone that is called takes our offer, says yes, and begins.
#[test]
fn a_browser_is_called() {
    let mut bench = Bench::with_apps([10000, 10002]);
    let mut page = Page::new(1, HOME);
    bench.open_app(A, Some(HOME));
    bench.open(B, B_IP);
    bench.take_offer(B, &sdp(B_IP, 6000, "8 0 101"));
    let offer = bench.make_offer(A, B);
    page.reads(&offer);
    // It can look for us as soon as it has our offer, and before we have its answer.
    let question = page.browser.ask();
    bench.page_sends(page.at(), question);
    bench.carry(&mut [&mut page]);
    bench.take_answer(A, &page.sdp("active"));
    bench.make_answer(B, A);
    bench.join(A, B);
    bench.connects(&mut page);
    bench.hear_page_and_phone(&mut page);
}
