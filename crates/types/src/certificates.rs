//! How the orders of the certificate program go. It keeps this in `state.json`, so that a restart
//! uses up nothing: an authority gives out only a few certificates a week for the same name. The
//! server reads the same file, for the status and for its mails.

use std::time::Duration;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::limits::{CERTIFICATE_PAUSE, CERTIFICATE_PAUSES};

/// The whole file, as JSON, at most `limits::CERTIFICATE_STATE_BYTES`.
///
/// Whoever reads it passes over names that it does not know, and one that is missing has nothing to
/// say. Without the file nobody knows anything, and that is no problem: a person can bring the
/// certificates as well.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CertificateOrders {
    /// The certificate for desk phones.
    pub phones: CertificateOrder,
    /// The one for pages.
    pub web: CertificateOrder,
}

/// Where the program is with one certificate. After an order that has brought a new one into use,
/// this is `default()` again.
///
/// The times come from a clock that may have been wrong. So nobody reckons with them but the
/// methods here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CertificateOrder {
    /// How many orders were made in a row, with the one that is on its way.
    pub tries: u32,
    /// When the first of them was made.
    pub trying_since: Option<Timestamp>,
    /// Not before this comes another one.
    pub next_at: Option<Timestamp>,
    /// When the last chain came that desk phones would refuse. It was not put into use.
    pub chain_refused: Option<Timestamp>,
}

impl CertificateOrder {
    /// Counts an order. Whoever makes one saves this first, and makes none if that fails. So one
    /// that is cut off counts as well.
    pub fn begin(&mut self, now: Timestamp) {
        self.tries = self.tries.saturating_add(1);
        // A time that is still to come is from a clock that was wrong.
        self.trying_since = Some(self.trying_since.map_or(now, |since| since.min(now)));
        self.next_at = Some(now.checked_add(self.pause()).unwrap_or(Timestamp::MAX));
    }

    /// How long until the next order may be made. Never longer than the pause that belongs to so
    /// many tries, whatever the clock said when the last one was made.
    pub fn wait(&self, now: Timestamp) -> Duration {
        let next = self.next_at.unwrap_or(now);
        between(now, next).min(self.pause())
    }

    /// For how long no order has brought a certificate.
    pub fn failing_for(&self, now: Timestamp) -> Duration {
        between(self.trying_since.unwrap_or(now), now)
    }

    /// After so many tries.
    fn pause(&self) -> Duration {
        let Some(before) = self.tries.checked_sub(1) else {
            return Duration::ZERO;
        };
        let pause = usize::try_from(before).ok();
        let pause = pause.and_then(|before| CERTIFICATE_PAUSES.get(before));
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
        orders.phones.begin(at("2026-12-25T01:00:00Z"));
        orders.phones.begin(at("2026-12-25T01:01:00Z"));
        orders.phones.chain_refused = Some(at("2026-12-25T01:01:09Z"));
        let json = concat!(
            r#"{"phones":{"tries":2,"trying_since":"2026-12-25T01:00:00Z","#,
            r#""next_at":"2026-12-25T01:11:00Z","chain_refused":"2026-12-25T01:01:09Z"},"#,
            r#""web":{"tries":0,"trying_since":null,"next_at":null,"chain_refused":null}}"#,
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
            r#"{"later":{"tries":9},"phones":{},"web":{"later":[1,{}],"tries":3}}"#,
        ] {
            assert_eq!(read(json).unwrap(), orders, "{json}");
        }
        for json in [
            "",
            "[]",
            r#"{"web":null}"#,
            r#"{"web":{"tries":-1}}"#,
            r#"{"web":{"tries":4294967296}}"#,
            r#"{"web":{"next_at":1798160400}}"#,
            r#"{"web":{"next_at":"+999999-01-01T00:00:00Z"}}"#,
            r#"{"web":{"tries":3}"#,
        ] {
            assert!(read(json).is_err(), "{json}");
        }
    }

    #[test]
    fn the_longest_file_has_room() {
        let order = CertificateOrder {
            tries: u32::MAX,
            trying_since: Some(Timestamp::MIN),
            next_at: Some(Timestamp::MIN),
            chain_refused: Some(Timestamp::MIN),
        };
        let orders = CertificateOrders {
            phones: order.clone(),
            web: order,
        };
        let json = serde_json::to_vec_pretty(&orders).unwrap();
        assert!(json.len() < CERTIFICATE_STATE_BYTES / 4, "{}", json.len());
    }

    /// After 1, 10 and 100 minutes, and then once a day for ever.
    #[test]
    fn the_pauses_get_longer_up_to_a_day() {
        let start = at("2026-12-25T01:00:00Z");
        let mut order = CertificateOrder::default();
        assert_eq!(order.wait(start), Duration::ZERO);
        let mut now = start;
        for pause in [MINUTE, 10 * MINUTE, 100 * MINUTE, DAY, DAY, DAY] {
            order.begin(now);
            assert_eq!(order.wait(now), pause);
            // A restart changes nothing.
            let json = serde_json::to_string(&order).unwrap();
            order = serde_json::from_str(&json).unwrap();
            now += pause / 2;
            assert_eq!(order.wait(now), pause / 2);
            now += pause / 2;
            assert_eq!(order.wait(now), Duration::ZERO);
            assert_eq!(order.wait(now + DAY), Duration::ZERO);
        }
        assert_eq!(order.failing_for(now), 111 * MINUTE + 3 * DAY);
        order.tries = u32::MAX;
        order.begin(now);
        assert_eq!((order.tries, order.wait(now)), (u32::MAX, DAY));
    }

    /// A certificate that is not renewed ends, and phones that check it cannot call then. So no time
    /// in the file may hold up an order for longer than its pause, or make the program fail.
    #[test]
    fn a_clock_that_was_wrong_holds_up_nothing() {
        let now = at("2026-12-25T01:00:00Z");
        for other in [Timestamp::MIN, at("2099-01-01T00:00:00Z"), Timestamp::MAX] {
            let mut order = CertificateOrder {
                tries: 2,
                trying_since: Some(other),
                next_at: Some(other),
                chain_refused: Some(other),
            };
            for clock in [now, Timestamp::MIN, Timestamp::MAX] {
                assert!(order.wait(clock) <= 10 * MINUTE, "{other} {clock}");
                order.failing_for(clock);
                order.clone().begin(clock);
            }
            order.begin(now);
            assert_eq!(order.trying_since, Some(other.min(now)));
            assert_eq!(order.wait(now), 100 * MINUTE);
        }
        // Without any try there is nothing to wait for, whatever else the file says.
        let order = CertificateOrder {
            next_at: Some(Timestamp::MAX),
            ..CertificateOrder::default()
        };
        assert_eq!(order.wait(now), Duration::ZERO);
    }
}
