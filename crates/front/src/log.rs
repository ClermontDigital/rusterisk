//! What the front says: one line for each connection, and a few about itself. Never a byte of
//! what passed through it.
//!
//! **This body waits for the crate into which the queue of the engine's log moves.** Until then,
//! whoever says something writes it to standard error itself. So a log that nobody takes can make
//! the front wait, which the queue ends. Everything that the front says goes through here, so
//! nothing else has to change then.

use std::{
    fmt::Display,
    io::{self, Write},
    net::SocketAddrV4,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use preface::Tls;

use crate::{limits::LOG_LINES, time};

pub struct Log {
    began: Instant,
    gate: Mutex<Gate>,
}

/// Counts the lines about connections of one second.
#[derive(Debug, Default)]
struct Gate {
    second: u64,
    lines: u32,
    left_out: u64,
}

impl Gate {
    /// Goes on to this second. Gives the number of lines that were left out before it, once.
    fn turn(&mut self, second: u64) -> Option<u64> {
        if second == self.second {
            return None;
        }
        self.second = second;
        self.lines = 0;
        let left_out = std::mem::take(&mut self.left_out);
        (left_out > 0).then_some(left_out)
    }

    /// Whether one more line may be written in the second that it is at.
    fn pass(&mut self) -> bool {
        if self.lines < LOG_LINES {
            self.lines += 1;
            true
        } else {
            self.left_out += 1;
            false
        }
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
    format!("{stamp} {peer} {tls} {:.3} {end}\n", lasted.as_secs_f64())
}

fn left_out(now: u64, count: u64) -> String {
    let stamp = time::stamp(now);
    format!("{stamp} {count} more connections have ended, and their lines were left out\n")
}

fn write(line: &str) {
    // If nobody takes it, there is nobody to tell.
    let _ = io::stderr().lock().write_all(line.as_bytes());
}

/// The last words of a fault of ours: where it was, and nothing of what it had in its hands.
pub fn fault(place: impl Display) {
    let stamp = time::stamp(time::now());
    write(&format!("{stamp} a fault of ours at {place}\n"));
}

impl Default for Log {
    fn default() -> Self {
        Self {
            began: Instant::now(),
            gate: Mutex::default(),
        }
    }
}

impl Log {
    /// Something about the front itself. Whoever calls this sees to it that it is rare.
    pub fn say(&self, text: impl Display) {
        let stamp = time::stamp(time::now());
        write(&format!("{stamp} {text}\n"));
    }

    /// The line of a connection that has ended: when, who, which TLS, for how long, and one word
    /// for how it ended.
    pub fn connection(&self, peer: SocketAddrV4, tls: Option<Tls>, lasted: Duration, end: &str) {
        let (before, pass) = {
            let mut gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
            (gate.turn(self.began.elapsed().as_secs()), gate.pass())
        };
        let now = time::now();
        if let Some(count) = before {
            write(&left_out(now, count));
        }
        if pass {
            write(&connection(now, peer, tls, lasted, end));
        }
    }

    /// Called now and then, so that a count does not wait for the next connection.
    pub fn look(&self) {
        let before = {
            let mut gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
            gate.turn(self.began.elapsed().as_secs())
        };
        if let Some(count) = before {
            write(&left_out(time::now(), count));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;

    #[test]
    fn a_line_says_when_who_how_and_for_how_long() {
        let peer = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 7), 40_000);
        let lasted = Duration::from_millis(12_345);
        assert_eq!(
            connection(1_798_160_523, peer, Some(Tls::V1_3), lasted, "closed"),
            "2026-12-25T01:02:03Z 192.0.2.7:40000 1.3 12.345 closed\n"
        );
        assert_eq!(
            connection(0, peer, Some(Tls::V1_2), Duration::ZERO, "silent"),
            "1970-01-01T00:00:00Z 192.0.2.7:40000 1.2 0.000 silent\n"
        );
        assert_eq!(
            connection(0, peer, None, Duration::from_micros(1_600), "not_tls"),
            "1970-01-01T00:00:00Z 192.0.2.7:40000 - 0.002 not_tls\n"
        );
    }

    #[test]
    fn a_second_has_so_many_lines_and_then_a_count() {
        let mut gate = Gate::default();
        let mut written = 0;
        for _ in 0..LOG_LINES + 30 {
            assert_eq!(gate.turn(0), None);
            written += u32::from(gate.pass());
        }
        assert_eq!(written, LOG_LINES);
        // The next second says how many were left out, once, and begins anew.
        assert_eq!(gate.turn(1), Some(30));
        assert_eq!(gate.turn(1), None);
        assert!(gate.pass());
        assert_eq!(gate.turn(2), None);
        // Also when nothing was written in between.
        for _ in 0..LOG_LINES + 1 {
            gate.pass();
        }
        assert_eq!(gate.turn(9), Some(1));
        assert_eq!(
            left_out(1_798_160_523, 30),
            "2026-12-25T01:02:03Z 30 more connections have ended, and their lines were left out\n"
        );
    }
}
