//! Every number of the front. The engine and the server have theirs in `crates/types`. The front
//! has its own, because it uses no crate that has others behind it.

use std::time::Duration;

/// A handshake has this long, counted from the moment the connection was taken.
pub const HANDSHAKE: Duration = Duration::from_secs(5);
/// What a client may send until its handshake has ended.
pub const HANDSHAKE_BYTES: usize = 16 * 1024;

/// Our own memory for what waits, each way. Beyond it, the other side waits.
pub const WAITING: usize = 16 * 1024;
/// One piece on its way to a client. It is a little less than may wait: when a client has asked
/// for new keys, `rustls` puts a message of its own before the next piece, and both have to fit.
pub const PIECE: usize = WAITING - 256;
/// For this long, what waits is still sent after one side has closed.
pub const ENDING: Duration = Duration::from_secs(10);
/// A piece that waits for a desk phone has this long. A phone on any line takes one in far less.
pub const TAKING: Duration = Duration::from_secs(10);
/// While one waits, the front asks this often whether the engine still holds the connection.
pub const ASKING: Duration = Duration::from_secs(1);
/// After an ordinary end, what the client has not confirmed has this long. Then the front lets
/// go of the connection, and the kernel keeps nothing of it.
pub const LEAVING: Duration = Duration::from_secs(2);
/// So many connections have that at a time, outside the places. For one more, the address
/// that has the most of them gives up its oldest.
pub const LEAVERS: usize = 64;

/// A new client waits this long for an engine or a server that is away, because some phones wait
/// half a minute after a try that has failed.
pub const AWAY: Duration = Duration::from_secs(5);
/// Between two tries to reach it.
pub const AWAY_PAUSE: Duration = Duration::from_millis(100);
/// A request to be a phone has this long to arrive whole, from its first byte.
pub const OPENING: Duration = Duration::from_secs(5);
/// And its answer has this long to go out, whatever it is.
pub const OPENING_ANSWER: Duration = Duration::from_secs(5);

/// Places for connections whose handshake has not ended.
pub const UNFINISHED: usize = 100;
/// A connection for which somebody else gives a place up waits until that one has ended, which
/// takes one round, and never longer than this.
pub const GIVING_WAY: Duration = Duration::from_secs(5);
/// Handshakes that one address has in store.
pub const STORE: u64 = 64;
/// How many of them come back in a second.
pub const STORE_BACK: u64 = 20;
/// The stores are counted for this many addresses, the last ones that came.
pub const STORES: usize = 1024;

/// Lines in the log that strangers can cause in one minute. Beyond it, they are counted.
pub const LOG_LINES: u32 = 60;
/// The minute that they are counted for.
pub const LOG_TIME: Duration = Duration::from_secs(60);
/// The last words of the front wait this long for somebody who reads the log, and no longer.
pub const LAST_WORDS: Duration = Duration::from_secs(1);
/// Faults of ours from one place in the code that are written in any case.
pub const FAULTS_IN_FULL: u64 = 10;
/// After those, one from that place is written in this time, with a count of the others.
pub const FAULTS_EVERY: Duration = Duration::from_secs(10);

/// How often the watchdog looks at the threads of the front.
pub const WATCH: Duration = Duration::from_secs(1);
/// A thread that has not moved on for this many looks in a row does not come back, and the
/// front ends.
pub const LOOKS: u32 = 5;
/// A thread that has nothing to do says so this often, which is more often than anybody looks.
pub const BEAT: Duration = Duration::from_millis(500);
/// The thread that passes bytes on does its work in rounds, and looks at the clock and at what
/// has come between them. In one round it goes on with at most this many connections.
pub const ROUND: u32 = 61;
/// And one connection passes on at most this much each way in one round, and a piece more.
/// Then the others have their turn.
pub const ROUND_BYTES: usize = 64 * 1024;
/// New connections that are taken in one round.
pub const ROUND_NEW: u32 = 16;

