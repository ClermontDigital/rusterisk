//! What the front says: one line for each connection, and a few about itself. Never a byte of
//! what passed through it.
//!
//! Nobody waits for the log. Whoever says something puts it into the queue of `steady` and goes
//! on at once, and one thread writes it. So a log that nobody reads, as while Docker is updated,
//! holds up no connection. What has no room in the queue is dropped and counted there.
//!
//! Strangers decide how many connections there are. So what they cause has only so many lines
//! in a minute and is counted beyond that, and it never uses the part of the queue that is kept
//! for what the front says about itself and for its last words. The count says how the
//! connections ended that have no line, so that a crowd of one kind does not hide the others.
//!
//! Each line begins with the time and a word of ours, and nothing in a line was written by
//! anybody else: an address is made of the numbers that the system gave.

use std::{
    fmt::Display,
    io, mem,
    net::SocketAddrV4,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use preface::Tls;

use crate::{
    limits::{LOG_LINES, LOG_TIME},
    time,
};

pub struct Log {
    queue: steady::Log,
    began: Instant,
    gate: Mutex<Gate>,
}

/// What stands in the count for a connection that the system did not give.
const NOT_TAKEN: &str = "cannot_be_taken";

/// How many lines were left out, by the word that each would have ended with. There are only so
/// many words, so this is short.
type LeftOut = Vec<(&'static str, u64)>;

/// Counts the lines that strangers have caused in one minute.
#[derive(Debug, Default)]
struct Gate {
    /// Which minute it is, counted from the start of the front.
    minute: u64,
    lines: u32,
    left_out: LeftOut,
}

impl Gate {
    /// Goes on to this minute. Gives the lines that were left out before it, once.
    fn turn(&mut self, minute: u64) -> Option<LeftOut> {
        if minute == self.minute {
            return None;
        }
        self.minute = minute;
        self.lines = 0;
        self.rest()
    }

    /// Whether one more line may be written in the minute that it is at. If not, it is counted
    /// under its word.
    fn pass(&mut self, word: &'static str) -> bool {
        if self.lines < LOG_LINES {
            self.lines += 1;
            return true;
        }
        match self.left_out.iter_mut().find(|(of, _)| *of == word) {
            Some((_, count)) => *count = count.saturating_add(1),
            None => self.left_out.push((word, 1)),
        }
        false
    }

    /// The lines that were left out and not said yet, once.
    fn rest(&mut self) -> Option<LeftOut> {
        let left_out = mem::take(&mut self.left_out);
        (!left_out.is_empty()).then_some(left_out)
    }
}

fn connection(
    now: u64,
    peer: SocketAddrV4,
    tls: Option<Tls>,
    lasted: Duration,
    end: &str,
) -> String {
    let tls = match tls {
        Some(Tls::V1_2) => "1.2",
        Some(Tls::V1_3) => "1.3",
        None => "-",
    };
    let stamp = time::stamp(now);
    let lasted = lasted.as_secs_f64();
    format!("{stamp} connection {peer} {tls} {lasted:.3} {end}")
}

fn left_out(now: u64, counts: &[(&'static str, u64)]) -> String {
    let stamp = time::stamp(now);
    let all = counts.iter().map(|(_, count)| *count);
    let all = all.fold(0_u64, u64::saturating_add);
    let one = |(word, count): &(&'static str, u64)| format!("{count} {word}");
    let each = counts.iter().map(one).collect::<Vec<_>>().join(", ");
    format!("{stamp} left out {all} more lines about connections: {each}")
}

/// A line of the front about itself, with the time before it. It has room in the queue when
/// the lines that strangers cause have none.
pub fn line(queue: &steady::Log, text: impl Display) {
    let stamp = time::stamp(time::now());
    queue.say(format_args!("{stamp} {text}"));
}

impl Log {
    pub fn new(queue: steady::Log) -> Self {
        Self {
            queue,
            began: Instant::now(),
            gate: Mutex::default(),
        }
    }

    /// Something about the front itself. Whoever calls this sees to it that it is rare, and
    /// that no stranger can cause it.
    pub fn say(&self, text: impl Display) {
        line(&self.queue, text);
    }

    /// The minute that it is, counted from the start of the front.
    fn minute(&self) -> u64 {
        self.began.elapsed().as_secs() / LOG_TIME.as_secs().max(1)
    }

    /// A line that strangers can cause as often as they like. So it is one of only so many in
    /// a minute, and it takes the room of no warning. Beyond that it is counted under the word.
    fn caused(&self, word: &'static str, line: impl FnOnce(u64) -> String) {
        let (before, pass) = {
            let mut gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
            (gate.turn(self.minute()), gate.pass(word))
        };
        let now = time::now();
        if let Some(counts) = before {
            self.queue.add(left_out(now, &counts).as_bytes(), false);
        }
        if pass {
            self.queue.add(line(now).as_bytes(), false);
        }
    }

    /// The line of a connection that has ended: when, who, which TLS, for how long, and one word
    /// for how it ended. The word is one of ours.
    pub fn connection(
        &self,
        peer: SocketAddrV4,
        tls: Option<Tls>,
        lasted: Duration,
        end: &'static str,
    ) {
        self.caused(end, |now| connection(now, peer, tls, lasted, end));
    }

    /// The system gave no new connection, most likely because it has no more of something.
    /// A crowd of strangers can cause that. The reason is in the words of the system.
    pub fn not_taken(&self, error: &io::Error) {
        self.caused(NOT_TAKEN, |now| {
            let stamp = time::stamp(now);
            format!("{stamp} connection cannot be taken: {error}")
        });
    }

    /// Called now and then, so that a count does not wait for the next connection.
    pub fn look(&self) {
        let before = {
            let mut gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
            gate.turn(self.minute())
        };
        if let Some(counts) = before {
            self.queue
                .add(left_out(time::now(), &counts).as_bytes(), false);
        }
    }

    /// At the end of the front: what was left out and not said yet.
    pub fn end(&self) {
        let rest = {
            let mut gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
            gate.rest()
        };
        if let Some(counts) = rest {
            self.queue
                .add(left_out(time::now(), &counts).as_bytes(), false);
        }
    }
}

/// For tests: a queue whose lines can be read.
#[cfg(test)]
pub mod heard {
    use std::{
        io::{self, Write},
        sync::mpsc,
        thread,
        time::Duration,
    };

    /// Far longer than anything here takes. Reached only when a test fails.
    const LONG: Duration = Duration::from_secs(10);

    /// Whoever reads the log, and how long that takes for each piece.
    struct Output(mpsc::Sender<Vec<u8>>, Duration);

    impl Write for Output {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            thread::sleep(self.1);
            // If the test has gone, there is nobody to tell.
            let _ = self.0.send(bytes.into());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    pub struct Heard {
        pub queue: steady::Log,
        written: mpsc::Sender<Vec<u8>>,
        writes: mpsc::Receiver<Vec<u8>>,
    }

    impl Heard {
        /// A queue that nobody reads yet, as while Docker is away.
        pub fn deaf() -> Self {
            let (written, writes) = mpsc::channel();
            Self {
                queue: steady::Log::default(),
                written,
                writes,
            }
        }

        /// A queue that is read from the start.
        pub fn reading() -> Self {
            let heard = Self::deaf();
            heard.begin();
            heard
        }

        /// Somebody reads from now on. Only once.
        pub fn begin(&self) {
            self.begin_slowly(Duration::ZERO);
        }

        /// The same, by somebody who takes this long for each piece.
        pub fn begin_slowly(&self, each: Duration) {
            let output = Output(self.written.clone(), each);
            self.queue.write_to(output).unwrap();
        }

        /// What is out by now, since the last time.
        pub fn out(&self) -> String {
            let all: Vec<u8> = self.writes.try_iter().flatten().collect();
            String::from_utf8(all).unwrap()
        }

        /// Everything that was said since the last time, once all of it is out.
        pub fn said(&self) -> String {
            self.queue.finish(LONG);
            self.out()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{net::Ipv4Addr, thread};

    use super::{heard::Heard, *};

    fn peer() -> SocketAddrV4 {
        SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 7), 40_000)
    }

    #[test]
    fn a_line_says_when_who_how_and_for_how_long() {
        let lasted = Duration::from_millis(12_345);
        assert_eq!(
            connection(1_798_160_523, peer(), Some(Tls::V1_3), lasted, "closed"),
            "2026-12-25T01:02:03Z connection 192.0.2.7:40000 1.3 12.345 closed"
        );
        assert_eq!(
            connection(0, peer(), Some(Tls::V1_2), Duration::ZERO, "silent"),
            "1970-01-01T00:00:00Z connection 192.0.2.7:40000 1.2 0.000 silent"
        );
        assert_eq!(
            connection(0, peer(), None, Duration::from_micros(1_600), "not_tls"),
            "1970-01-01T00:00:00Z connection 192.0.2.7:40000 - 0.002 not_tls"
        );
    }

    #[test]
    fn a_minute_has_so_many_lines_and_then_a_count() {
        let mut gate = Gate::default();
        let mut written = 0;
        for number in 0..LOG_LINES + 30 {
            assert_eq!(gate.turn(0), None);
            let word = if number % 3 == 0 { "silent" } else { "fault" };
            written += u32::from(gate.pass(word));
        }
        assert_eq!(written, LOG_LINES);
        // The next minute says how many were left out and how each of them ended, once, and
        // begins anew.
        assert_eq!(gate.turn(1), Some(vec![("silent", 10), ("fault", 20)]));
        assert_eq!(gate.turn(1), None);
        assert!(gate.pass("closed"));
        assert_eq!(gate.turn(2), None);
        // Also when nothing was written in between.
        for _ in 0..LOG_LINES + 1 {
            gate.pass("closed");
        }
        assert_eq!(gate.turn(9), Some(vec![("closed", 1)]));
        // And at the end of the front, for the minute that is not over.
        for _ in 0..LOG_LINES + 4 {
            gate.pass("closed");
        }
        assert_eq!(gate.rest(), Some(vec![("closed", 4)]));
        assert_eq!(gate.rest(), None);
        let line = left_out(1_798_160_523, &[("not_tls", 25), ("silent", 5)]);
        let counted = " left out 30 more lines about connections: 25 not_tls, 5 silent";
        assert_eq!(line, ["2026-12-25T01:02:03Z", counted].concat());
    }

    /// What goes through the log as a whole: the lines of a minute, the count, and what the
    /// front says about itself beside them.
    #[test]
    fn strangers_get_only_so_many_lines_and_the_front_all_of_its_own() {
        let heard = Heard::reading();
        let log = Log::new(heard.queue.clone());
        let lines = usize::try_from(LOG_LINES).unwrap();
        for _ in 0..lines + 25 {
            log.connection(peer(), None, Duration::ZERO, "not_tls");
            log.not_taken(&io::Error::from(io::ErrorKind::OutOfMemory));
        }
        for number in 0..3 * lines {
            log.say(format_args!("its own line {number}"));
        }
        log.end();
        log.end();
        let said = heard.said();
        let of_strangers = said.lines().filter(|line| line.contains(" connection "));
        assert_eq!(of_strangers.count(), lines, "{said}");
        let own = said.lines().filter(|line| line.contains(" its own line "));
        assert_eq!(own.count(), 3 * lines, "{said}");
        // Half of the lines of the minute went to each kind, and the rest of each is counted.
        let each = lines / 2 + 25;
        let count = format!(" left out {} more lines about connections: ", 2 * each);
        let by_word = format!("{each} not_tls, {each} cannot_be_taken\n");
        assert!(said.ends_with(&[count, by_word].concat()), "{said}");
        assert_eq!(said.matches(" left out ").count(), 1, "{said}");
        // Each line begins with the time and a word of ours.
        for line in said.lines() {
            let (time, rest) = line.split_once(' ').unwrap();
            assert_eq!(time.len(), 20, "{line}");
            let word = rest.split(' ').next().unwrap();
            assert!(["connection", "its", "left"].contains(&word), "{line}");
        }
    }

    #[test]
    fn what_was_left_out_is_said_when_its_minute_is_over() {
        let heard = Heard::reading();
        let mut log = Log::new(heard.queue.clone());
        // A front whose first minute is over in a moment.
        let moment = Duration::from_secs(1);
        log.began = Instant::now().checked_sub(LOG_TIME - moment).unwrap();
        for _ in 0..LOG_LINES + 7 {
            log.connection(peer(), None, Duration::ZERO, "not_tls");
        }
        log.look();
        assert!(!heard.said().contains(" left out "));
        thread::sleep(moment);
        log.look();
        log.look();
        let said = heard.said();
        assert_eq!(said.matches(" left out ").count(), 1, "{said}");
        let counted = " left out 7 more lines about connections: 7 not_tls\n";
        assert!(said.ends_with(counted), "{said}");
        // And the next minute has its lines again.
        log.connection(peer(), None, Duration::ZERO, "closed");
        assert!(heard.said().ends_with(" closed\n"));
    }

    /// While nobody reads the log, the queue fills. What strangers cause is dropped first, and
    /// what the front says about itself still has room.
    #[test]
    fn what_strangers_cause_never_takes_the_room_of_a_warning() {
        let heard = Heard::deaf();
        // As much as the queue takes of ordinary lines, long ones and then short ones, put
        // there by somebody else so that the count of a minute does not stand in the way.
        for _ in 0..400 {
            heard.queue.add(&[b'x'; 1000], false);
        }
        for _ in 0..2000 {
            heard.queue.add(b"x", false);
        }
        let log = Log::new(heard.queue.clone());
        log.connection(peer(), None, Duration::ZERO, "not_tls");
        log.not_taken(&io::Error::from(io::ErrorKind::OutOfMemory));
        log.say("the front says this about itself");
        heard.begin();
        let said = heard.said();
        assert!(!said.contains(" connection "), "a line of a stranger");
        assert!(said.ends_with(" the front says this about itself\n"));
    }
}
