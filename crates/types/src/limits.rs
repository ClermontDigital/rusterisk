//! Every limit in one place, so that nobody types a number twice. `docs/ARCHITECTURE.md` says what
//! each of them is for.
//!
//! "Not measured" means that a provider, a phone, a network or an emergency service decides what is
//! right, and that nobody has looked yet. Such a number is a guess and proves nothing. "Estimated,
//! not measured" means the same for what we decide ourselves: the finished recording, or what the
//! engine then needs, will show whether it is right.
//!
//! "Not read" means that no code goes by this number. Either the rule is planned and does not hold
//! yet, or other code holds it with a number of its own, and the two can come apart.

use std::{ops::RangeInclusive, time::Duration};

const KB: usize = 1024;
const MB: usize = 1024 * KB;
const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(60 * 60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

const fn seconds(each: [u64; 5]) -> [Duration; 5] {
    let [a, b, c, d, e] = each;
    [
        Duration::from_secs(a),
        Duration::from_secs(b),
        Duration::from_secs(c),
        Duration::from_secs(d),
        Duration::from_secs(e),
    ]
}

// What a phone can send.

pub const SIP_BYTES_UDP: usize = 8 * KB;
pub const SIP_BYTES_APP: usize = 32 * KB;
pub const SIP_HEADERS: usize = 100;
pub const SDP_BYTES: usize = 16 * KB;
pub const DIALLED_CHARACTERS: usize = 32;

// Connections of apps. Those without a key have not shown yet who they are.

pub const APP_CONNECTIONS: usize = 200;
/// Of these, pages in browsers have this many together. The others are for apps, which a call
/// has to wake, whatever another system does with its pages.
pub const PAGE_CONNECTIONS: usize = 150;
pub const APP_CONNECTIONS_PER_KEY: usize = 3;
pub const KEYLESS_CONNECTIONS: usize = 100;
/// Not read.
pub const KEYLESS_CONNECTIONS_PER_ADDRESS: usize = 10;
pub const KEYLESS_TIME: Duration = Duration::from_secs(10);
/// Not read: the front goes by `LONGEST` in the crate `webs`, which is as much.
pub const KEYLESS_HEADER_BYTES: usize = 8 * KB;

// Pages in a browser. Each connection takes a ticket.

/// One more pushes out the oldest one of that device.
pub const TICKETS_PER_DEVICE: usize = 5;
pub const TICKETS: usize = 500;
pub const TICKET_TIME: Duration = MINUTE;
/// After this long a page has to come in with a new ticket, so that its own server is asked again
/// whether this person may still call. A call that is up is not cut off.
pub const BROWSER_CONNECTION_TIME: Duration = Duration::from_secs(12 * 60 * 60);
/// A connection that only waits for the end of its call is closed so long after that at the latest.
pub const CONNECTION_LOOKED_AT_AGAIN: Duration = Duration::from_secs(1);
/// A call goes on for so long without a connection and without sound. An app or a page whose
/// network has changed is back within a few seconds.
pub const CUT_OFF_FOR: Duration = Duration::from_secs(30);

// Signing in.

/// Not read.
pub const PASSWORD_CHARACTERS: usize = 32;
pub const CHALLENGE_TIME: Duration = Duration::from_secs(5 * 60);
/// How many challenges are remembered for each device, and for each stranger who calls for help,
/// with their counters.
pub const CHALLENGES_PER_DEVICE: usize = 8;
/// After this many failures within `FAILURES_WITHIN`, a device gets one answer in `FAILED_WAIT` at
/// that address.
pub const FAILURES: usize = 10;
pub const FAILURES_WITHIN: Duration = MINUTE;
pub const FAILED_WAIT: Duration = Duration::from_secs(5);
/// What a phone may ask for. More or less becomes the nearest of these. Short, so that a phone that
/// we have lost rings again within minutes.
pub const REGISTRATION_TIME: RangeInclusive<Duration> = MINUTE..=Duration::from_secs(5 * 60);
/// How long a removed device can still be there.
pub const REMOVED_WITHIN: Duration = Duration::from_secs(5);

// Calls. A leg is one phone in one call.

pub const LEGS: usize = 200;
/// Of those, for all calls on lines together that have not confirmed our answer yet.
pub const UNCONFIRMED_LEGS: usize = 120;
/// Beyond `LEGS`, for calls to emergency services only: 20 calls that each try two trunks.
pub const EMERGENCY_LEGS: usize = 60;
pub const EMERGENCY_CALLS: usize = 20;
pub const LEG_BYTES: usize = 512 * KB;
pub const ROUNDS_WAITING: usize = 20;
/// How many new sounds of a leg that rings the exchange hears of. The one of the answer always
/// counts.
pub const SOUNDS_BEFORE_ANSWER: usize = 8;
/// Of a device, and of a leg that has none. `BYE` and `CANCEL` are not counted.
pub const REQUESTS_PER_SECOND: usize = 20;
pub const PHONES_PER_CALL: usize = 32;
/// A group leaves this many places free for other calls, but rings `GROUP_RINGS` phones as long as
/// there are places at all: `min(PHONES_PER_CALL, free, max(GROUP_RINGS, free - LEGS_KEPT))`.
pub const LEGS_KEPT: usize = 40;
pub const GROUP_RINGS: usize = 5;
/// How long a call waits for the first phone to ring. A push needs a while to wake an app. Not
/// measured, the phone decides.
pub const RINGS_WITHIN: Duration = Duration::from_secs(15);
/// For so long an app that a push can wake rings only where it has signed in since the call began
/// to ring, because one that sleeps can look as if it were there. Two thirds of the time in which
/// a phone has to ring.
pub const AWAKE_ONLY: Duration = Duration::from_secs(RINGS_WITHIN.as_secs() * 2 / 3);

/// The same for a call that rings for `rings`: two thirds of that, and never longer than
/// `AWAKE_ONLY`.
pub fn awake_only(rings: Duration) -> Duration {
    (rings * 2 / 3).min(AWAKE_ONLY)
}
/// After this long a phone stops ringing by itself, in case every message to it gets lost. It is a
/// little longer than the exchange ever lets it ring. Not for calls to the outside: someone there
/// can take longer to answer.
pub const PHONE_RINGS_AT_MOST: Duration =
    Duration::from_secs(RINGS_WITHIN.as_secs() + *RING_SECONDS.end() as u64 + 5);
pub const CALLS_STARTED_PER_DEVICE: usize = 4;
/// So long the phone rings that has transferred a call which nobody takes.
pub const COMES_BACK_RINGS: Duration = Duration::from_secs(30);
/// A phone that wants to transfer a call has a reply after this long at the latest. It waits longer
/// than that by itself.
pub const TRANSFER_REPLY_WITHIN: Duration = Duration::from_secs(5);
/// So long the end of its call waits until the phone knows that the transfer is done.
pub const TRANSFER_END_WAITS: Duration = Duration::from_secs(1);
/// A call to emergency services can be longer as long as sound or reports (RTCP) come from one of its
/// ends.
pub const LONGEST_CALL: Duration = Duration::from_secs(4 * 60 * 60);
/// After this long without sound and without a report (RTCP), the engine asks the phone whether it
/// is still there, and again each time that it has been quiet for as long. Not measured, the phone
/// decides.
pub const QUIET_BEFORE_ASKING: Duration = MINUTE;
/// An emergency call ends by itself only when neither end could be reached for this long.
pub const EMERGENCY_UNREACHABLE: Duration = Duration::from_secs(10 * 60);
/// What is left of a call after its end, to finish its messages.
pub const ENDED_BYTES: usize = 4 * KB;
pub const ENDED_TIME: Duration = Duration::from_secs(32);
/// For calls for help, and as many again for all others.
pub const ENDED_CALLS: usize = 500;

// Calls to emergency services. Three are counted apart in all that follows: a device at its home,
// the same device at all its other addresses together, and a stranger. That is an address from
// which nobody has signed in, or over TLS the name of a phone that was given. An app or a browser
// counts once, wherever it is. "All strangers" are two counts as well: those on local networks, and
// those over TLS.

/// For a device, twice: see above.
pub const EMERGENCY_CALLS_PER_DEVICE: usize = 2;
pub const CALLS_PER_STRANGER: usize = 1;
/// Of all strangers.
pub const STRANGER_CALLS: usize = 4;
/// The same on local networks while the engine has no list of phones, so that nobody can sign in.
pub const STRANGER_CALLS_WITHOUT_LIST: usize = EMERGENCY_CALLS;
/// The engine asks a phone in such a call after this long without sound and without a report. Not
/// measured, the phone decides.
pub const EMERGENCY_QUIET_BEFORE_ASKING: Duration = Duration::from_secs(10);
/// After this long, a question in such a call counts as one without a reply. Not measured, the
/// phone decides.
pub const EMERGENCY_REPLY_WITHIN: Duration = Duration::from_secs(4);
/// How often an end of such a call from which nothing comes is asked whether it is there.
pub const EMERGENCY_ASKED_EVERY: Duration = Duration::from_secs(30);

// What signalling lets through. It is a little more than there are places, so that the exchange can
// choose who gets one.

/// Legs of phones that call. For a device, twice.
pub const EMERGENCY_LEGS_PER_DEVICE: usize = 3;
pub const LEGS_PER_STRANGER: usize = 2;
/// Of all strangers.
pub const STRANGER_LEGS: usize = 6;
/// See `STRANGER_CALLS_WITHOUT_LIST`.
pub const STRANGER_LEGS_WITHOUT_LIST: usize = 22;
/// New calls: for a device, twice, and for all strangers.
pub const EMERGENCY_DIALS_PER_SECOND: usize = 20;
pub const DIALS_PER_SECOND_OF_STRANGER: usize = 2;
/// A stranger who has had one within `STRANGER_IS_NEW_AFTER` gets another one only while fewer than
/// this many of all strangers were taken in that second. The others have all 20.
pub const DIALS_PER_SECOND_OF_KNOWN_STRANGERS: usize = EMERGENCY_DIALS_PER_SECOND / 2;
pub const STRANGER_IS_NEW_AFTER: Duration = Duration::from_secs(30);
/// How many strangers are counted one by one, on local networks and over TLS each. The exchange and
/// signalling both have such a table. If it is full, whoever has a place keeps it, a new one counts
/// only together with all others, and nobody loses a call. Estimated, not measured: about 0.7 KB
/// for each in the exchange, and 0.5 in signalling. That is 2.5 MB when all these tables are full. If
/// all strangers and all devices have hung up on a call within a minute, `Redials` in the exchange
/// takes up to 2 MB more.
pub const STRANGERS_COUNTED: usize = DEVICES;
/// How often the exchange hears of calls that could not be taken: for a device, twice, for each
/// stranger with a place in the table, and once for all strangers together.
pub const IN_VAIN_EVERY: Duration = Duration::from_secs(1);
/// How often the log has a line about calls that could not be taken or read.
pub const EMERGENCY_LOG_EVERY: Duration = MINUTE;
/// How many addresses on local networks a line can name, all its networks together. If there are
/// more, they are most likely an office. This is only about calls for help without a sign-in.
pub const LOCAL_ADDRESSES_PER_TRUNK: usize = 4;

// Which line gets such a call, and when.

/// The first answer wins.
pub const LINES_AT_ONCE: usize = 2;
/// After this long without a reply of any kind, the next line begins as well. Not measured, a
/// provider decides.
pub const NEXT_LINE_WITHOUT_REPLY: Duration = Duration::from_secs(2);
/// The same after a reply, as long as nothing rings. Not measured, a provider decides.
pub const NEXT_LINE_WITHOUT_RINGING: Duration = Duration::from_secs(5);
/// After this long without ringing, the lines of other offices are tried too. Not measured, a
/// provider decides.
pub const OTHER_OFFICES_AFTER: Duration = Duration::from_secs(10);
/// A line that has rung for this long goes on, and the next one begins as well. Not measured, the
/// emergency service decides.
pub const NEXT_LINE_WHILE_RINGING: Duration = Duration::from_secs(30);
/// A line that has replied and has not rung this long after its first reply gets no more time, also
/// if no other one needs the place. Its provider may first wait for 32 seconds for a way that is
/// dead. Not measured, a provider decides.
pub const GIVE_UP_WITHOUT_RINGING: Duration = Duration::from_secs(40);
/// These replies count as ringing, because the service can begin with a recording. Not measured, a
/// provider decides.
/// Not read.
pub const RINGING_CODES: RangeInclusive<u16> = 101..=199;
/// As long as nothing has come back, the call is sent again at least this often. So a line gets it
/// soon after it is back. Not measured, a provider decides whether it minds.
/// Not read.
pub const EMERGENCY_REPEATED_EVERY: Duration = Duration::from_secs(4);

// Room for such a call on a line that is full: the newest ordinary call there ends.

/// How often the line is tried then, and how far apart. Not measured, a provider decides how soon a
/// call counts as over.
pub const ROOM_TRIES: usize = 3;
pub const ROOM_TRIES_APART: Duration = Duration::from_millis(500);
/// If one of our calls has ended there within this time, the provider may still count it. So a line
/// that refuses then is tried as often as that, and nobody's call ends. Not measured, a provider
/// decides.
pub const ROOM_AFTER_LAST_CALL: Duration = Duration::from_secs(2);
/// If a line refuses although it has room by our count, room is made all the same, but only once in
/// this time for each line, and on this many lines for each call.
pub const ROOM_GUESSED_EVERY: Duration = Duration::from_secs(10 * 60);
pub const ROOM_GUESSES_PER_CALL: usize = 2;
/// These replies are about the number or about our message, so room would not help. Nor would it
/// after a `REDIRECTION`. Not measured, a provider decides.
pub const NOT_ABOUT_ROOM: [u16; 14] = [
    400, 401, 404, 407, 415, 420, 421, 482, 483, 484, 488, 505, 604, 606,
];
pub const REDIRECTION: RangeInclusive<u16> = 300..=399;
/// How often all strangers can end an ordinary call.
pub const STRANGER_DISPLACES_EVERY: Duration = MINUTE;
/// Until this long after the end of such a call, ordinary calls do not get the place back.
pub const ROOM_KEPT: Duration = Duration::from_secs(10 * 60);

// The sentence that says to use another phone.

/// It comes after this long without ringing, or before if no line is left. For the same time after
/// the first reply of its line, and until that line refuses, an attempt is protected. Not measured,
/// a provider decides.
pub const SENTENCE_AFTER: Duration = Duration::from_secs(15);
/// Some phones send no sound before their call is answered, and a service can begin to talk before
/// it answers. If a desk phone has sent none for this long after it was told to listen, it gets an
/// answer from us. Estimated, not measured.
pub const ANSWER_SILENT_PHONE_AFTER: Duration = Duration::from_secs(1);
/// If it is not ready by then, the phone gets 503.
pub const SENTENCE_READY_WITHIN: Duration = Duration::from_millis(200);
/// In front of the first word, because a phone needs a moment until it plays anything. Not
/// measured, the phone decides.
pub const SILENCE_BEFORE_SENTENCE: Duration = Duration::from_millis(500);
/// The recording is never longer, without the silence in front of it. Clear speech for people who
/// are hard of hearing is about 100 words a minute. The 10.5 and the 21 seconds in
/// `docs/ARCHITECTURE.md` follow from this. Estimated, not measured.
pub const SENTENCE_LENGTH: Duration = Duration::from_secs(8);
/// Between two readings. Estimated, not measured.
pub const SENTENCE_PAUSE: Duration = Duration::from_secs(2);
/// This long after it is `Ready`, somebody has heard it whole: the silence, the recording and the
/// pause. Estimated, not measured.
pub const SENTENCE_HEARD_AFTER: Duration = SILENCE_BEFORE_SENTENCE
    .saturating_add(SENTENCE_LENGTH)
    .saturating_add(SENTENCE_PAUSE);
/// For this long within `SENTENCE_PROTECTED_WITHIN`, all calls of a stranger together keep their
/// places at a limit for all while they hear it, and one that begins before that is over is heard
/// whole. The same for a device, twice. It runs from the moment when the engine asks for the
/// sentence, not from `Ready`, until the sentence stops. Two at once use it up twice as fast.
/// Estimated, not measured.
pub const SENTENCE_PROTECTED: Duration = SENTENCE_HEARD_AFTER.saturating_mul(2);
/// From the first such call on. When that is over, it begins again with the next one. Estimated,
/// not measured.
pub const SENTENCE_PROTECTED_WITHIN: Duration = Duration::from_secs(10 * 60);
/// While it is heard, all lines are tried again: how often, and how far apart. A round in which no
/// line can be tried does not count.
pub const MORE_ROUNDS: usize = 6;
pub const MORE_ROUNDS_EVERY: Duration = Duration::from_secs(10);
/// It ends this long after the last attempt has ended, or after its beginning if there was no
/// attempt. It never ends a line that rings.
pub const SENTENCE_TIME: Duration = Duration::from_secs(2 * 60);

// What is written down about such calls. For that, the exchange keeps up to 4 KB of each device, so
// 4 MB if all of them have called from two places and on every line. Estimated, not measured.

/// How many calls within `RECORD_WITHIN` are written whole: of a device, of an address from which
/// strangers call, and of all strangers. One call can have several entries.
pub const RECORD_WHOLE_OF_DEVICE: usize = 20;
/// So few that a handful of addresses does not use up what all strangers have together.
pub const RECORD_WHOLE_OF_ADDRESS: usize = 5;
pub const RECORD_WHOLE_OF_STRANGERS: usize = 50;
pub const RECORD_WITHIN: Duration = Duration::from_secs(10 * 60);
/// After those, there is one in this time, and it says how many there were in between.
pub const RECORD_THEN_EVERY: Duration = MINUTE;
/// After this many entries within `RECORD_WITHIN`, all others only count.
pub const RECORD_MOST: usize = 60;
/// After this many entries within `RECORD_DAY`, there is one in `RECORD_SELDOM`.
pub const RECORD_A_DAY: usize = 200;
pub const RECORD_DAY: Duration = DAY;
pub const RECORD_SELDOM: Duration = Duration::from_secs(10 * 60);
/// By then an entry is on the disk.
/// Not read.
pub const EMERGENCY_SAVED_WITHIN: Duration = Duration::from_secs(1);

// Whoever dials again.

/// After this many calls within `HUNG_UP_WITHIN` that a line has got, and that the caller has ended
/// before an answer, the next one waits for `HUNG_UP_WAIT`.
pub const HUNG_UP: usize = 6;
/// The same for all strangers.
pub const HUNG_UP_OF_STRANGERS: usize = 20;
/// After this many calls of one caller within `HUNG_UP_WITHIN`, whatever became of them, the next
/// one waits as well. No person dials that often.
pub const CALLS_WITHOUT_A_WAIT: usize = 20;
pub const HUNG_UP_WITHIN: Duration = MINUTE;
pub const HUNG_UP_WAIT: Duration = Duration::from_secs(2);
/// If a line has rung for `NEXT_LINE_WHILE_RINGING` without an answer and the same phone dials
/// again within this time, another line comes first.
/// Not read.
pub const OTHER_LINE_WITHIN: Duration = Duration::from_secs(5 * 60);
/// For this long after an attempt that a line has got, the service may be calling back.
pub const CALL_BACK_WITHIN: Duration = DAY;
/// For this long, so many of those calls at once on a line give way to a call for help only after
/// all others.
pub const CALL_BACK_FIRST: Duration = Duration::from_secs(60 * 60);
pub const CALL_BACKS_FIRST: usize = 2;
/// So many of them at once come in although memory is short, on all lines together.
pub const CALL_BACKS_LET_THROUGH: usize = 4;
/// How long everybody rings who can take such a call.
pub const CALL_BACK_RINGS: Duration = Duration::from_secs(2 * 60);
/// What is kept of the attempts of strangers for that, on local networks and over TLS each: the
/// newest one on each line. A line that leaves the site gives its place back. Estimated, not
/// measured.
/// Not read.
pub const STRANGER_LINES_KEPT: usize = TRUNKS;
/// The same of devices that are signed in, for each line: the last ones that dialled there, each
/// of them once. A line or a device that leaves the site gives its place back. Estimated, not
/// measured.
pub const DEVICES_KEPT_PER_LINE: usize = PHONES_PER_CALL;

// Calls to the outside.

pub const OUTSIDE_CALLS_PER_DEVICE: usize = 2;
/// Beside those, so many calls can go on that a phone has transferred and that somebody in the
/// office pays for. Without an end, a phone in the wrong hands could open one after the other.
pub const OUTSIDE_TRANSFERS_PER_DEVICE: usize = 4;
/// Without a reply of any kind for this long, a line counts as given up. Not measured, a provider
/// decides.
pub const GIVE_UP_LINE: Duration = Duration::from_secs(4);
/// Never for a call to emergency services, or for one that has been transferred to them.
pub const OUTSIDE_RINGS: Duration = Duration::from_secs(2 * 60);
/// If no phone in the office has sent any reply for this long, a number outside is called as well,
/// if the site has one for that.
pub const NO_PHONE_REPLIES: Duration = Duration::from_secs(4);
/// What an answered call counts at least, however short it is. A call to a 13 number costs the same
/// after a second.
pub const LEAST_MINUTES: u32 = 2;
/// Whoever has used up their minutes can call again when the first of them are older than this.
pub const MINUTES_COUNT_FOR: Duration = DAY;
/// Minutes that begin within this time are kept as one number, and are forgotten together.
/// Estimated, not measured.
pub const MINUTES_TOGETHER: Duration = Duration::from_secs(15 * 60);
/// Somebody is told when so many percent of the minutes of a day are used up.
pub const SPENT_STEPS: [u8; 3] = [80, 100, SPENT_FAR_TOO_MUCH];
/// From here on, calls to other countries end.
pub const SPENT_FAR_TOO_MUCH: u8 = 120;
/// How many lines a call to the outside tries. With `GIVE_UP_LINE` for each, whoever has dialled
/// knows after 12 seconds that none of them takes it.
pub const LINES_PER_CALL: usize = 3;
/// Of a call that we begin on a line. A larger one would arrive in pieces, and some networks lose
/// those. A call to emergency services goes out all the same, and nothing holds our later requests
/// in a call to this. Not measured, the network decides.
pub const OWN_REQUEST_BYTES: usize = 1300;
/// What is kept free in it for its signature: the name of the caller goes first.
pub const SIGNATURE_BYTES: usize = 300;
/// What is known of where the server of a line is. Estimated, not measured: a provider with more
/// machines than this names a few of them at a time.
pub const ADDRESSES_PER_LINE: usize = 8;
/// In the networks of the line, and as many outside of them. So a wrong answer leaves room for
/// those from before.
pub const ADDRESSES_FROM_ONE_ANSWER: usize = 4;
/// Of one in the networks of its line that no answer names any more and from which nothing comes.
pub const ADDRESS_KEPT: Duration = DAY.saturating_mul(7);
/// For how many seconds a line asks to be signed in. A provider that wants more says so.
pub const LINE_SIGNS_IN_FOR: u32 = 120;
/// Of what the provider wants. More would mean that nobody notices for hours that a line is gone.
pub const LINE_SIGNS_IN_AT_MOST: u32 = 60 * 60;
/// A line signs in again after half of the time that it was given, but in this range.
pub const LINE_SIGNS_IN_AGAIN: RangeInclusive<Duration> =
    Duration::from_secs(20)..=Duration::from_secs(5 * 60);
/// Between two small packets that keep the way back to us open. Not measured: a router in an office
/// can forget it after 30 seconds.
pub const LINE_KEPT_OPEN_EVERY: Duration = Duration::from_secs(20);
/// Without a reply for this long, an address counts as silent and the next one has its turn. Not
/// measured, and nor are the next four. A provider decides.
pub const LINE_REPLIES_WITHIN: Duration = Duration::from_secs(8);
/// Between two questions to a line that does not sign in.
pub const LINE_ASKED_EVERY: Duration = Duration::from_secs(30);
/// After each time that no address of a line has replied, or that it had no time for us. The last
/// one goes on.
pub const LINE_WAITS_WHILE_SILENT: [Duration; 5] = seconds([5, 10, 20, 40, 60]);
/// After each no. Some providers shut out an address after a few wrong passwords, and with it the
/// calls for help.
pub const LINE_WAITS_AFTER_A_NO: [Duration; 5] = seconds([60, 120, 240, 480, 600]);
/// Of what a provider asks for that has no time for us.
pub const LINE_WAITS_AT_MOST: Duration = Duration::from_secs(10 * 60);
/// On the port of a line, to whatever belongs to no call there and begins none.
pub const LINE_REPLIES_PER_SECOND: usize = 100;
/// How many calls can begin within a second on one line. An office does not have so many, and a
/// provider sends a call again that gets no reply.
pub const LINE_CALLS_PER_SECOND: usize = 10;
/// The longest ordinary call to the outside in a build for trials, which can call one number.
/// Not read.
pub const TRIAL_CALL: Duration = Duration::from_secs(10 * 60);
/// Of a number that is sent to a trunk. A `+` in front is not counted.
/// Not read.
pub const SENT_DIGITS: usize = 20;

// Sound.

pub const SOUND_PACKET_BYTES: usize = 1500;
pub const SOUND_PACKETS_PER_SECOND: usize = 150;
/// How often our check goes again to an address of an app that has not answered it yet.
pub const CHECKS_AGAIN: u8 = 6;
/// Our checks in one second to all addresses of one call that have not answered yet, however many
/// of them ask.
pub const UNPROVEN_CHECKS_PER_SECOND: u8 = 5;
pub const APP_ADDRESSES_PER_LEG: usize = 20;
/// An address of an app that has been silent for so long gets nothing any more, or our sound could
/// go on to somebody who has the address by then (RFC 7675).
pub const APP_ADDRESS_GOOD_FOR: Duration = Duration::from_secs(30);

// The sound check.

/// The tone that a phone hears when it has dialled the sound check is as long as this, and begins
/// again and again.
pub const SOUND_CHECK_LENGTH: Duration = Duration::from_secs(2);
/// So long the tone goes on once the phone has our answer. A page that has no sound by then says
/// that its network lets none through. It is as long as a page waits for the sound of any call: a
/// network that loses a third of all packets can take seconds to agree on the keys.
pub const SOUND_CHECK_WITHIN: Duration = Duration::from_secs(10);

// Voicemail.

pub const LONGEST_MESSAGE: Duration = Duration::from_secs(3 * 60);
/// Whoever says less has hung up at the tone, and nobody wants to hear that.
pub const SHORTEST_MESSAGE: Duration = Duration::from_secs(2);
/// So long a caller waits to hear whether there is room for a message. Then the call ends as if
/// nobody took any. Not measured, the disk decides.
pub const MESSAGES_REPLY_WITHIN: Duration = Duration::from_secs(2);
pub const NEW_MESSAGES: usize = 50;
pub const HEARD_MESSAGES: usize = 50;
/// All callers without a number count as one caller of each mailbox.
pub const MESSAGES_PER_CALLER: usize = 10;
pub const MESSAGES_PER_CALLER_WITHIN: Duration = HOUR;
/// One caller can fill one part in this many of a mailbox.
pub const MAILBOX_SHARE_OF_CALLER: usize = 2;
/// The space for all messages is set as so many of this, for the engine and for the server. A
/// setting that is not among those allowed counts as not made, for both.
pub const VOICEMAIL_UNIT: u64 = 1_000_000;
pub const VOICEMAIL_UNITS: RangeInclusive<u32> = 10..=1_000_000_000;
/// Without a setting.
pub const VOICEMAIL_BYTES: u64 = 2000 * VOICEMAIL_UNIT;
/// A mailbox below this takes messages even when `VOICEMAIL_BYTES` are used up.
pub const SMALL_MAILBOX_BYTES: u64 = 20 * 1024 * 1024;
pub const DISK_FREE_BYTES: u64 = 1024 * 1024 * 1024;
pub const RECORDINGS_PER_MAILBOX: usize = 2;
pub const RECORDINGS_PER_CALLER: usize = 2;
pub const RECORDINGS: usize = 20;

// The site.

pub const EXTENSIONS: usize = 500;
pub const DEVICES: usize = 1000;
pub const DEVICES_PER_EXTENSION: usize = 10;
/// How many phones the exchange knows as signed in. Twice, for those of the old site and of the new
/// one, which may still be on its way.
pub const PHONES_SIGNED_IN: usize = 2 * DEVICES;
/// A desk phone's home can move after so long without a sign-in from there. Only the time counts in
/// which we run.
pub const HOME_MISSING: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// It moves to the first address where the phone stays for so long.
pub const HOME_STAYS: Duration = Duration::from_secs(60 * 60);
/// Of what a phone says about itself.
pub const MODEL_CHARACTERS: usize = 60;
/// Two for each office.
pub const TRUNKS: usize = 20;
pub const NETWORKS_PER_TRUNK: usize = 50;
/// The shortest prefix that a provider's network can have. A typing mistake such as `/0` would let
/// everyone in.
pub const TRUNK_NETWORK_BITS: u8 = 8;
/// The largest network that desk phones can be on. A larger one has strangers in it, and is most
/// likely a typing mistake.
pub const LOCAL_NETWORK_BITS: u8 = 8;
/// Every call through a trunk needs a second leg for the phone.
pub const CALLS_PER_TRUNK: u16 = 100;
/// A line that carries fewer gets a warning.
pub const CALLS_PER_TRUNK_WITHOUT_WARNING: u16 = 3;
pub const OFFICES: usize = 10;
pub const NETWORKS_PER_OFFICE: usize = 50;
/// Of the public network.
pub const NUMBERS: usize = 500;
pub const GROUPS: usize = 50;
pub const MEMBERS_PER_GROUP: usize = 32;
/// How long an extension, a group or a number outside rings.
pub const RING_SECONDS: RangeInclusive<u8> = 5..=120;
pub const SCHEDULES: usize = 50;
/// Three for each day of a week.
pub const OPENINGS_PER_WEEK: usize = 21;
pub const OPENINGS_PER_DAY: usize = 3;
pub const SPECIAL_DAYS: usize = 50;
/// How many steps a call can go, from a number through hours and groups to a phone or an
/// announcement.
pub const TARGET_STEPS: usize = 5;
/// Of pages that can open a connection.
pub const ORIGINS: usize = 10;
/// Of a site. After the highest number there is, no change could get to the engine any more.
pub const LAST_REVISION: u64 = 1 << 53;

// The connection between the engine and the server.

/// The largest site takes 2.4 MB: 1.0 for 500 numbers that each go five steps, 0.8 for 500 extensions
/// with 1,000 devices, 0.4 for 50 schedules, and 0.2 for groups, trunks and all the rest.
pub const APPLY_BYTES: usize = 3 * MB;
pub const MESSAGE_BYTES: usize = 256 * KB;
pub const ALIVE_EVERY: Duration = Duration::from_secs(2);
pub const SILENT_AFTER: Duration = Duration::from_secs(5);
/// If the part of the engine that speaks with the server fails, it begins again: after the first of
/// these times, and after a longer one each time that it fails again, up to the last.
/// Not read.
pub const LINK_AGAIN_AFTER: RangeInclusive<Duration> = Duration::from_secs(1)..=MINUTE;
/// If it fails this often within `LINK_FAILURES_WITHIN` with a new site, that site is set aside.
/// Not read.
pub const LINK_FAILURES: usize = 3;
/// Not read.
pub const LINK_FAILURES_WITHIN: Duration = Duration::from_secs(10 * 60);
/// How many broken rows the engine names when it refuses a site.
pub const BROKEN_ROWS_TOLD: usize = 100;
/// How many senders the status names that were dropped.
pub const DROPPED_SENDERS_TOLD: usize = 10;
/// Of how many phones the status names a second place where they sign in.
pub const SECOND_PLACES_TOLD: usize = 20;
/// A phone has a second place if it comes back twice within this time to an address that it had
/// left, with the `Call-ID` that it had there. The status names it for as long after the last time.
pub const SECOND_PLACE_WITHIN: Duration = DAY;
/// How many addresses and how many numbers the status names for each line that are not in the site.
pub const STRANGE_THINGS_TOLD: usize = 10;
/// Of what the engine says about a sign-in at a provider that does not work. With more, the longest
/// status would not fit into a message.
pub const WHY_FAILED_CHARACTERS: usize = 60;
/// The server leaves out what is more than that, and says nothing about it. Each program has the
/// number that it was built with, so the server gets a larger one before an engine needs it.
pub const WARNINGS_TOLD: usize = 32;

// The machine.

/// Of each store.
pub const JOURNAL_ENTRIES: usize = 10_000;
/// No entry is longer, not even one that names as many extensions as can ring. `link` tests that,
/// and with it the engine tests that three full stores fit into memory.
pub const JOURNAL_ENTRY_BYTES: usize = 1_400;
pub const MEMORY_BYTES: usize = 512 * MB;

/// Between two threads, one queue for each lane. Every phone can sign in at once after a power cut.
pub const QUEUE_MESSAGES: usize = 2048;
pub const EMERGENCY_QUEUE_MESSAGES: usize = 512;

// Orders for certificates.

/// Of `state.json`.
pub const CERTIFICATE_STATE_BYTES: usize = 4 * KB;
/// After the first orders that bring no certificate.
pub const CERTIFICATE_PAUSES: [Duration; 3] = [
    MINUTE,
    Duration::from_secs(10 * 60),
    Duration::from_secs(100 * 60),
];
/// And after each one from then on.
pub const CERTIFICATE_PAUSE: Duration = DAY;

pub const PHONE_PORT: u16 = 5060;
/// Each trunk has one of its own as long as it exists.
pub const TRUNK_PORTS: RangeInclusive<u16> = 5062..=5081;
/// Two for each leg.
pub const SOUND_PORTS: RangeInclusive<u16> = 10000..=10519;
pub const APP_SOUND_PORT: u16 = 3478;

pub const SERVER_USER: u32 = 10001;
pub const ENGINE_USER: u32 = 10002;
pub const PROXY_USER: u32 = 10003;

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeMap,
        path::{Path, PathBuf},
    };

    use super::*;

    #[test]
    fn every_leg_has_two_ports() {
        assert_eq!(SOUND_PORTS.len(), 2 * (LEGS + EMERGENCY_LEGS));
        assert_eq!(SOUND_PORTS.start() % 2, 0);
    }

    /// 20 calls, each with the leg of a phone and as many lines as can be tried at once.
    #[test]
    fn every_call_for_help_has_its_legs() {
        assert_eq!(EMERGENCY_LEGS, EMERGENCY_CALLS * (1 + LINES_AT_ONCE));
    }

    #[test]
    fn signalling_lets_more_through_than_there_are_places() {
        for (legs, calls) in [
            (EMERGENCY_LEGS_PER_DEVICE, EMERGENCY_CALLS_PER_DEVICE),
            (LEGS_PER_STRANGER, CALLS_PER_STRANGER),
            (STRANGER_LEGS, STRANGER_CALLS),
            (STRANGER_LEGS_WITHOUT_LIST, STRANGER_CALLS_WITHOUT_LIST),
        ] {
            assert!(
                (1..=2).contains(&(legs - calls)),
                "{legs} legs, {calls} calls"
            );
        }
    }

    #[test]
    fn a_call_for_help_takes_one_step_after_the_other() {
        let steps = [
            SENTENCE_READY_WITHIN,
            NEXT_LINE_WITHOUT_REPLY,
            GIVE_UP_LINE,
            NEXT_LINE_WITHOUT_RINGING,
            OTHER_OFFICES_AFTER,
            SENTENCE_AFTER,
            NEXT_LINE_WHILE_RINGING,
            GIVE_UP_WITHOUT_RINGING,
        ];
        assert!(steps.is_sorted_by(|a, b| a < b), "{steps:?}");
        assert!(MORE_ROUNDS_EVERY * MORE_ROUNDS as u32 <= SENTENCE_TIME);
        assert!(SENTENCE_HEARD_AFTER * 2 < SENTENCE_TIME);
    }

    /// While a number outside rings, the phones go on.
    #[test]
    fn no_phone_stops_ringing_before_its_time() {
        let site_says = Duration::from_secs((*RING_SECONDS.end()).into());
        for rings in [site_says, OUTSIDE_RINGS, CALL_BACK_RINGS, COMES_BACK_RINGS] {
            assert!(RINGS_WITHIN + rings < PHONE_RINGS_AT_MOST, "{rings:?}");
        }
    }

    #[test]
    fn a_day_of_dialling_stays_a_short_record() {
        let steps = [
            RECORD_WHOLE_OF_ADDRESS,
            RECORD_WHOLE_OF_DEVICE,
            RECORD_WHOLE_OF_STRANGERS,
            RECORD_MOST,
            RECORD_A_DAY,
        ];
        assert!(steps.is_sorted_by(|a, b| a < b), "{steps:?}");
        let later = RECORD_DAY.as_secs() / RECORD_SELDOM.as_secs();
        assert!(RECORD_A_DAY as u64 + later <= 350);
        const { assert!(RECORD_WHOLE_OF_STRANGERS / RECORD_WHOLE_OF_ADDRESS >= 10) };
    }

    #[test]
    fn ports_do_not_meet() {
        assert_eq!(TRUNK_PORTS.len(), TRUNKS);
        assert!(PHONE_PORT < *TRUNK_PORTS.start());
        assert!(TRUNK_PORTS.end() < SOUND_PORTS.start());
        assert!(!SOUND_PORTS.contains(&APP_SOUND_PORT));
    }

    // A number that is typed twice is one day changed once. So `calls`, `sip` and `sound` take
    // theirs from here, and a test reads what they are made of. `steady` cannot, because it uses
    // nothing, so it has its own.

    /// What a protocol says, or what matters to nobody outside the file. Everything else belongs in
    /// this one.
    const OF_THEIR_OWN: [(&str, &[&str]); 4] = [
        (
            "calls",
            &[
                "CHECK_EVERY",
                "COMPLAIN_EVERY",
                "MINUTE",
                "PERCENT",
                "ROUND_TIME",
                "SILENT_FOR",
                "TRIES",
            ],
        ),
        (
            "sip",
            &[
                "APART",
                "AT_LEAST",
                "COMPLAIN_EVERY",
                "COUNT_STRANGERS_FOR",
                "EVERY",
                "GIVE_UP",
                "LONGEST",
                "LONGEST_CONTACT",
                "LONGEST_GAP",
                "LONGEST_REFER",
                "MOST_ACKS",
                "MOST_ADDRESSES",
                "MOST_ANSWERS",
                "MOST_ON_THE_WAY",
                "MOST_SIGNED",
                "MOST_STRANGERS",
                "NONCES",
                "OUR_CONTACTS",
                "REST",
                "RETRY_AFTER",
                "RINGING",
                "ROUND_TRIP",
                "SAY_EVERY",
                "SELDOM",
                "SHORT",
                "SIP_PORT",
                "SOON",
                "USERNAME",
                "USUAL_SECONDS",
                "WITHIN",
                "YOUNG",
            ],
        ),
        (
            "sound",
            &[
                "AWAY_FROM_TIME",
                "CATCH_UP",
                "CHECK_TONE",
                "CHORDS",
                "CLOCK",
                "COMPLAIN_EVERY",
                "DESCRIPTION",
                "EVERY",
                "FADE",
                "FIGURE",
                "GAP",
                "GOODBYE",
                "HEADER",
                "KNOWN_AFTER",
                "LATE",
                "LENGTHS",
                "LOUDEST",
                "LOUDNESS",
                "MISSING",
                "NOTES",
                "NUMBERS",
                "OVERTONES",
                "RECEIVER_REPORT",
                "RINGING_RHYTHM",
                "RINGING_TONE",
                "RINGS_FOR",
                "RISE",
                "SECONDS_BEFORE_1970",
                "SENDER_REPORT",
                "STEP",
                "SURE",
                "TONE",
                "TONE_LENGTH",
                "USUAL_LENGTH",
            ],
        ),
        ("steady", &["BYTES", "FOR_WARNINGS", "LONGEST"]),
    ];

    /// Each whole number, with what stands in front of it and behind it. One that is written in
    /// another base counts as large, but in `sound` those are masks.
    fn numbers<'a>(part: &str, code: &'a str) -> Vec<(&'a str, u64, &'a str)> {
        let mut found = Vec::new();
        let mut start = 0;
        for word in code.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
            let end = start + word.len();
            let digits = word.chars().take_while(|c| c.is_ascii_digit() || *c == '_');
            let digits: String = digits.filter(|c| *c != '_').collect();
            if word.starts_with(|c: char| c.is_ascii_digit()) {
                let number = match word.get(..2) {
                    Some("0x" | "0b" | "0o") if part != "sound" => u64::MAX,
                    _ => digits.parse().unwrap(),
                };
                found.push((code[..start].trim_end(), number, code[end..].trim_start()));
            }
            start = end + 1;
        }
        found
    }

    /// Whether a number behind this is what a reason for an end is worth. Behind every other arm it
    /// can be the limit of a kind of caller.
    fn is_rank(before: &str) -> bool {
        let is_reason = |name: &str| name.chars().all(char::is_alphanumeric);
        before.strip_suffix("=>").is_some_and(|arm| {
            // An arm that takes several lines ends with one that begins with a bar.
            let arm = arm.strip_prefix('|').unwrap_or(arm);
            arm.split('|')
                .all(|one| one.trim().strip_prefix("Cause::").is_some_and(is_reason))
        })
    }

    /// Whether this number is a time, or something is compared with it, so that it is a limit.
    fn is_limit(part: &str, (before, number, after): (&str, u64, &str)) -> bool {
        let factor = after.strip_prefix('*').filter(|_| part != "calls");
        let is_factor =
            factor.is_some_and(|rest| !rest.trim_start().starts_with(|c: char| c.is_ascii_digit()));
        let in_front = before.rsplit_once("Duration::");
        if in_front.is_some_and(|(_, unit)| unit.ends_with('(') && !unit.contains(')')) {
            return !is_factor;
        }
        // None, one, both, the largest byte, and in a protocol the codes of its replies.
        let compared = before.trim_end_matches(['<', '>', '=']).trim_end();
        let is_code = part == "sip" && (100..700).contains(&number) && compared.ends_with("code");
        if number < 2 || number == u64::from(u8::MAX) || is_code {
            return false;
        }
        if part == "calls" {
            return !(is_rank(before) && after == ",");
        }
        // In signalling, a number behind an arm, at the beginning of a block or behind `=` is a
        // code, or it can be the limit of a kind of caller.
        let is_compared_only = before.ends_with("==") || before.ends_with("!=");
        let is_given = before.contains("=>")
            || before.ends_with('{')
            || (before.ends_with('=') && !is_compared_only);
        if part == "sip" && is_given && !(100..700).contains(&number) {
            return true;
        }
        let limits = [
            "<",
            ">",
            "<=",
            ">=",
            "min(",
            "max(",
            "clamp(",
            "take(",
            "truncate(",
            "saturating_sub(",
        ];
        let others = ["<<", ">>", "=>", "->", "::<"];
        let ends = |list: &[&str]| list.iter().any(|end| before.ends_with(end));
        let is_shifted = after.starts_with("<<") || after.starts_with(">>");
        let is_compared = after.starts_with(['<', '>']) && !is_shifted && !before.ends_with("::<");
        (ends(&limits) && !ends(&others)) || is_compared
    }

    /// The limits that this file types itself: the name, if it is a constant, and the line.
    fn typed(part: &str, text: &str) -> Vec<(Option<String>, usize, String)> {
        let mut found = Vec::new();
        let mut name = None;
        let text = text.split("\nmod tests {").next().unwrap();
        for (line, code) in text.lines().enumerate() {
            let what = code.trim().to_owned();
            // Without what is in quotes, and without comments.
            let code = code.split('"').step_by(2).collect::<Vec<_>>().join(" ");
            let code = code.split("//").next().unwrap();
            let code: String = code.chars().filter(char::is_ascii).collect();
            let mut code = code.trim();
            let item = match code.split_once(' ') {
                Some(("pub" | "pub(crate)" | "pub(super)", item)) => item,
                _ => code,
            };
            let item = item
                .strip_prefix("const ")
                .or_else(|| item.strip_prefix("static "));
            if let Some((its_name, rest)) = item.and_then(|item| item.split_once(':'))
                && its_name.chars().all(|c| !c.is_ascii_lowercase())
            {
                name = Some(its_name.to_owned());
                code = rest.split_once('=').map_or("", |(_, value)| value);
            }
            let is_bare = match &name {
                Some(_) => numbers(part, code)
                    .iter()
                    .any(|number| number.1 > 1 || is_limit(part, *number)),
                None => numbers(part, code)
                    .iter()
                    .any(|number| is_limit(part, *number)),
            };
            if is_bare {
                found.push((name.clone(), line + 1, what));
            }
            if code.ends_with(';') {
                name = None;
            }
        }
        found
    }

    /// All files below this folder, without those that are only for tests.
    fn files(folder: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            match path.file_stem().and_then(|name| name.to_str()) {
                Some("tests") => {}
                _ if path.is_dir() => files(&path, found),
                _ => found.push(path),
            }
        }
    }

    /// A reminder and not a wall. Some things it does not notice. In `sip`: a number from 100 to
    /// 699 behind an arm, `{` or `=`, because that can be a code. In `sound`: any number behind
    /// those, and other bases, because those are masks. In both: what is compared with `==`,
    /// ranges, sizes of arrays, and what a function is given. In `calls`: a number behind
    /// `Cause::X =>`. Anywhere: 0 and 1 unless it is a time, 255 unless it is a time or a
    /// constant, and what is only for tests.
    #[test]
    fn nobody_types_a_limit_twice() {
        let mut bare = Vec::new();
        for (part, own) in OF_THEIR_OWN {
            let folder = format!("{}/../{part}/src", env!("CARGO_MANIFEST_DIR"));
            let (mut paths, mut known) = (Vec::new(), BTreeMap::new());
            files(Path::new(&folder), &mut paths);
            assert!(paths.len() > 2, "{part}: {paths:?}");
            for path in paths {
                let text = std::fs::read_to_string(&path).unwrap();
                for (name, line, code) in typed(part, &text) {
                    // A name is good for one file.
                    let is_known = name
                        .filter(|name| own.contains(&name.as_str()))
                        .is_some_and(|name| *known.entry(name).or_insert(path.clone()) == path);
                    if !is_known {
                        bare.push(format!("{}:{line}: {code}", path.display()));
                    }
                }
            }
            let gone = own.iter().filter(|name| !known.contains_key(**name));
            let gone: Vec<_> = gone.collect();
            assert!(
                gone.is_empty(),
                "{part} has none of these any more: {gone:?}"
            );
        }
        assert!(
            bare.is_empty(),
            "belongs in limits.rs:\n{}",
            bare.join("\n")
        );
    }

    #[test]
    fn a_limit_is_noticed_and_other_numbers_are_not() {
        for (part, code) in [
            ("calls", "let wait = Duration::from_secs(2);"),
            ("calls", "const WAIT: Duration = Duration::from_millis(1);"),
            ("calls", "pub(crate) const MOST: usize = 3;"),
            ("calls", "const CODES: [u16; 2] = [\n    404,\n];"),
            ("calls", "if lines.len() < 2 {"),
            ("calls", "let left = free.saturating_sub(40);"),
            ("calls", "let left = 40;"),
            ("calls", "if self.places.len() < 2 * limits::DEVICES {"),
            ("calls", "let wait = Duration::from_secs(40 * minutes);"),
            ("calls", "let left = 0x28;"),
            ("calls", "Caller::Stranger => 4,"),
            ("calls", "Cause::Busy if is_stranger => 4,"),
            ("calls", "Cause::Busy | Caller::Stranger => 4,"),
            ("calls", "| Caller::Stranger => 4,"),
            ("calls", "_ => 4,"),
            ("calls", "Cause::Busy => 4 * limits::LEGS,"),
            ("sip", "if now > began + Duration::from_secs(5 * 60) {"),
            ("sip", "legs.iter().take(6)"),
            ("sip", "let is_full = 22 <= count;"),
            ("sip", "if legs.len() >= 200 {"),
            ("sip", "if legs.len() > 0b101000 {"),
            ("sip", "let left = free.saturating_sub(40);"),
            ("sip", "let count = count.clamp(5, limits::LEGS);"),
            ("sip", "let wait = Duration::new(2, 0);"),
            ("sip", "static MOST: usize = 40;"),
            ("sip", "pub(super) const MOST: usize = 40;"),
            ("sip", "Caller::Stranger => 2,"),
            ("sip", "Caller::Stranger => 2 * limits::LEGS,"),
            ("sip", "_ => 1000,"),
            ("sip", "true => (Lane::Emergency, 3),"),
            ("sip", "Caller::Stranger => Some(2),"),
            ("sip", "let most = if is_stranger { 2 } else { 3 };"),
            ("sip", "let most = 40;"),
            ("sound", "count.min(3)"),
        ] {
            assert_eq!(typed(part, code).len(), 1, "{part}: {code}");
        }
        for (part, code) in [
            ("calls", "const MOST: usize = limits::LEGS;"),
            (
                "calls",
                "const NAME: [Self; 3] = [Self::A, Self::B, Self::C];",
            ),
            ("calls", "Cause::Busy => 4,"),
            ("calls", "Cause::Broken | Cause::HungUp => 2,"),
            ("calls", "| Cause::TooLong => 2,"),
            ("calls", "if legs.len() > 1 { // more than 40"),
            ("sip", "if response.code < 200 {"),
            ("sip", "| Cause::TooLong => 480,"),
            ("sip", "Method::Bye => self.reply(481, path, request),"),
            ("sip", "if code.len() == 3 {"),
            ("sip", "Duration::from_millis(10 * hundredths)"),
            ("sip", "let mut key = [0; 64];"),
            ("sip", "debug!(\"more than 40\");"),
            ("sound", "report.split_first_chunk::<14>()?"),
            ("sound", "(lost << 24) | (more >> 8)"),
            ("sound", "lately.min(255) as u8"),
            ("sound", "heard.lost.min(0x7f_ffff) as u32"),
        ] {
            assert!(typed(part, code).is_empty(), "{part}: {code}");
        }
    }
}
