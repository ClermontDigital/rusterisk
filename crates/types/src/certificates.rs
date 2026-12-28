//! How the orders of the certificate program go. It keeps this in `state.json`, so that a restart
//! uses up nothing: an authority gives out only a few certificates a week for the same name. The
//! server reads the same file, for the status and for its mails.

use std::time::Duration;

use jiff::Timestamp;
use serde::{Deserialize, Deserializer, Serialize, de};
use thiserror::Error;

use crate::limits::{CERTIFICATE_PAUSE, CERTIFICATE_PAUSES};

/// The whole file, as JSON, at most `limits::CERTIFICATE_STATE_BYTES`.
///
/// Whoever reads it passes over names that it does not know, and one that is missing has nothing to
/// say. Without the file nobody knows anything, and that is no problem: a person can bring the
/// certificates as well.
///
/// If it cannot be read, or its form has another number, nobody knows anything either. Then the
/// certificate program begins anew, and the server says so in its log.
///
/// The server reads it as another user. So neither a secret nor the address of the account may ever
/// get into it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CertificateOrders {
    form: Form,
    /// The certificate for desk phones.
    pub phones: CertificateOrder,
    /// The one for pages.
    pub web: CertificateOrder,
}

/// Goes up only if a name that is there already says something else than before. A new name needs no
/// new number, because others pass over it.
const FORM: u32 = 1;

/// The number of the form. It is checked with every reading, so nobody can forget it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
struct Form;

#[derive(Debug, Error)]
#[error("the form has the number {0}, and this release knows only {known}", known = FORM)]
struct AnotherForm(u32);

impl TryFrom<u32> for Form {
    type Error = AnotherForm;

    fn try_from(number: u32) -> Result<Self, AnotherForm> {
        if number == FORM {
            Ok(Self)
        } else {
            Err(AnotherForm(number))
        }
    }
}

impl From<Form> for u32 {
    fn from(_: Form) -> Self {
        FORM
    }
}

/// Where the program is with one certificate. All of it is about the last name that there was an
/// order for, and says nothing about another one. Otherwise whoever corrects a name in the settings
/// would wait for up to a day.
///
/// The times come from a clock that may have been wrong. So nobody reckons with them but the
/// methods here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CertificateOrder {
    /// Only to be compared, so that nothing from this file gets into a page or a mail as text.
    name: Option<Box<str>>,
    /// How many orders in a row have brought nothing, with the one that is on its way.
    tries: u32,
    /// When the first of them was made.
    #[serde(deserialize_with = "time")]
    trying_since: Option<Timestamp>,
    /// Not before this comes another one.
    #[serde(deserialize_with = "time")]
    next_at: Option<Timestamp>,
    /// When the last chain came that desk phones would refuse. It was not put into use.
    #[serde(deserialize_with = "time")]
    chain_refused: Option<Timestamp>,
}

/// The year of the earliest time that there is, as it is written.
const EARLIEST_YEAR: &str = "-009999";

/// A time as the file has it. In the earliest year, only the earliest time itself is taken, as a
/// clock that is that wrong would have us write it. A moment before it is no time that can be
/// kept, and `jiff` 0.2 notices that only in a build with checks, which then stops.
fn time<'de, D: Deserializer<'de>>(from: D) -> Result<Option<Timestamp>, D::Error> {
    let Some(text) = Option::<String>::deserialize(from)? else {
        return Ok(None);
    };
    if text.starts_with(EARLIEST_YEAR) && text != Timestamp::MIN.to_string() {
        return Err(de::Error::custom("a time in the earliest year"));
    }
    text.parse().map(Some).map_err(de::Error::custom)
}

impl CertificateOrder {
    /// Counts an order. Whoever makes one saves this first, and makes none if that fails. So one
    /// that is cut off counts as well.
    ///
    /// `name` is the one in the settings, here and below. It has passed the check with which the
    /// front reads its names, so it has at most 253 characters.
    pub fn begin(&mut self, name: &str, now: Timestamp) {
        if !self.is_for(name) {
            *self = Self {
                name: Some(name.into()),
                ..Self::default()
            };
        }
        self.tries = self.tries.saturating_add(1);
        // A time that is still to come is from a clock that was wrong.
        self.trying_since = Some(self.trying_since.map_or(now, |since| since.min(now)));
        self.wait_from(now);
    }

