use types::{Lane, Maker};

use super::*;

const SECOND: Duration = Duration::from_secs(1);
const PLENTY: u64 = 100 * DISK_FREE_BYTES;

fn extension(n: u32) -> ExtensionId {
    ExtensionId::parse(&format!("{n:032x}")).unwrap()
}

fn message(n: usize) -> MessageId {
    MessageId::parse(&format!("{n:032x}")).unwrap()
}

fn leg(n: usize) -> LegId {
    LegId {
        maker: Maker::Signalling,
        lane: Lane::Ordinary,
        n: n as u64,
    }
}

fn asks(n: u32, from: &str) -> Asks {
    Asks {
        extension: extension(n),
        from: Sheet::number(from),
    }
}

fn wall() -> Timestamp {
    "2026-01-31T09:30:00Z".parse().unwrap()
}

/// Everything that a test does takes no time, unless it says so.
#[derive(Default)]
struct Bench {
    boxes: Boxes,
    now: Duration,
    legs: usize,
    messages: usize,
}

impl Bench {
    /// Gives the leg.
    fn begin(&mut self, asks: Asks) -> Result<usize, No> {
        self.begin_with(asks, Space::free(PLENTY))
    }

    fn begin_with(&mut self, asks: Asks, space: Space) -> Result<usize, No> {
        self.legs += 1;
        let begun = self.boxes.begin(self.now, leg(self.legs), asks, space);
        begun.map(|()| self.legs)
    }

    fn end(&mut self, n: usize, bytes: u64) {
        let asks = self.boxes.end(leg(n)).unwrap();
        self.messages += 1;
        self.boxes
            .left(self.now, asks, message(self.messages), bytes);
    }

    fn leave(&mut self, asks: Asks) -> Result<(), No> {
        let leg = self.begin(asks)?;
        self.end(leg, 1000);
        Ok(())
    }
}

#[test]
fn only_a_few_at_once() {
    let mut bench = Bench::default();
    let first = bench.begin(asks(1, "0491570156")).unwrap();
    bench.begin(asks(1, "0491570157")).unwrap();
    // The mailbox has two, whoever comes.
    assert_eq!(bench.begin(asks(1, "0491570158")), Err(No::Busy));
    bench.begin(asks(2, "0491570156")).unwrap();
    // And so has this caller, wherever they go.
    assert_eq!(bench.begin(asks(3, "0491570156")), Err(No::Busy));
    assert_eq!(bench.boxes.end(leg(first)), Some(asks(1, "0491570156")));
    assert_eq!(bench.boxes.end(leg(first)), None);
    bench.begin(asks(1, "0491570158")).unwrap();

    let mut bench = Bench::default();
    for n in 0..RECORDINGS as u32 {
        bench.begin(asks(n, &format!("0{n}"))).unwrap();
    }
    assert_eq!(bench.begin(asks(77, "077")), Err(No::Busy));
}

#[test]
fn everybody_who_hides_the_number_is_one_caller_of_each_mailbox() {
    let mut bench = Bench::default();
    bench.begin(asks(1, "")).unwrap();
    bench.begin(asks(2, "")).unwrap();
    // Not one for the whole office: a third mailbox takes one as well.
    let third = bench.begin(asks(3, "")).unwrap();
    bench.begin(asks(3, "")).unwrap();
    assert_eq!(bench.begin(asks(3, "")), Err(No::Busy));
    bench.end(third, 1000);
    bench.begin(asks(3, "101")).unwrap();
}

