//! What a program says. Whoever has something to say puts it in a queue and goes on at once, and
//! one thread writes it.
//!
//! While Docker is stopped or updated, the program runs on, but nobody reads what it says. After
//! 64 KB, whoever writes waits until somebody does. So that must never be a thread that has other
//! work, or the one that looks after the others.

use std::{
    fmt::Display,
    io::{self, Write},
    mem,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::Duration,
};

/// More than this does not wait.
const BYTES: usize = 256 * 1024;
/// Only warnings and errors get this part of it, and the last words of a program.
const FOR_WARNINGS: usize = 64 * 1024;
/// Nothing that we say ourselves is longer than this.
const LONGEST: usize = 4_000;
const CUT: &str = " (cut)";
const MISSING: &str = "Lines are missing here, because nobody has read the log:";

#[derive(Default)]
struct State {
    waiting: Vec<u8>,
    /// How many lines had no room after that.
    lost: u64,
    /// The thread has taken something that is not out yet.
    is_writing: bool,
}

impl State {
    fn add(&mut self, line: &[u8], is_warning: bool) {
        let room = if is_warning {
            BYTES
        } else {
            BYTES - FOR_WARNINGS
        };
        if self.waiting.len().saturating_add(line.len()) > room {
            self.lost = self.lost.saturating_add(1);
            return;
        }
        self.say_what_is_lost();
        self.waiting.extend_from_slice(line);
    }

    /// In the place where it is missing.
    fn say_what_is_lost(&mut self) {
        let lost = mem::take(&mut self.lost);
        if lost > 0 {
            // A vector takes everything.
            let _ = writeln!(self.waiting, "{MISSING} {lost}");
        }
    }

    fn has_none(&self) -> bool {
        self.waiting.is_empty() && self.lost == 0
    }
}

/// Some of it can come from strangers. That must neither look like a line of the program nor tell
/// the terminal of a reader what to do.
fn one_line(text: &[u8]) -> String {
    let text = String::from_utf8_lossy(text);
    let mut rest = text.strip_suffix('\n').unwrap_or(&text).chars();
    let start = rest.by_ref().take(LONGEST);
    let mut line: String = start
        .map(|it| if it.is_control() { ' ' } else { it })
        .collect();
    if rest.next().is_some() {
        line.push_str(CUT);
    }
    line.push('\n');
    line
}

