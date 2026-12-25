//! What stands in the log.

use std::{
    fmt::{Debug, Write},
    sync::mpsc,
};

use tracing::{
    Event, Metadata, Subscriber,
    field::Field,
    span::{Attributes, Id, Record},
    subscriber::{set_global_default, with_default},
};

/// Hands on each line, as long as somebody wants them.
struct Log(mpsc::Sender<String>);

impl Subscriber for Log {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }

    fn event(&self, event: &Event<'_>) {
        let mut line = String::new();
        event.record(&mut |field: &Field, value: &dyn Debug| {
            write!(line, "{field}={value:?} ").unwrap();
        });
        let _ = self.0.send(line);
    }

    // Nobody here uses spans.

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn enter(&self, _: &Id) {}

    fn exit(&self, _: &Id) {}
}

/// Runs this, and gives the lines that it has written into the log.
pub fn log_of(run: impl FnOnce()) -> Vec<String> {
    // While there is only one log, `tracing` asks the thread that comes to a line first whether
    // anybody reads it. In a test without a log that is a no, and it counts for good and for all.
    let _ = set_global_default(Log(mpsc::channel().0));
    let (log, lines) = mpsc::channel();
    with_default(Log(log), run);
    lines.try_iter().collect()
}
