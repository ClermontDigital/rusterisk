//! Puts what `tracing` says into the queue of the log, which is in `crates/steady`.

use std::io::{self, Write};

pub use steady::Log;
use tracing::{Level, Metadata};
use tracing_subscriber::fmt::MakeWriter;

/// Where `tracing` writes.
pub struct Lines(pub Log);

/// Takes one line, which comes as a whole.
pub struct Line<'a> {
    log: &'a Log,
    is_warning: bool,
}

impl Write for Line<'_> {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        self.log.add(line, self.is_warning);
        Ok(line.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Lines {
    type Writer = Line<'a>;

    fn make_writer(&'a self) -> Line<'a> {
        let is_warning = false;
        Line {
            log: &self.0,
            is_warning,
        }
    }

    /// Warnings and errors have some room of their own. A call for help is worth a warning.
    fn make_writer_for(&'a self, about: &Metadata<'_>) -> Line<'a> {
        let is_warning = *about.level() <= Level::WARN;
        Line {
            log: &self.0,
            is_warning,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use tracing::{error, info, subscriber::with_default, warn};

    use super::*;
    use crate::test_support::{LONG, log_of};

    struct Output(mpsc::Sender<Vec<u8>>);

    impl Write for Output {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.send(bytes.into()).unwrap();
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_warning_has_room_when_other_lines_have_none() {
        let log = Log::default();
        let lines = tracing_subscriber::fmt().with_ansi(false);
        let lines = lines.with_writer(Lines(log.clone())).finish();
        let say = || {
            for _ in 0..5_000 {
                info!("a line like many others, and there is no end of them");
            }
            warn!("a warning");
            error!("an error");
            info!("too late");
        };
        // Whether anybody reads a line must not hang on the other tests, and `log_of` sees to that.
        let elsewhere = log_of(|| with_default(lines, say));
        assert_eq!(elsewhere, "");
        let (written, writes) = mpsc::channel();
        log.write_to(Output(written)).unwrap();
        log.finish(LONG);
        let said: Vec<u8> = writes.try_iter().flatten().collect();
        let said = String::from_utf8(said).unwrap();
        assert!(said.contains("WARN") && said.contains("a warning"));
        assert!(said.contains("ERROR") && said.contains("an error"));
        assert!(said.contains("INFO") && !said.contains("too late"));
    }
}