/// Hiding a number costs nothing. Whoever does it to use up the hour of one mailbox leaves the
/// others open to everybody else who shows none.
#[test]
fn callers_without_a_number_have_ten_in_an_hour_at_each_mailbox() {
    let mut bench = Bench::default();
    for _ in 0..MESSAGES_PER_CALLER {
        bench.leave(asks(1, "")).unwrap();
        bench.now += SECOND;
    }
    assert_eq!(bench.leave(asks(1, "")), Err(No::TooOften));
    // Somebody with a number is another caller there, and nobody was at the next mailbox.
    bench.leave(asks(1, "0491570156")).unwrap();
    for _ in 0..MESSAGES_PER_CALLER {
        bench.leave(asks(2, "")).unwrap();
    }
    assert_eq!(bench.leave(asks(2, "")), Err(No::TooOften));
    bench.leave(asks(3, "")).unwrap();
    // The first place at the first mailbox comes back after its hour.
    bench.now = MESSAGES_PER_CALLER_WITHIN;
    bench.leave(asks(1, "")).unwrap();
    assert_eq!(bench.leave(asks(1, "")), Err(No::TooOften));
    assert_eq!(bench.leave(asks(2, "")), Err(No::TooOften));

    // What was there before a restart counts for its mailbox, and for no other.
    let mut bench = Bench::default();
    let sheet = Sheet {
        left_at: wall(),
        seconds: 1,
        number: None,
        device: None,
        heard: true,
    };
    for n in 1..=MESSAGES_PER_CALLER {
        let now = (bench.now, wall());
        bench
            .boxes
            .found(now, extension(1), message(n), &sheet, 1000);
    }
    bench.messages = 100;
    assert_eq!(bench.leave(asks(1, "")), Err(No::TooOften));
    bench.leave(asks(2, "")).unwrap();
}

#[test]
fn a_caller_has_ten_in_an_hour() {
    let mut bench = Bench::default();
    for n in 0..MESSAGES_PER_CALLER as u32 {
        bench.leave(asks(n, "0491570156")).unwrap();
        bench.now += SECOND;
    }
    assert_eq!(bench.leave(asks(77, "0491570156")), Err(No::TooOften));
    bench.leave(asks(77, "0491570157")).unwrap();
    // One place comes back with each second, because they came a second after each other.
    bench.now = MESSAGES_PER_CALLER_WITHIN;
    bench.leave(asks(78, "0491570156")).unwrap();
    assert_eq!(bench.leave(asks(79, "0491570156")), Err(No::TooOften));
    // One that is open counts as well.
    bench.now += SECOND;
    bench.begin(asks(80, "0491570156")).unwrap();
    assert_eq!(bench.leave(asks(81, "0491570156")), Err(No::TooOften));
}

#[test]
fn what_was_left_before_a_restart_counts() {
    let mut bench = Bench {
        now: 5 * SECOND,
        ..Bench::default()
    };
    let half_an_hour = MESSAGES_PER_CALLER_WITHIN / 2;
    let sheet = |ago: Duration| Sheet {
        left_at: wall() - ago,
        seconds: 1,
        number: Some("0491570156".into()),
        device: None,
        heard: false,
    };
    let mut found = |n: usize, ago| {
        let now = (bench.now, wall());
        bench
            .boxes
            .found(now, extension(n as u32), message(n), &sheet(ago), 1000);
    };
    for n in 1..MESSAGES_PER_CALLER {
        found(n, half_an_hour);
    }
    // Too long ago.
    found(90, 2 * MESSAGES_PER_CALLER_WITHIN);
    // They take the room that they had.
    assert_eq!(bench.boxes.bytes(), MESSAGES_PER_CALLER as u64 * 1000);
    bench.messages = 100;
    bench.leave(asks(77, "0491570156")).unwrap();
    assert_eq!(bench.leave(asks(77, "0491570156")), Err(No::TooOften));
    bench.now += half_an_hour;
    bench.leave(asks(77, "0491570156")).unwrap();
}

#[test]
fn a_mailbox_has_an_end() {
    let mut bench = Bench::default();
    let caller = |n: usize| asks(1, &format!("0{n}"));
    for n in 0..NEW_MESSAGES - 1 {
        bench.leave(caller(n)).unwrap();
    }
    // One that is open has a place already.
    let last = bench.begin(caller(200)).unwrap();
    assert_eq!(bench.leave(caller(201)), Err(No::MailboxFull));
    bench.leave(asks(2, "0201")).unwrap();
    bench.end(last, 1000);
    assert_eq!(bench.leave(caller(201)), Err(No::MailboxFull));
    // Those that were heard leave room for new ones. One of these is in the other mailbox.
    for n in 1..=NEW_MESSAGES + 1 {
        bench.boxes.heard(extension(1), message(n));
    }
    for n in 0..NEW_MESSAGES {
        bench.leave(caller(300 + n)).unwrap();
    }
    for n in NEW_MESSAGES + 1..=2 * NEW_MESSAGES + 1 {
        bench.boxes.heard(extension(1), message(n));
    }
    assert_eq!(bench.leave(caller(400)), Err(No::MailboxFull));
    bench.boxes.deleted(extension(1), message(1));
    bench.leave(caller(400)).unwrap();
}