    /// The order has brought a certificate, and it is in use. The next one waits for a day all the
    /// same, or a program that thinks the new one is due as well uses up in minutes what there is
    /// for a week.
    pub fn has_worked(&mut self, now: Timestamp) {
        *self = Self {
            name: self.name.take(),
            ..Self::default()
        };
        self.wait_from(now);
    }

    /// The order has brought a certificate, and desk phones would refuse its chain, so it is not in
    /// use. The authority counts it all the same, and another one a minute later would have the same
    /// chain. So from now on there is one order a day, until one has worked.
    pub fn refuse_chain(&mut self, now: Timestamp) {
        self.chain_refused = Some(now);
        self.wait_from(now);
    }

    /// When the last refused chain came, if no order has worked since.
    pub fn chain_refused(&self, name: &str) -> Option<Timestamp> {
        self.chain_refused.filter(|_| self.is_for(name))
    }

    /// How long until the next order may be made. If that is longer than the pause after so many
    /// tries, the clock was wrong at the last one. Then nobody waits, or each time that somebody
    /// asks, the pause would begin anew, and the certificate would end.
    pub fn wait(&self, name: &str, now: Timestamp) -> Duration {
        let wait = between(now, self.next_at.unwrap_or(now));
        if self.is_for(name) && wait <= self.pause() {
            wait
        } else {
            Duration::ZERO
        }
    }

    /// Whether this says that an order is on its way or that the last ones have brought nothing.
    pub fn is_trying(&self, name: &str) -> bool {
        self.is_for(name) && self.tries > 0
    }

    /// For how long no order has brought a certificate.
    pub fn failing_for(&self, name: &str, now: Timestamp) -> Duration {
        let since = self.trying_since.filter(|_| self.is_for(name));
        between(since.unwrap_or(now), now)
    }

    /// Large and small letters are the same in a name.
    fn is_for(&self, name: &str) -> bool {
        let ordered = self.name.as_deref();
        ordered.is_some_and(|ordered| ordered.eq_ignore_ascii_case(name))
    }

    fn wait_from(&mut self, now: Timestamp) {
        self.next_at = Some(now.checked_add(self.pause()).unwrap_or(Timestamp::MAX));
    }

    /// After so many tries, and after a success or a chain that was refused.
    fn pause(&self) -> Duration {
        if self.chain_refused.is_some() {
            return CERTIFICATE_PAUSE;
        }
        let before = self.tries.checked_sub(1);
        let before = before.and_then(|before| usize::try_from(before).ok());
        let pause = before.and_then(|before| CERTIFICATE_PAUSES.get(before));
        pause.copied().unwrap_or(CERTIFICATE_PAUSE)
    }
}

