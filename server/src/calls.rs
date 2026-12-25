//! `rusterisk-server calls`: may the engine or this server be replaced now? For a person on the
//! machine, and for the scripts of an update, which go by the number that it ends with.

use std::{
    io,
    time::{Duration, SystemTime},
};

use ::types::Timestamp;
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use tokio::time::{Instant, sleep, timeout};

use crate::{db::Db, engine::Engine, time::local_minute};

/// For the engine to be there and to use the site of this server.
const WAIT: Duration = Duration::from_secs(30);

/// An engine that has been gone for longer than that can come back just now.
const TRIES: Duration = Duration::from_secs(5);

/// Even if it comes and goes.
const LONGEST: Duration = Duration::from_secs(60);

/// Each time the server tries again to reach an engine that is gone.
const EVERY: Duration = Duration::from_secs(1);

/// For an engine that is there to say how it is.
const FRESH: Duration = Duration::from_secs(3);
const FRESH_EVERY: Duration = Duration::from_millis(100);

/// The database can be held by another program. How the engine is matters more.
const READ_WITHIN: Duration = Duration::from_secs(1);

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// What the server answers to this command, at once and every time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// For how long the engine has been gone, in milliseconds. `None` while it is there.
    pub away_ms: Option<u64>,
    /// Whether it uses the site of this server.
    pub has_site: bool,
    /// Why not.
    pub reason: Option<String>,
    pub legs: Option<Legs>,
    pub last_emergency: LastEmergency,
    /// Nothing newer came when the command asked for it. The server does not say this.
    #[serde(skip)]
    pub is_old: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Legs {
    /// Since the engine was asked for them.
    pub age_ms: u64,
    pub ordinary: u16,
    pub emergency: u16,
}

/// When somebody last called emergency services.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LastEmergency {
    At(Timestamp),
    Never,
    /// The call that came last is from a time that is still to come.
    WrongClock,
    Unknown,
}

/// The side of the server.
pub async fn look(engine: &Engine, db: &Db) -> Answer {
    let last = timeout(READ_WITHIN, db.last_emergency()).await;
    let now = engine.look();
    let trouble = engine.link_trouble().map(|trouble| trouble.reason);
    let reason = trouble.or_else(|| engine.pending().map(|pending| pending.reason));
    Answer {
        away_ms: now.away.map(milliseconds),
        has_site: now.has_site,
        reason: reason.filter(|_| !now.has_site).map(Into::into),
        legs: now.legs.map(|legs| Legs {
            age_ms: milliseconds(legs.asked.elapsed()),
            ordinary: legs.ordinary,
            emergency: legs.emergency,
        }),
        last_emergency: match last {
            // The newest one may be missing in the record.
            _ if !engine.saves_journal() => LastEmergency::Unknown,
            Ok(Ok(last)) => last,
            Ok(Err(_)) | Err(_) => LastEmergency::Unknown,
        },
        is_old: false,
    }
}

