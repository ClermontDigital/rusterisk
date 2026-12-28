use std::thread;

use tempfile::TempDir;
use types::limits;
use webs::browser;

use super::*;
use crate::test_support::{Far, LONG, own_user, site};

/// The key of the app in that site.
const KEY: &str = "example-key";
const APP: &str = "d0a1b2c3d4e5f6071";
const PAGE: &str = "d9b8a7f6e5d4c3b2a";
const PAGES: &str = "https://office.example.com";
const MASK: [u8; 4] = [1, 2, 3, 4];

/// Nothing happens by itself in these tests.
const QUIET: Times = Times {
    comes_within: LONG,
    ping_every: LONG,
    leaves_within: Duration::from_millis(500),
    ends_within: LONG,
};

/// The thread, and the test in place of the one that speaks SIP.
struct Bench {
    /// Goes first, or the thread would never end.
    apps: Apps,
    tickets: Tickets,
    clock: Clock,
    path: PathBuf,
    _thread: Joined,
    _folder: TempDir,
}

struct Joined(Option<thread::JoinHandle<()>>);

impl Drop for Joined {
    fn drop(&mut self) {
        let thread = self.0.take().unwrap().join();
        assert!(thread::panicking() || thread.is_ok());
    }
}

fn device(id: &str) -> DeviceId {
    DeviceId::parse(id).unwrap()
}

/// What an app shows.
fn key(key: &str) -> String {
    format!("app {key}")
}

/// What a page shows. Each ticket has 43 letters.
fn ticket(origin: &str, letter: char) -> String {
    format!("browser {origin} {}", ticket_of(letter))
}

fn ticket_of(letter: char) -> String {
    letter.to_string().repeat(43)
}

impl Bench {
    fn new() -> Self {
        Self::with(own_user(), QUIET, Some(site()))
    }

    fn with(user: u32, times: Times, site: Option<Site>) -> Self {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("ws.sock");
        let entrance = Entrance {
            path: path.clone(),
            user,
        };
        let (clock, tickets) = (Clock::start(), Tickets::default());
        let site = site.map(Arc::new);
        let (apps, thread) = begin(entrance, (clock, times), tickets.clone(), site);
        let thread = thread::spawn(move || {
            thread.run(&crate::new_runtime().unwrap(), &Pulse::default());
        });
        Self {
            apps,
            tickets,
            clock,
            path,
            _thread: Joined(Some(thread)),
            _folder: folder,
        }
    }