#[test]
fn a_caller_fills_half_of_a_mailbox() {
    let mut bench = Bench::default();
    for n in 0..NEW_MESSAGES / MAILBOX_SHARE_OF_CALLER {
        bench.now = n as u32 * MESSAGES_PER_CALLER_WITHIN;
        bench.leave(asks(1, "0491570156")).unwrap();
    }
    bench.now *= 2;
    assert_eq!(bench.leave(asks(1, "0491570156")), Err(No::TooOften));
    bench.leave(asks(2, "0491570156")).unwrap();
    bench.leave(asks(1, "0491570157")).unwrap();
    // One that was heard is not in the way of the next.
    bench.boxes.heard(extension(1), message(1));
    bench.leave(asks(1, "0491570156")).unwrap();
    assert_eq!(bench.leave(asks(1, "0491570156")), Err(No::TooOften));
}

/// Or a caller would have one more than half with every call that is open.
#[test]
fn what_a_caller_is_leaving_is_in_their_half() {
    let mut bench = Bench::default();
    for n in 1..NEW_MESSAGES / MAILBOX_SHARE_OF_CALLER {
        bench.now = n as u32 * MESSAGES_PER_CALLER_WITHIN;
        bench.leave(asks(1, "0491570156")).unwrap();
    }
    bench.now *= 2;
    bench.begin(asks(1, "0491570156")).unwrap();
    assert_eq!(bench.begin(asks(1, "0491570156")), Err(No::TooOften));
    bench.begin(asks(1, "0491570157")).unwrap();
}

#[test]
fn a_full_disk_takes_none() {
    let mut bench = Bench::default();
    let one = Recording::most_bytes();
    let with = |free| Space::free(free);
    let short = DISK_FREE_BYTES + one - 1;
    assert_eq!(
        bench.begin_with(asks(1, "01"), with(short)),
        Err(No::DiskFull)
    );
    let first = bench.begin_with(asks(1, "01"), with(short + 1)).unwrap();
    // The first one has not written anything yet, and still needs its place.
    assert_eq!(
        bench.begin_with(asks(2, "02"), with(short + 1)),
        Err(No::DiskFull)
    );
    bench
        .begin_with(asks(2, "02"), with(short + 1 + one))
        .unwrap();
    bench.end(first, 1000);
}

#[test]
fn a_small_mailbox_has_room_when_the_others_have_used_up_all() {
    let mut bench = Bench::default();
    let space = Space {
        most: 100_000_000,
        free: PLENTY,
    };
    let first = bench.begin_with(asks(1, "01"), space).unwrap();
    bench.end(first, space.most);
    assert_eq!(bench.boxes.bytes(), space.most);
    assert_eq!(bench.begin_with(asks(1, "02"), space), Err(No::DiskFull));
    let small = bench.begin_with(asks(2, "02"), space).unwrap();
    bench.end(small, SMALL_MAILBOX_BYTES - Recording::most_bytes());
    let small = bench.begin_with(asks(2, "03"), space).unwrap();
    bench.end(small, 1);
    assert_eq!(bench.begin_with(asks(2, "04"), space), Err(No::DiskFull));
}

#[test]
fn an_extension_that_goes_leaves_nothing() {
    let mut bench = Bench::default();
    bench.leave(asks(1, "01")).unwrap();
    let open = bench.begin(asks(1, "02")).unwrap();
    bench.leave(asks(2, "03")).unwrap();
    assert_eq!(bench.boxes.erased(extension(1)), [leg(open)]);
    assert_eq!(bench.boxes.bytes(), 1000);
    assert_eq!(bench.boxes.erased(extension(3)), []);
}