fn milliseconds(time: Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

/// Asks the server again and again until the engine has its site, or for long enough. What it says
/// about calls is then as new as it can be.
pub async fn wait(mut ask: impl AsyncFnMut() -> io::Result<Answer>) -> io::Result<Answer> {
    let start = Instant::now();
    let mut last = None;
    loop {
        let answer = match ask().await {
            Ok(answer) => answer,
            Err(error) if is_worth_another(&error, start) => {
                sleep(EVERY).await;
                continue;
            }
            Err(error) => return last.and_then(still_counts).ok_or(error),
        };
        let waited = start.elapsed();
        let is_over = match answer.away_ms {
            None => answer.has_site || waited >= WAIT,
            Some(away) => (away >= milliseconds(WAIT) && waited >= TRIES) || waited >= LONGEST,
        };
        if !is_over {
            last = Some((answer, Instant::now()));
            sleep(EVERY).await;
            continue;
        }
        let was_there = answer.away_ms.is_none();
        let newest = newest(&mut ask, answer, start).await?;
        // Gone just now, for example because it is being replaced.
        if was_there && newest.away_ms.is_some() && waited < LONGEST {
            last = None;
            continue;
        }
        return Ok(newest);
    }
}

/// The same with calls that the engine was asked for from now on. If nobody says so soon, what was
/// said before counts only if it names a call to emergency services.
async fn newest(
    ask: &mut impl AsyncFnMut() -> io::Result<Answer>,
    first: Answer,
    start: Instant,
) -> io::Result<Answer> {
    let now = Instant::now();
    let had_site = first.has_site;
    let mut newest = (first, now);
    let mut answers_since = now;
    while newest.0.away_ms.is_none() && answers_since.elapsed() < FRESH {
        sleep(FRESH_EVERY).await;
        let since = milliseconds(now.elapsed());
        let mut answer = match ask().await {
            Ok(answer) => answer,
            Err(error) => {
                if let Some(old) = still_counts(newest.clone()) {
                    return Ok(old);
                }
                if !is_worth_another(&error, start) {
                    return Err(error);
                }
                // The engine had no chance to say anything in that time.
                answers_since = Instant::now();
                continue;
            }
        };
        // A change of this moment is on its way.
        answer.has_site |= had_site && answer.away_ms.is_none();
        let legs = answer.legs.as_ref();
        if legs.is_some_and(|legs| legs.age_ms <= since) {
            return Ok(answer);
        }
        newest = (answer, Instant::now());
    }
    let nobody_knows = Answer {
        legs: None,
        ..newest.0.clone()
    };
    Ok(still_counts(newest).unwrap_or(nobody_knows))
}

/// The server was only slow, which says nothing about calls.
fn is_worth_another(error: &io::Error, start: Instant) -> bool {
    error.kind() == io::ErrorKind::TimedOut && start.elapsed() < WAIT
}

/// An answer from then, if it names a call to emergency services.
fn still_counts((mut answer, then): (Answer, Instant)) -> Option<Answer> {
    let legs = answer.legs.as_mut().filter(|legs| legs.emergency > 0)?;
    legs.age_ms = legs.age_ms.saturating_add(milliseconds(then.elapsed()));
    answer.is_old = true;
    Some(answer)
}

impl Answer {
    /// The number that the command ends with. The scripts of an update know these five. After `wait`,
    /// a 0 and an 11 are never from an old answer. That no call is up is only known for now.
    pub fn code(&self) -> u8 {
        let is_emergency = self.legs.as_ref().map(|legs| legs.emergency > 0);
        match (self.has_site, is_emergency) {
            (true, Some(false)) => 0,
            (true, Some(true)) => 9,
            (false, Some(true)) => 10,
            (false, Some(false)) => 11,
            (_, None) => 1,
        }
    }

    pub fn say(&self, now: SystemTime, zone: &TimeZone) -> String {
        let mut lines = Vec::new();
        if let Some(away) = self.away_ms {
            let seconds = away / 1000;
            lines.push(format!(
                "The call engine has been gone for {seconds} seconds."
            ));
        } else if !self.has_site {
            lines.push("The call engine does not have the site of this server.".into());
        }
        lines.extend(self.reason.clone());
        lines.push(match &self.legs {
            None => "Nobody knows whether calls are up.".into(),
            Some(legs) if legs.ordinary == 0 => "No ordinary call is up.".into(),
            Some(legs) => format!("Phones and lines in ordinary calls: {}.", legs.ordinary),
        });
        if self.legs.as_ref().is_some_and(|legs| legs.emergency > 0) {
            lines.push("A CALL TO 000 IS UP. Do not replace anything now.".into());
        }
        if let Some(legs) = self.legs.as_ref().filter(|_| self.is_old) {
            lines.push(format!(
                "There was no newer answer just now. This is from {} seconds ago.",
                legs.age_ms / 1000
            ));
        }
        lines.push(match self.last_emergency {
            LastEmergency::Never => "LAST CALL TO 000: there is none in the record.".into(),
            LastEmergency::WrongClock => {
                "LAST CALL TO 000: nobody knows when it was, because the clock was wrong then or \
                 is wrong now."
                    .into()
            }
            LastEmergency::Unknown => {
                "LAST CALL TO 000: nobody knows, because the server cannot read or save its record."
                    .into()
            }
            LastEmergency::At(at) => {
                let at = at.into();
                let ago = now.duration_since(at).unwrap_or_default();
                let mut line = format!(
                    "LAST CALL TO 000: {} ago, on {}.",
                    roughly(ago),
                    local_minute(at, zone)
                );
                if ago < DAY {
                    line.push_str(
                        " If emergency services call back, that is an ordinary call and may be one \
                         of those above.",
                    );
                }
                line
            }
        });
        lines.join("\n")
    }
}

fn roughly(time: Duration) -> String {
    let minutes = time.as_secs() / 60;
    let (count, what) = match minutes {
        0..60 => (minutes, "minute"),
        60..2880 => (minutes / 60, "hour"),
        _ => (minutes / (24 * 60), "day"),
    };
    let more = if count == 1 { "" } else { "s" };
    format!("{count} {what}{more}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 60 * 60;

    /// How the engine is at one moment: for how many seconds it has been gone, whether it has the
    /// site, and how many are in calls to emergency services.
    type State = (Option<u64>, bool, u16);

    /// The engine answers each question before the next one comes, unless it `is_mute`.
    struct Engine<F> {
        state: F,
        start: Instant,
        asked: Option<Instant>,
        is_mute: bool,
    }

    impl<F: Fn(f64) -> State> Engine<F> {
        fn new(state: F) -> Self {
            Self {
                state,
                start: Instant::now(),
                asked: None,
                is_mute: false,
            }
        }

        fn ask(&mut self) -> Answer {
            let (away, has_site, emergency) = (self.state)(self.start.elapsed().as_secs_f64());
            let legs = self.asked.map(|asked| Legs {
                age_ms: milliseconds(asked.elapsed()),
                ordinary: 0,
                emergency,
            });
            if !self.is_mute || self.asked.is_none() {
                self.asked = away.is_none().then(Instant::now);
            }
            Answer {
                away_ms: away.map(|seconds| seconds * 1000),
                has_site: has_site && away.is_none(),
                reason: None,
                legs: legs.filter(|_| away.is_none()),
                last_emergency: LastEmergency::Never,
                is_old: false,
            }
        }

        /// What the command ends with, and after how many seconds.
        async fn wait(mut self) -> (u8, f64) {
            let answer = wait(async || Ok(self.ask())).await.unwrap();
            (answer.code(), self.start.elapsed().as_secs_f64())
        }
    }

    async fn ends(state: impl Fn(f64) -> State) -> (u8, f64) {
        Engine::new(state).wait().await
    }

    #[tokio::test(start_paused = true)]
    async fn it_waits_until_the_engine_has_the_site() {
        for (state, wanted) in [((None, true, 0), 0), ((None, true, 2), 9)] {
            let (code, took) = ends(|_| state).await;
            assert!(
                code == wanted && took < 1.0,
                "{state:?}: {code} after {took}"
            );
        }
        // The call began while this was waiting.
        let (code, took) = ends(|now| (None, now > 20.0, u16::from(now > 19.0))).await;
        assert!(code == 9 && (20.0..22.0).contains(&took), "{code} {took}");
        for (emergency, wanted) in [(0, 11), (1, 10)] {
            let (code, took) = ends(|_| (None, false, emergency)).await;
            assert!(
                code == wanted && (30.0..32.0).contains(&took),
                "{code} {took}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_engine_that_is_gone_can_come_back() {
        // The server had not tried for a while.
        for gone in [16, 31, HOUR] {
            let back = |now| ((now < 1.0).then_some(gone), now > 2.0, 0);
            let (code, took) = ends(back).await;
            assert!(code == 0 && took < 4.0, "{gone}: {code} after {took}");
        }
        for (gone, until) in [(HOUR, 5.0), (30, 5.0), (10, 20.0), (0, 30.0)] {
            let since = |now: f64| (Some(gone + now as u64), false, 0);
            let (code, took) = ends(since).await;
            assert!(code == 1, "{gone}: {code}");
            assert!((until..until + 2.0).contains(&took), "{gone}: {took}");
        }
        // It ends just when it seemed to be there.
        let replaced = |now: f64| (((0.05..8.0).contains(&now)).then_some(now as u64), true, 0);
        let (code, took) = ends(replaced).await;
        assert!(code == 0 && (8.0..10.0).contains(&took), "{code} {took}");
        // It comes and goes for ever, and is gone whenever somebody looks.
        let (code, took) = ends(|_| (Some(0), false, 0)).await;
        assert!(code == 1 && (60.0..62.0).contains(&took), "{code} {took}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_change_of_this_moment_does_not_count_against_the_engine() {
        let (code, _) = ends(|now| (None, now < 0.05, 0)).await;
        assert_eq!(code, 0);
    }

    /// What it has said last counts only if there was a call to emergency services.
    #[tokio::test(start_paused = true)]
    async fn an_engine_that_does_not_say_how_it_is_keeps_nobody_waiting() {
        for (has_site, emergency, wanted, seconds) in [
            (true, 1, 9, 4),
            (true, 0, 1, 4),
            (false, 1, 10, 33),
            (false, 0, 1, 33),
        ] {
            let mut mute = Engine::new(|now| (None, has_site && now > 0.5, emergency));
            mute.is_mute = true;
            let start = Instant::now();
            let answer = wait(async || Ok(mute.ask())).await.unwrap();
            assert_eq!(answer.code(), wanted);
            assert_eq!(start.elapsed().as_secs(), seconds);
            let text = answer.say(SystemTime::now(), &TimeZone::UTC);
            let nobody_knows = text.contains("Nobody knows whether calls are up.");
            assert_eq!(nobody_knows, emergency == 0, "{text}");
            let old = format!("There was no newer answer just now. This is from {seconds} ");
            assert_eq!(text.contains(&old), emergency == 1, "{text}");
        }
        for has_site in [true, false] {
            let nothing = wait(async || {
                let mut answer = Engine::new(|_| (None, has_site, 0)).ask();
                answer.legs = None;
                Ok(answer)
            });
            assert_eq!(nothing.await.unwrap().code(), 1);
        }
    }

    /// What the command ends with, and after how many seconds, if the questions with these numbers
    /// go wrong. A late one takes the 3 seconds that each has.
    async fn with_errors(
        state: State,
        kind: io::ErrorKind,
        goes_wrong: impl Fn(u32) -> bool,
    ) -> (Option<u8>, f64) {
        let mut engine = Engine::new(|_| state);
        let start = engine.start;
        let mut number = 0;
        let answer = wait(async || {
            number += 1;
            if !goes_wrong(number) {
                let answer = engine.ask();
                sleep(Duration::from_millis(10)).await;
                return Ok(answer);
            }
            if kind == io::ErrorKind::TimedOut {
                sleep(Duration::from_secs(3)).await;
            }
            Err(kind.into())
        })
        .await;
        let code = answer.map(|answer| answer.code()).ok();
        (code, start.elapsed().as_secs_f64())
    }

    /// Three seconds are not much for a small machine, and a script goes by the number.
    #[tokio::test(start_paused = true)]
    async fn a_server_that_is_slow_is_asked_again() {
        let late = io::ErrorKind::TimedOut;
        for (has_site, emergency, wanted) in
            [(true, 0, 0), (true, 1, 9), (false, 1, 10), (false, 0, 11)]
        {
            let state = (None, has_site, emergency);
            for last_late in 1..=3 {
                let (code, _) = with_errors(state, late, |number| number <= last_late).await;
                assert_eq!(code, Some(wanted), "{state:?} after {last_late}");
            }
        }
        // Also between the question that wakes the engine and the one that hears from it.
        let quiet = (None, true, 0);
        let (code, _) = with_errors(quiet, late, |number| [2, 3, 5].contains(&number)).await;
        assert_eq!(code, Some(0));
        for (first_late, wanted) in [(1, None), (2, None), (3, None), (4, Some(0))] {
            let (code, took) = with_errors(quiet, late, |number| number >= first_late).await;
            assert_eq!(code, wanted, "{first_late}");
            assert!(code.is_some() || (30.0..35.0).contains(&took), "{took}");
        }
        // The 31st question ends the wait for the site. The two after it are about calls.
        for (first_late, wanted) in [
            (1, None),
            (20, None),
            (31, None),
            (33, None),
            (34, Some(11)),
        ] {
            let other_site = (None, false, 0);
            let (code, _) = with_errors(other_site, late, |number| number >= first_late).await;
            assert_eq!(code, wanted, "{first_late}");
        }
    }

    /// A call that was heard of counts until somebody says that it is over.
    #[tokio::test(start_paused = true)]
    async fn an_answer_that_never_comes_hides_no_call_to_emergency_services() {
        for (has_site, wanted, longest) in [(true, 9, 5.0), (false, 10, 35.0)] {
            for kind in [io::ErrorKind::TimedOut, io::ErrorKind::NotFound] {
                // The first answer has nothing about calls yet.
                let state = (None, has_site, 1);
                let (code, took) = with_errors(state, kind, |number| number >= 3).await;
                assert_eq!(code, Some(wanted), "{kind} {has_site}");
                assert!(took < longest, "{kind}: {took}");
            }
        }
        // Without one, there is nothing to wait for if the server is gone.
        for first in 1..=2 {
            let quiet = (None, false, 0);
            let gone = io::ErrorKind::NotFound;
            let (code, took) = with_errors(quiet, gone, |number| number >= first).await;
            assert!(code.is_none() && took < 2.0, "{code:?} after {took}");
        }
    }

    #[test]
    fn nobody_can_miss_a_call_to_emergency_services() {
        let now = "2026-12-25T03:15:00Z".parse::<Timestamp>().unwrap();
        let mut answer = Answer {
            away_ms: None,
            has_site: true,
            reason: None,
            legs: Some(Legs {
                age_ms: 0,
                ordinary: 0,
                emergency: 0,
            }),
            last_emergency: LastEmergency::Never,
            is_old: false,
        };
        let zone = TimeZone::get("Australia/Melbourne").unwrap();
        let say = |answer: &Answer| answer.say(now.into(), &zone);
        assert_eq!(
            say(&answer),
            "No ordinary call is up.\nLAST CALL TO 000: there is none in the record."
        );
        let at = "2026-12-25T03:03:00Z".parse().unwrap();
        answer.last_emergency = LastEmergency::At(at);
        answer.legs = Some(Legs {
            age_ms: 0,
            ordinary: 4,
            emergency: 2,
        });
        let text = say(&answer);
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(
            lines[..2],
            [
                "Phones and lines in ordinary calls: 4.",
                "A CALL TO 000 IS UP. Do not replace anything now.",
            ]
        );
        let last = "LAST CALL TO 000: 12 minutes ago, on 25 Dec 2026, 14:03. If ";
        assert!(lines[2].starts_with(last), "{text}");
        answer.last_emergency = LastEmergency::At("2026-12-20T03:03:00Z".parse().unwrap());
        let last = "LAST CALL TO 000: 5 days ago, on 20 Dec 2026, 14:03.";
        assert_eq!(say(&answer).lines().last(), Some(last));
        answer.last_emergency = LastEmergency::WrongClock;
        let last = "LAST CALL TO 000: nobody knows when it was, because the clock was wrong then \
                    or is wrong now.";
        assert_eq!(say(&answer).lines().last(), Some(last));

        answer.has_site = false;
        answer.legs = Some(Legs {
            age_ms: 0,
            ordinary: 0,
            emergency: 0,
        });
        assert_eq!(answer.code(), 11);
        let other_site = "The call engine does not have the site of this server.\n\
                          No ordinary call is up.\nLAST CALL TO 000: ";
        assert!(say(&answer).starts_with(other_site), "{}", say(&answer));

        answer.away_ms = Some(35_200);
        answer.legs = None;
        assert_eq!(answer.code(), 1);
        answer.last_emergency = LastEmergency::Unknown;
        let text = say(&answer);
        for wanted in [
            "gone for 35 seconds",
            "Nobody knows whether",
            "nobody knows, because",
        ] {
            assert!(text.contains(wanted), "{text}");
        }
    }
}