/// A file with a key and its certificates, or with roots, is never larger.
pub const CERTIFICATE_FILE: u64 = 64 * 1024;
/// Certificates in one chain.
pub const CHAIN: usize = 8;
/// Roots in `roots.pem`.
pub const ROOTS: usize = 16;
/// A proof counts while its file is younger.
pub const PROOF_AGE: u64 = 60 * 60;
/// How often the front looks for a new certificate, and how often it writes `problem` at most.
pub const LOOK: Duration = Duration::from_secs(1);

/// The front counts as well only when it has run for this long, so that one which fails soon
/// after each start never does.
pub const SETTLED: Duration = Duration::from_secs(10);
/// How long the question whether the front is well waits for its answer.
pub const CHECK: Duration = Duration::from_secs(3);
/// Docker asks once a second at most. More connections than this from the address of the
/// question, in this time, are not the question, and the log says so.
pub const OWN_QUESTIONS: u32 = 20;
pub const OWN_TIME: Duration = Duration::from_secs(10);
/// It says so this often at most.
pub const OWN_SAID: Duration = Duration::from_secs(60);

/// After the system has refused a new connection, for want of memory or of open files.
pub const ACCEPT_PAUSE: Duration = Duration::from_millis(100);
/// Connections that the kernel keeps until the front takes them.
pub const BACKLOG: u32 = 256;
/// Open files that the front asks the system for: two for each place, those that are just being
/// pushed out, those that have just ended, and its own.
pub const OPEN_FILES: u64 = 2048;

/// What differs between the two fronts.
#[derive(Debug, PartialEq, Eq)]
pub struct Numbers {
    /// Places for connections whose handshake has ended.
    pub places: usize,
    /// What the kernel is asked to keep of what a client has sent. Linux keeps about twice
    /// what it is asked for, so this is half of what it then holds for the connection.
    pub kernel_in: usize,
    /// The same for what goes to a client.
    pub kernel_out: usize,
    /// A connection on which nothing passes for this long, either way, is closed.
    pub silence: Duration,
    /// And one whose client does not confirm what was sent for this long.
    pub user_timeout: Duration,
}

/// Desk phones. The engine decides who stays, so the places are a wall that it never reaches.
/// The kernel holds 16 KB each way, which is far more than a message of a phone.
pub const PHONES: Numbers = Numbers {
    places: 450,
    kernel_in: 8 * 1024,
    kernel_out: 8 * 1024,
    silence: Duration::from_secs(120),
    user_timeout: Duration::from_secs(30),
};

/// Pages. A page is larger than a message of a phone, so the kernel holds 64 KB on the way to
/// a browser, and 16 KB of what a browser has sent.
pub const WEB: Numbers = Numbers {
    places: 256,
    kernel_in: 8 * 1024,
    kernel_out: 32 * 1024,
    silence: Duration::from_secs(60),
    user_timeout: Duration::from_secs(100),
};

#[cfg(test)]
mod tests {
    use super::*;

    /// For desk phones these times stand behind a wall of places that gives way to nobody,
    /// so none of them changes without somebody deciding it.
    #[test]
    fn the_times_that_a_client_has_are_what_was_decided() {
        let seconds = Duration::from_secs;
        let phones = (PHONES.silence, PHONES.user_timeout);
        assert_eq!(phones, (seconds(120), seconds(30)));
        let pages = (WEB.silence, WEB.user_timeout);
        assert_eq!(pages, (seconds(60), seconds(100)));
        // And a piece that waits for a desk phone, with how often the engine is asked.
        assert_eq!((TAKING, ASKING), (seconds(10), seconds(1)));
        assert_eq!((HANDSHAKE, ENDING), (seconds(5), seconds(10)));
        // And what a client has not confirmed after an ordinary end, for so many at a time.
        assert_eq!((LEAVING, LEAVERS), (seconds(2), 64));
    }
}