    fn heard(&mut self) -> Heard {
        let start = Instant::now();
        loop {
            if let Some(heard) = self.apps.read() {
                return heard;
            }
            assert!(start.elapsed() < LONG, "nothing is heard");
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn hears_nothing(&mut self) {
        thread::sleep(Duration::from_millis(30));
        let heard = self.apps.read();
        assert!(heard.is_none(), "{heard:?}");
    }

    /// Somebody who has come, and hears a yes or a no.
    fn comes(&mut self, says: bool) -> (u64, DeviceId) {
        let Heard::Came {
            connection,
            device,
            address,
            way,
            may,
        } = self.heard()
        else {
            panic!("nobody has come");
        };
        assert_eq!(address.to_string(), "192.0.2.1");
        self.apps.has(connection, way);
        may.send(says).unwrap();
        (connection, device)
    }

    fn app(&mut self) -> (Far, u64) {
        let mut far = Far::knocks(&self.path, &key(KEY));
        let (connection, who) = self.comes(true);
        assert_eq!((far.answer().as_str(), who), ("ok", device(APP)));
        (far, connection)
    }

    fn says(&mut self) -> (u64, String, OwnedSemaphorePermit) {
        let Heard::Said {
            connection,
            message,
            turn,
        } = self.heard()
        else {
            panic!("nothing is said");
        };
        (connection, String::from_utf8(message).unwrap(), turn)
    }

    #[track_caller]
    fn leaves(&mut self) -> (u64, bool) {
        let heard = self.heard();
        let Heard::Left {
            connection,
            has_left,
        } = heard
        else {
            panic!("{heard:?}");
        };
        self.apps.has_not(connection);
        (connection, has_left)
    }

    fn has_ticket(&self, letter: char) {
        let now = self.clock.now().since_start;
        let hash = KeyHash::of(&ticket_of(letter));
        self.tickets.add(now, device(PAGE), hash).unwrap();
    }

    fn answer(&self, shows: &str) -> String {
        Far::knocks(&self.path, shows).answer()
    }
}

#[test]
fn an_app_comes_in_with_its_key_and_talks() {
    let mut bench = Bench::new();
    let (mut far, connection) = bench.app();
    far.message("REGISTER");
    let (from, message, _) = bench.says();
    assert_eq!((from, message.as_str()), (connection, "REGISTER"));
    for answer in ["100", "200"] {
        bench.apps.send(connection, answer.into()).unwrap();
        assert_eq!(far.hears(), Some(Got::Message(answer.into())));
    }
    // The next one has another number.
    let (mut second, other) = bench.app();
    assert!(other > connection);
    second.message("x");
    assert_eq!(bench.says().0, other);

    far.says(&browser::close(1000, "", MASK));
    assert_eq!(bench.leaves(), (connection, false));
    assert_eq!(far.hears(), Some(Got::Close(Some(1000))));
    assert_eq!(far.hears(), None);
    // It is gone, and nobody can say anything to it.
    assert!(bench.apps.send(connection, "x".into()).is_err());
    bench.apps.close(connection, Closing::Over);
    // One that ends without a word.
    drop(second);
    assert_eq!(bench.leaves(), (other, false));
}

#[test]
fn a_page_comes_in_once_with_a_ticket_and_only_from_its_address() {
    let mut bench = Bench::new();
    bench.has_ticket('a');
    // Its ticket is still good after that.
    assert_eq!(
        bench.answer(&ticket("https://other.example.com", 'a')),
        "403"
    );
    let mut page = Far::knocks(&bench.path, &ticket(PAGES, 'a'));
    let (connection, who) = bench.comes(true);
    assert_eq!((page.answer().as_str(), who), ("ok", device(PAGE)));
    assert_eq!(bench.answer(&ticket(PAGES, 'a')), "401");
    // The key of an app is no ticket, and a ticket is no key.
    bench.has_ticket('b');
    assert_eq!(bench.answer(&key(&ticket_of('b'))), "401");
    assert_eq!(bench.answer(&format!("browser {PAGES} {KEY}")), "401");
    // Somebody has closed the page.
    page.says(&browser::close(4000, "", MASK));
    assert_eq!(bench.leaves(), (connection, true));
}

#[test]
fn whoever_is_not_known_hears_why_and_nobody_else_hears_of_it() {
    let mut bench = Bench::new();
    assert_eq!(bench.answer(&key("another-key")), "401");
    // The site has changed in this moment.
    let mut far = Far::knocks(&bench.path, &key(KEY));
    let (connection, _) = bench.comes(false);
    assert_eq!(far.answer(), "401");
    assert_eq!(bench.leaves(), (connection, false));
    // The front never says anything like this.
    for line in ["", "GET / HTTP/1.1\r\n", "1 192.0.2.1 50000 1.3\n"] {
        let mut far = Far::says_at_once(&bench.path, &format!("{line}\n"));
        assert_eq!(far.answer(), "", "{line:?}");
    }
    bench.hears_nothing();
    // With another site, the same key is good or not.
    let mut without = site();
    without.extensions.clear();
    bench.apps.uses(&Arc::new(without));
    assert_eq!(bench.answer(&key(KEY)), "401");
    bench.apps.uses(&Arc::new(site()));
    bench.app();

    // Without a site nobody can be known. No app may forget its key for that.
    let empty = Site::empty(site().database);
    for site in [None, Some(empty)] {
        let bench = Bench::with(own_user(), QUIET, site);
        assert_eq!(bench.answer(&key(KEY)), "503");
    }
}

#[test]
fn only_the_front_may_bring_somebody() {
    let mut bench = Bench::with(own_user() + 1, QUIET, Some(site()));
    assert_eq!(bench.answer(&key(KEY)), "");
    bench.hears_nothing();
}

#[test]
fn nobody_keeps_a_place_without_a_word() {
    let times = Times {
        comes_within: Duration::from_millis(50),
        ..QUIET
    };
    let mut bench = Bench::with(own_user(), times, Some(site()));
    assert_eq!(Far::says_at_once(&bench.path, "1 192").answer(), "");
    bench.hears_nothing();
    // The other thread may hang. Then nobody comes in, and it hears so once it goes on.
    let mut far = Far::knocks(&bench.path, &key(KEY));
    assert_eq!(far.answer(), "");
    let Heard::Came { connection, .. } = bench.heard() else {
        panic!("nobody has come");
    };
    assert_eq!(bench.leaves(), (connection, false));
}

/// Or one of them could fill the memory, or take the time of all others.
#[test]
fn the_next_message_is_read_once_the_last_one_is_done() {
    let mut bench = Bench::new();
    let (mut far, _) = bench.app();
    for text in ["1", "2", "3"] {
        far.message(text);
    }
    for text in ["1", "2", "3"] {
        let (_, message, turn) = bench.says();
        assert_eq!(message, text);
        bench.hears_nothing();
        drop(turn);
    }
    bench.hears_nothing();
}

#[test]
fn a_message_can_come_in_pieces_and_a_ping_between_them() {
    let mut bench = Bench::new();
    let (mut far, _) = bench.app();
    let parts = browser::in_parts(&[b"INVITE ", b"sip:101"], MASK);
    let ping = browser::ping(b"?", MASK);
    let all = [&parts[0][..], &ping, &parts[1]].concat();
    for piece in all.chunks(3) {
        far.says(piece);
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(far.hears(), Some(Got::Pong(b"?".into())));
    assert_eq!(bench.says().1, "INVITE sip:101");
}

#[test]
fn whoever_breaks_the_rules_hears_so_and_has_to_go() {
    let mut bench = Bench::new();
    let longest = "x".repeat(SIP_BYTES_APP);
    let too_long = "x".repeat(SIP_BYTES_APP + 1);
    let (mut far, _) = bench.app();
    far.message(&longest);
    assert_eq!(bench.says().1, longest);
    for (frame, code) in [
        (browser::message(&too_long, MASK), 1009),
        // As a server would say it.
        (webs::message("x"), 1002),
        (browser::message("x", MASK).split_off(1), 1002),
    ] {
        let (mut far, connection) = bench.app();
        // What is behind it is not read any more.
        far.says(&frame);
        assert_eq!(bench.leaves(), (connection, false));
        assert_eq!(far.hears(), Some(Got::Close(Some(code))));
        assert_eq!(far.hears(), None);
    }
}

/// What is dead says nothing, and the network does not always say it either.
#[test]
fn whoever_does_not_answer_two_pings_is_gone() {
    let ping_every = Duration::from_millis(60);
    let times = Times {
        ping_every,
        ..QUIET
    };
    let mut bench = Bench::with(own_user(), times, Some(site()));
    let (mut far, connection) = bench.app();
    for _ in 0..5 {
        assert_eq!(far.hears(), Some(Got::Ping(Vec::new())));
        far.says(&browser::pong(b"", MASK));
    }
    // A message says it as well.
    for _ in 0..3 {
        assert_eq!(far.hears(), Some(Got::Ping(Vec::new())));
        far.message("x");
        drop(bench.says());
    }
    let silent = Instant::now();
    assert_eq!(bench.leaves(), (connection, false));
    let time = silent.elapsed();
    assert!(time >= ping_every * 2, "{time:?}");
    for _ in 0..UNANSWERED {
        assert_eq!(far.hears(), Some(Got::Ping(Vec::new())));
    }
    assert_eq!(far.hears(), None);
}

#[test]
fn whoever_does_not_read_has_to_go_and_holds_up_nobody() {
    let mut bench = Bench::new();
    let (mut far, connection) = bench.app();
    let (mut other, another) = bench.app();
    let message = vec![b'x'; 8 * 1024];
    let mut sent = 0;
    // The system has room for some of it as well.
    while bench.apps.send(connection, message.clone()).is_ok() {
        sent += message.len();
        assert!(sent < 50 * WAITS_BYTES);
    }
    assert!(sent >= WAITS_BYTES, "{sent}");
    assert_eq!(bench.leaves(), (connection, false));
    bench.apps.send(another, b"200".into()).unwrap();
    assert_eq!(other.hears(), Some(Got::Message(b"200".into())));
    // What it does get is whole.
    let mut whole = 0;
    while let Some(got) = far.hears() {
        assert_eq!(got, Got::Message(message.clone()));
        whole += message.len();
    }
    assert!(whole <= sent, "{whole}");
}

/// Otherwise a long call would use it up.
#[test]
fn there_is_room_again_once_something_has_gone_out() {
    let mut bench = Bench::new();
    let (mut far, connection) = bench.app();
    let message = vec![b'x'; WAITS_BYTES / 2 + 1];
    for _ in 0..5 {
        bench.apps.send(connection, message.clone()).unwrap();
        assert_eq!(far.hears(), Some(Got::Message(message.clone())));
        // The other thread has to come as far as that.
        thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn a_page_hears_why_its_connection_is_closed_and_first_what_was_said_before() {
    for (why, code) in [(Closing::Replaced, 4001), (Closing::Over, 1001)] {
        let mut bench = Bench::new();
        let (mut far, connection) = bench.app();
        bench.apps.send(connection, b"BYE".into()).unwrap();
        bench.apps.close(connection, why);
        assert_eq!(far.hears(), Some(Got::Message(b"BYE".into())));
        assert_eq!(far.hears(), Some(Got::Close(Some(code))));
        assert_eq!(far.hears(), None);
        assert_eq!(bench.leaves(), (connection, false));
    }
}

/// A page that is removed, or whose 12 hours are over, keeps no place by not reading.
#[test]
fn whoever_is_closed_and_does_not_read_is_cut_after_a_moment() {
    let mut bench = Bench::new();
    let (_far, connection) = bench.app();
    let room = Arc::clone(&bench.apps.ways.get(&connection).unwrap().room);
    let message = vec![b'x'; 8 * 1024];
    // Until the system takes no more for somebody who does not read, and one waits here.
    let mut sent = 0;
    loop {
        bench.apps.send(connection, message.clone()).unwrap();
        sent += message.len();
        assert!(sent < 50 * WAITS_BYTES);
        let start = Instant::now();
        while room.available_permits() < WAITS_BYTES && start.elapsed() < 3 * QUIET.leaves_within {
            thread::sleep(Duration::from_millis(1));
        }
        if room.available_permits() < WAITS_BYTES {
            break;
        }
    }
    bench.apps.close(connection, Closing::Replaced);
    let start = Instant::now();
    assert_eq!(bench.leaves(), (connection, false));
    assert!(
        start.elapsed() >= QUIET.leaves_within / 2,
        "it had no time to read"
    );
}

#[test]
fn when_the_engine_ends_all_of_them_hear_the_last_words() {
    let mut bench = Bench::new();
    let (mut far, connection) = bench.app();
    let mut stranger = Far::says_at_once(&bench.path, "1 192");
    let mut waits = Far::knocks(&bench.path, &key(KEY));
    // The thread takes them in the order in which they came. So once it has answered a third one,
    // it has these two, and neither is still waiting at the door when it ends.
    assert_eq!(bench.answer(&key("another-key")), "401");
    bench.apps.send(connection, b"BYE".into()).unwrap();
    let Bench { apps, .. } = &mut bench;
    let nobody = std::iter::from_fn(|| apps.read());
    assert!(nobody.count() <= 1);
    let end = thread::spawn(move || {
        assert_eq!(far.hears(), Some(Got::Message(b"BYE".into())));
        assert_eq!(far.hears(), Some(Got::Close(Some(1001))));
        assert_eq!(far.hears(), None);
        // Whoever has only just come does not lose the key for that.
        assert_eq!(waits.answer(), "503");
        assert_eq!(stranger.answer(), "503");
    });
    // Waits for the thread, and that waits for nobody who has said nothing yet.
    let start = Instant::now();
    drop(bench);
    let time = start.elapsed();
    assert!(time < QUIET.ends_within / 2, "{time:?}");
    end.join().unwrap();
}

#[test]
fn a_new_connection_of_an_app_takes_the_place_of_its_oldest() {
    let mut bench = Bench::new();
    let mut open: Vec<_> = (0..APP_CONNECTIONS_PER_KEY).map(|_| bench.app()).collect();
    let (_stays, newest) = bench.app();
    let (mut oldest, connection) = open.remove(0);
    assert_eq!(bench.leaves(), (connection, false));
    assert_eq!(oldest.hears(), None);
    bench.hears_nothing();
    for (_, connection) in open {
        bench.apps.send(connection, b"x".into()).unwrap();
    }
    bench.apps.send(newest, b"x".into()).unwrap();
}

/// Who has to go when this app takes a place.
fn takes(places: &mut Places, connection: u64, who: usize) -> Result<Vec<u64>, ()> {
    comes(places, connection, (who, false))
}

/// The same for an app or a page.
fn comes(
    places: &mut Places,
    connection: u64,
    (who, is_page): (usize, bool),
) -> Result<Vec<u64>, ()> {
    let before: Vec<_> = places.0.keys().copied().collect();
    let who = device(&format!("d{who:016x}"));
    if !places.take(connection, (&who, is_page), &Arc::default()) {
        assert_eq!(places.0.len(), before.len());
        return Err(());
    }
    assert_eq!(places.0[&connection].device, who);
    let is_gone = |it: &u64| !places.0.contains_key(it);
    Ok(before.into_iter().filter(is_gone).collect())
}

#[test]
fn when_all_places_are_taken_whoever_has_the_most_gives_one_up() {
    let mut places = Places::default();
    let mut next = 0..;
    let mut takes = |who| takes(&mut places, next.next().unwrap(), who);
    // One for each, but the second has two and the third has three.
    for who in 0..APP_CONNECTIONS - 3 {
        assert_eq!(takes(who), Ok(vec![]));
    }
    for who in [1, 2, 2] {
        assert_eq!(takes(who), Ok(vec![]));
    }
    let new = 5000;
    // The oldest ones have the number of their owner.
    assert_eq!(takes(new), Ok(vec![2]));
    // Whoever has one already takes it from nobody else.
    assert_eq!(takes(new), Ok(vec![APP_CONNECTIONS as u64]));
    let gone = [takes(new + 1), takes(new + 2)].map(|gone| gone.unwrap()[0]);
    let twice = APP_CONNECTIONS as u64 - 2;
    assert!(gone.contains(&1) && gone.contains(&twice), "{gone:?}");
    // From here on everybody has one.
    assert_eq!(takes(new + 3), Err(()));
    assert_eq!(takes(0), Ok(vec![0]));
}

/// Another system can have more people than there are places. Its pages leave room for the apps,
/// which a call wakes, and take none from them.
#[test]
fn pages_leave_room_for_apps() {
    let mut places = Places::default();
    let mut next = 0..;
    let mut comes = |who, is_page| comes(&mut places, next.next().unwrap(), (who, is_page));
    // Two apps of one person, and then as many pages as there may be.
    assert_eq!(comes(9000, false), Ok(vec![]));
    assert_eq!(comes(9000, false), Ok(vec![]));
    for who in 0..PAGE_CONNECTIONS {
        assert_eq!(comes(who, true), Ok(vec![]));
    }
    // One page more gets no place, and no app loses one for it.
    assert_eq!(comes(5000, true), Err(()));
    // A page that is there already comes anew in its own place.
    assert_eq!(comes(7, true), Ok(vec![9]));
    assert_eq!(comes(7, true), Ok(vec![PAGE_CONNECTIONS as u64 + 3]));
    // Every app still gets in, up to the last place.
    for who in 0..APP_CONNECTIONS - PAGE_CONNECTIONS - 2 {
        assert_eq!(comes(9001 + who, false), Ok(vec![]));
    }
    // With every place taken, a page still gets none from the app that has two.
    assert_eq!(comes(5000, true), Err(()));
    // An app does, and after that nobody gives one up.
    assert_eq!(comes(9500, false), Ok(vec![0]));
    assert_eq!(comes(9501, false), Err(()));
    assert_eq!(comes(5000, true), Err(()));
}

#[test]
fn a_panic_in_one_of_them_frees_its_place() {
    let bench = Bench::new();
    let (say, mut heard) = mpsc::unbounded_channel();
    let hall = Hall {
        clock: bench.clock,
        tickets: bench.tickets.clone(),
        times: QUIET,
        site: bench.apps.site.subscribe(),
        say,
        places: Mutex::default(),
        turned_away: Mutex::default(),
        strangers: Arc::new(Semaphore::new(1)),
    };
    let hall = Arc::new(hall);
    assert!(lock(&hall.places).take(7, (&device(APP), false), &Arc::default()));
    let stay = Stay {
        hall: Arc::clone(&hall),
        connection: 7,
        has_left: false,
    };
    let breaks = thread::spawn(move || {
        let _stay = stay;
        panic!("on purpose");
    });
    assert!(breaks.join().is_err());
    assert!(lock(&hall.places).0.is_empty());
    let left = heard.try_recv().unwrap();
    assert!(matches!(left, Heard::Left { connection: 7, .. }));
}

/// An app that has nothing to say still has to be there for the next call.
#[test]
fn the_usual_times_fit_together() {
    let gone = TIMES.ping_every * (UNANSWERED + 1);
    // As soon as a call would end for want of sound, or later: the call knows it first.
    assert!(gone >= limits::CUT_OFF_FOR);
    assert!(TIMES.ends_within < crate::PATIENCE.longest_end);
    assert!(TIMES.leaves_within >= TIMES.ends_within);
    const _: () = assert!(WAITS_BYTES > SIP_BYTES_APP);
}