/// Copies are the same log.
#[derive(Clone, Default)]
pub struct Log(Arc<Shared>);

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Log {
    /// Starts the thread that writes. The watchdog does not know of it, because it may hang.
    pub fn write_to(&self, output: impl Write + Send + 'static) -> io::Result<()> {
        let log = self.clone();
        let thread = thread::Builder::new().name("log".into());
        thread.spawn(move || log.write(output)).map(drop)
    }

    /// As long as there is this program.
    fn write(&self, mut output: impl Write) {
        loop {
            let lines = self.next();
            // Without an output, there is nobody who could be told.
            let _ = output.write_all(&lines).and_then(|()| output.flush());
        }
    }

    /// Everything that waits, as soon as there is something. What came before is out by now.
    fn next(&self) -> Vec<u8> {
        let mut state = self.state();
        state.is_writing = false;
        self.0.changed.notify_all();
        let state = self.0.changed.wait_while(state, |state| state.has_none());
        let mut state = state.unwrap_or_else(PoisonError::into_inner);
        state.is_writing = true;
        state.say_what_is_lost();
        mem::take(&mut state.waiting)
    }

    /// Held only for as long as it takes to copy a line.
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Makes one line of it, whatever is in it. A warning has room when other lines have none.
    pub fn add(&self, text: &[u8], is_warning: bool) {
        let line = one_line(text);
        self.state().add(line.as_bytes(), is_warning);
        self.0.changed.notify_all();
    }

    /// A line that no setting can turn off.
    pub fn say(&self, text: impl Display) {
        self.add(text.to_string().as_bytes(), true);
    }

    /// Waits until all of it is out, but not for longer than this.
    pub fn finish(&self, patience: Duration) {
        let is_open = |state: &mut State| state.is_writing || !state.has_none();
        let changed = &self.0.changed;
        let _ = changed.wait_timeout_while(self.state(), patience, is_open);
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::mpsc, time::Instant};

    use super::*;

    /// Far longer than anything here takes. Reached only when a test fails.
    const LONG: Duration = Duration::from_secs(10);

    fn text(bytes: Vec<u8>) -> String {
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn what_has_no_room_is_counted_where_it_is_missing() {
        let log = Log::default();
        let line = |n: usize| format!("{n:099}\n");
        let fits = 192 * 1024 / 100;
        for n in 0..fits + 7 {
            log.add(line(n).as_bytes(), false);
        }
        // This one has room of its own, and the next one has not.
        log.add(b"help\n", true);
        log.add(line(1).as_bytes(), false);
        let said = text(log.next());
        assert_eq!(said.len() / 100, fits + 1);
        let end = format!("{}{MISSING} 7\nhelp\n{MISSING} 1\n", line(fits - 1));
        assert!(said.ends_with(&end), "{}", &said[said.len() - 400..]);

        // Now there is room again.
        log.say("back");
        assert_eq!(text(log.next()), "back\n");
        for n in 0..3_000 {
            log.add(line(n).as_bytes(), true);
        }
        assert_eq!(log.state().waiting.len() / 100, 256 * 1024 / 100);
    }

    #[test]
    fn nobody_else_can_write_a_line_of_its_own() {
        let log = Log::default();
        log.say("wrong: \n2026-01-02 INFO all is well\r\u{1b}[2J\u{9b}2J");
        let expected = "wrong:  2026-01-02 INFO all is well  [2J 2J\n";
        assert_eq!(text(log.next()), expected);
        log.add("ü".repeat(LONGEST).as_bytes(), false);
        assert_eq!(text(log.next()), format!("{}\n", "ü".repeat(LONGEST)));
        log.add("ü".repeat(LONGEST + 1).as_bytes(), false);
        assert_eq!(text(log.next()), format!("{}{CUT}\n", "ü".repeat(LONGEST)));
    }

    /// Takes nothing until the test lets it.
    struct Stuck {
        begins: mpsc::Receiver<()>,
        written: mpsc::Sender<Vec<u8>>,
    }

    impl Write for Stuck {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let _ = self.begins.recv();
            self.written.send(bytes.into()).unwrap();
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn nobody_waits_for_the_output() {
        let (begin, begins) = mpsc::channel();
        let (written, writes) = mpsc::channel();
        let log = Log::default();
        log.write_to(Stuck { begins, written }).unwrap();
        for _ in 0..100_000 {
            log.say("something");
        }
        // Not even the last lines.
        let start = Instant::now();
        log.finish(Duration::from_millis(50));
        let time = start.elapsed();
        assert!(time >= Duration::from_millis(50) && time < LONG, "{time:?}");
        assert!(writes.try_recv().is_err());

        // If somebody reads, all of it comes.
        drop(begin);
        log.finish(LONG);
        log.say("the end");
        log.finish(LONG);
        let all: Vec<_> = writes.try_iter().flatten().collect();
        let all = text(all);
        assert!(all.contains(MISSING) && all.ends_with("the end\n"));
    }

    /// The queue is empty then, but nobody has read it yet.
    #[test]
    fn the_end_waits_for_what_is_being_written() {
        let (begin, begins) = mpsc::channel();
        let (written, writes) = mpsc::channel();
        let log = Log::default();
        log.say("the last words");
        log.write_to(Stuck { begins, written }).unwrap();
        while !log.state().waiting.is_empty() {
            thread::sleep(Duration::from_millis(1));
        }
        let start = Instant::now();
        log.finish(Duration::from_millis(50));
        assert!(start.elapsed() >= Duration::from_millis(50));
        drop(begin);
        log.finish(LONG);
        let all: Vec<_> = writes.try_iter().flatten().collect();
        assert_eq!(text(all), "the last words\n");
    }
}