/// Nothing if `end` was before `start`.
fn between(start: Timestamp, end: Timestamp) -> Duration {
    Duration::try_from(end.duration_since(start)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::CERTIFICATE_STATE_BYTES;

    const MINUTE: Duration = Duration::from_secs(60);
    const DAY: Duration = Duration::from_secs(24 * 60 * 60);
    const NAME: &str = "pbx.example";

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn read(json: &str) -> Result<CertificateOrders, serde_json::Error> {
        serde_json::from_str(json)
    }

    /// The program and the server can be of two releases, so the names stay.
    #[test]
    fn the_file_has_this_form() {
        let mut orders = CertificateOrders::default();
        let name = "phones.pbx.example";
        orders.phones.begin(name, at("2026-12-25T01:00:00Z"));
        orders.phones.begin(name, at("2026-12-25T01:01:00Z"));
        orders.phones.refuse_chain(at("2026-12-25T01:01:09Z"));
        let json = concat!(
            r#"{"form":1,"phones":{"name":"phones.pbx.example","tries":2,"#,
            r#""trying_since":"2026-12-25T01:00:00Z","next_at":"2026-12-26T01:01:09Z","#,
            r#""chain_refused":"2026-12-25T01:01:09Z"},"web":{"name":null,"tries":0,"#,
            r#""trying_since":null,"next_at":null,"chain_refused":null}}"#,
        );
        assert_eq!(serde_json::to_string(&orders).unwrap(), json);
        assert_eq!(read(json).unwrap(), orders);
    }

    #[test]
    fn what_is_not_known_is_passed_over_and_what_is_missing_says_nothing() {
        let mut orders = CertificateOrders::default();
        assert_eq!(read("{}").unwrap(), orders);
        orders.web.tries = 3;
        for json in [
            r#"{"web":{"tries":3}}"#,
            r#"{"form":1,"web":{"tries":3}}"#,
            r#"{"later":{"tries":9},"phones":{},"web":{"later":[1,{}],"tries":3}}"#,
        ] {
            assert_eq!(read(json).unwrap(), orders, "{json}");
        }
        for json in [
            "",
            r#"{"web":null}"#,
            r#"{"web":{"name":1}}"#,
            r#"{"web":{"tries":-1}}"#,
            r#"{"web":{"tries":4294967296}}"#,
            r#"{"web":{"next_at":1798160400}}"#,
            r#"{"web":{"next_at":"+999999-01-01T00:00:00Z"}}"#,
            r#"{"web":{"tries":3}"#,
        ] {
            assert!(read(json).is_err(), "{json}");
        }
    }

    /// Nobody can know what the names in it say, so nobody takes anything from it. The number comes
    /// first, so the reason names it also if the rest could not be read.
    #[test]
    fn a_file_of_another_form_is_refused_as_a_whole() {
        for (json, number) in [
            (r#"{"form":2}"#, 2),
            (r#"{"form":2,"web":{"tries":3}}"#, 2),
            (r#"{"web":{"tries":3},"form":2}"#, 2),
            (r#"{"form":3,"web":[{"tries":"three"}]}"#, 3),
            (r#"{"form":0}"#, 0),
            (r#"{"form":4294967295}"#, u32::MAX),
        ] {
            let why = read(json).unwrap_err().to_string();
            let expected =
                format!("the form has the number {number}, and this release knows only 1");
            assert!(why.starts_with(&expected), "{json}: {why}");
        }
        for json in [
            r#"{"form":null}"#,
            r#"{"form":"1"}"#,
            r#"{"form":1.0}"#,
            r#"{"form":-1}"#,
            r#"{"form":4294967296}"#,
            r#"{"form":1,"form":1}"#,
        ] {
            assert!(read(json).is_err(), "{json}");
        }
    }

    /// A file can say anything. The earliest time that there is can be read, and so can the latest,
    /// and nothing next to them stops the program.
    #[test]
    fn a_time_at_the_edge_is_read_or_refused() {
        let with = |time: &str| format!(r#"{{"form":1,"web":{{"trying_since":"{time}"}}}}"#);
        for (time, expected) in [
            ("-009999-01-02T01:59:59Z", Timestamp::MIN),
            ("9999-12-30T22:00:00.999999999Z", Timestamp::MAX),
            ("-009998-01-01T00:00:00Z", at("-009998-01-01T00:00:00Z")),
            ("0000-01-01T00:00:00Z", at("0000-01-01T00:00:00Z")),
        ] {
            let orders = read(&with(time)).unwrap();
            assert_eq!(orders.web.trying_since, Some(expected), "{time}");
            let written = serde_json::to_string(&orders).unwrap();
            assert_eq!(read(&written).unwrap(), orders, "{time}");
        }
        for time in [
            "-009999-01-02T01:59:58.999999992Z",
            "-009999-01-02T01:59:58Z",
            "-009999-01-02T03:59:58.5+02:00",
            "-009999-01-02t01:59:58.999999992z",
            "\\u2212009999-01-02T01:59:58.999999992Z",
            "-009999-01-01T00:00:00Z",
            "-010000-01-01T00:00:00Z",
            "9999-12-30T22:00:01Z",
            "10000-01-01T00:00:00Z",
            "",
        ] {
            assert!(read(&with(time)).is_err(), "{time}");
        }
        let none = read(r#"{"form":1,"web":{"trying_since":null}}"#).unwrap();
        assert_eq!(none.web.trying_since, None);
    }

    #[test]
    fn the_longest_file_has_room() {
        // No name in the DNS is longer than 253 characters.
        let order = CertificateOrder {
            name: Some("n".repeat(253).into()),
            tries: u32::MAX,
            trying_since: Some(Timestamp::MIN),
            next_at: Some(Timestamp::MIN),
            chain_refused: Some(Timestamp::MIN),
        };
        let orders = CertificateOrders {
            form: Form,
            phones: order.clone(),
            web: order,
        };
        let json = serde_json::to_vec_pretty(&orders).unwrap();
        assert!(json.len() < CERTIFICATE_STATE_BYTES / 2, "{}", json.len());
    }

    /// After 1, 10 and 100 minutes, and then once a day for ever.
    #[test]
    fn the_pauses_get_longer_up_to_a_day() {
        let start = at("2026-12-25T01:00:00Z");
        let mut order = CertificateOrder::default();
        assert_eq!(order.wait(NAME, start), Duration::ZERO);
        let mut now = start;
        for pause in [MINUTE, 10 * MINUTE, 100 * MINUTE, DAY, DAY, DAY] {
            order.begin(NAME, now);
            assert_eq!(order.wait(NAME, now), pause);
            // A restart changes nothing.
            let json = serde_json::to_string(&order).unwrap();
            order = serde_json::from_str(&json).unwrap();
            now += pause / 2;
            assert_eq!(order.wait(NAME, now), pause / 2);
            now += pause / 2;
            assert_eq!(order.wait(NAME, now), Duration::ZERO);
            assert_eq!(order.wait(NAME, now + DAY), Duration::ZERO);
        }
        assert_eq!(order.failing_for(NAME, now), 111 * MINUTE + 3 * DAY);
        order.tries = u32::MAX;
        order.begin(NAME, now);
        assert_eq!((order.tries, order.wait(NAME, now)), (u32::MAX, DAY));
    }

    /// Whoever corrects a name in the settings waits for nothing, and gets no mail about the old one.
    #[test]
    fn what_was_ordered_for_another_name_holds_up_nothing() {
        let now = at("2026-12-25T01:00:00Z");
        let mut failed = CertificateOrder::default();
        for _ in 0..4 {
            failed.begin("pxb.example", now);
        }
        failed.refuse_chain(now);
        let mut worked = failed.clone();
        worked.has_worked(now);
        assert_eq!(failed.chain_refused("pxb.example"), Some(now));
        assert_eq!(worked.chain_refused("pxb.example"), None);
        for mut order in [failed, worked] {
            // The name stays in the file.
            let json = serde_json::to_string(&order).unwrap();
            order = serde_json::from_str(&json).unwrap();
            assert_eq!(order.wait("pxb.example", now), DAY);
            assert_eq!(order.wait("PXB.Example", now), DAY);
            assert_eq!(order.wait(NAME, now), Duration::ZERO);
            assert_eq!(order.failing_for(NAME, now + DAY), Duration::ZERO);
            assert_eq!(order.chain_refused(NAME), None);
            order.begin(NAME, now + MINUTE);
            let mut expected = CertificateOrder::default();
            expected.begin(NAME, now + MINUTE);
            assert_eq!(order, expected);
            assert_eq!(order.wait(NAME, now + MINUTE), MINUTE);
            assert_eq!(order.failing_for(NAME, now + DAY), DAY - MINUTE);
        }
        // Without a name nobody knows what the rest was for.
        let json = r#"{"tries":4,"next_at":"2026-12-26T01:00:00Z"}"#;
        let order: CertificateOrder = serde_json::from_str(json).unwrap();
        assert_eq!(order.wait(NAME, now), Duration::ZERO);
    }

    #[test]
    fn after_a_success_the_next_order_waits_for_a_day() {
        let start = at("2026-12-25T01:00:00Z");
        let mut order = CertificateOrder::default();
        for _ in 0..3 {
            order.begin(NAME, start);
        }
        order.refuse_chain(start);
        let now = start + MINUTE;
        order.has_worked(now);
        let expected = CertificateOrder {
            name: Some(NAME.into()),
            next_at: Some(now + DAY),
            ..CertificateOrder::default()
        };
        assert_eq!(order, expected);
        assert_eq!(order.failing_for(NAME, now + DAY), Duration::ZERO);
        assert_eq!(order.wait(NAME, now), DAY);
        assert_eq!(order.wait(NAME, now + DAY / 2), DAY / 2);
        assert_eq!(order.wait(NAME, now + DAY), Duration::ZERO);
        // The pauses begin anew.
        order.begin(NAME, now + DAY);
        assert_eq!(order.wait(NAME, now + DAY), MINUTE);
    }

    /// An authority gives out only a few in a week, and it counts those that nobody uses.
    #[test]
    fn after_a_refused_chain_the_next_order_waits_for_a_day() {
        let start = at("2026-12-25T01:00:00Z");
        let mut order = CertificateOrder::default();
        order.begin(NAME, start);
        let mut now = start + MINUTE;
        order.refuse_chain(now);
        assert_eq!(order.chain_refused(NAME), Some(now));
        assert_eq!(order.wait(NAME, now), DAY);
        assert_eq!(order.wait(NAME, now + DAY), Duration::ZERO);
        // It stays like that, whatever becomes of the next order, until one has worked.
        let refused = now;
        now += DAY;
        order.begin(NAME, now);
        assert_eq!(order.chain_refused(NAME), Some(refused));
        assert_eq!(order.wait(NAME, now), DAY);
        assert_eq!(order.failing_for(NAME, now), DAY + MINUTE);
        order.has_worked(now);
        assert_eq!(order.chain_refused(NAME), None);
        now += DAY;
        order.begin(NAME, now);
        assert_eq!(order.wait(NAME, now), MINUTE);
    }

    /// A certificate that is not renewed ends, and phones that check it cannot call then. So no time
    /// in the file may hold up an order for longer than its pause, however often somebody asks, or
    /// make the program fail.
    #[test]
    fn a_clock_that_was_wrong_holds_up_nothing() {
        let now = at("2026-12-25T01:00:00Z");
        for other in [Timestamp::MIN, at("2099-01-01T00:00:00Z"), Timestamp::MAX] {
            let mut order = CertificateOrder {
                name: Some(NAME.into()),
                tries: 2,
                trying_since: Some(other),
                next_at: Some(other),
                chain_refused: None,
            };
            if other > now {
                assert_eq!(order.failing_for(NAME, now), Duration::ZERO, "{other}");
            }
            for later in [Duration::ZERO, MINUTE, 10 * MINUTE, DAY, 60 * DAY] {
                assert_eq!(
                    order.wait(NAME, now + later),
                    Duration::ZERO,
                    "{other} {later:?}"
                );
            }
            for clock in [now, Timestamp::MIN, Timestamp::MAX] {
                assert!(order.wait(NAME, clock) <= 10 * MINUTE, "{other} {clock}");
                order.failing_for(NAME, clock);
                order.clone().begin(NAME, clock);
                order.clone().has_worked(clock);
                order.clone().refuse_chain(clock);
            }
            order.begin(NAME, now);
            assert_eq!(order.trying_since, Some(other.min(now)));
            assert_eq!(order.wait(NAME, now), 100 * MINUTE);
        }
        // The clock was wrong at an order and at what came of it, and is right again.
        let mut failed = CertificateOrder::default();
        failed.begin(NAME, at("2099-01-01T00:00:00Z"));
        let mut worked = failed.clone();
        worked.has_worked(at("2099-01-01T00:00:09Z"));
        let mut refused = failed.clone();
        refused.refuse_chain(at("2099-01-01T00:00:09Z"));
        for mut order in [failed, worked, refused] {
            for later in [Duration::ZERO, DAY, 60 * DAY] {
                assert_eq!(order.wait(NAME, now + later), Duration::ZERO, "{order:?}");
            }
            // With the next order the mail about orders that fail comes in time again.
            order.begin(NAME, now);
            assert_eq!(order.failing_for(NAME, now + DAY), DAY);
        }
    }
}
