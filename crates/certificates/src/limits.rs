//! Every number of this program. Only what the server has to know as well is in `crates/types`: how
//! large `state.json` can be, and the pauses between two orders.

use std::time::Duration;

/// The program sleeps for this long at most. So it notices a clock that was put right, and a file
/// that a person has changed.
pub const LOOK: Duration = Duration::from_secs(10 * 60);
/// And for this long at least, whatever the files say.
pub const PAUSE: Duration = Duration::from_secs(1);

/// One order from its first question to the certificate. After that it counts as one that failed.
pub const ORDER: Duration = Duration::from_secs(10 * 60);
/// One question to the authority, from looking up its name to the end of the answer.
pub const QUESTION: Duration = Duration::from_secs(30);
/// Each address of the authority has this long to take a connection, and only so many are tried.
pub const CONNECT: Duration = Duration::from_secs(5);
pub const ADDRESSES: usize = 4;
/// The first lines of an answer, and what follows them. A front takes no larger certificate.
pub const HEAD: usize = 16 * 1024;
pub const ANSWER: usize = 64 * 1024;
/// The authority can ask us to wait for so many seconds, and what is longer is passed over.
pub const WAIT: u64 = 60 * 60;

/// From writing the proof until the authority may look for it.
pub const SHOWN: Duration = Duration::from_secs(3);
/// The front looks at its files once in this time, and the second look comes in time in any case.
const _: () = assert!(SHOWN.as_millis() > 2 * front::limits::LOOK.as_millis());
/// Before the authority is asked for the first time whether it is done. Each time after that it is
/// twice as long.
pub const AGAIN: Duration = Duration::from_secs(1);
/// After this long nobody asks any more, once for the proof and once for the certificate.
pub const DONE: Duration = Duration::from_secs(2 * 60);
