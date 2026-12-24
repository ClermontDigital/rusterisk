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
            Ok(Ok(Some(at))) => LastEmergency::At(at),
            Ok(Ok(None)) => LastEmergency::Never,
            Ok(Err(_)) | Err(_) => LastEmergency::Unknown,
        },
    }
}

fn milliseconds(time: Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

/// Asks the server again and again until the engine has its site, or for long enough. What it says
/// about calls is then as new as it can be.
pub async fn wait(mut ask: impl AsyncFnMut() -> io::Result<Answer>) -> io::Result<Answer> {
    let start = Instant::now();
    loop {
        let answer = ask().await?;
        let waited = start.elapsed();
        let is_over = match answer.away_ms {
            None => answer.has_site || waited >= WAIT,
            Some(away) => (away >= milliseconds(WAIT) && waited >= TRIES) || waited >= LONGEST,
        };
        if !is_over {
            sleep(EVERY).await;
            continue;
        }
        let was_there = answer.away_ms.is_none();
        let newest = newest(&mut ask, answer).await?;
        // Gone just now, for example because it is being replaced.
        if was_there && newest.away_ms.is_some() && waited < LONGEST {
            continue;
        }
        return Ok(newest);
    }
}

/// The same with calls that the engine was asked for from now on, if it says so soon.
async fn newest(
    ask: &mut impl AsyncFnMut() -> io::Result<Answer>,
    first: Answer,
) -> io::Result<Answer> {
    let now = Instant::now();
    let mut newest = first.clone();
    while newest.away_ms.is_none() && now.elapsed() < FRESH {
        sleep(FRESH_EVERY).await;
        let since = milliseconds(now.elapsed());
        newest = ask().await?;
        // A change of this moment is on its way.
        newest.has_site |= first.has_site && newest.away_ms.is_none();
        if newest
            .legs
            .as_ref()
            .is_some_and(|legs| legs.age_ms <= since)
        {
            break;
        }
    }
    Ok(newest)
}

impl Answer {
    /// The number that the command ends with. The scripts of an update know these four.
    pub fn code(&self) -> u8 {
        let is_emergency = self.legs.as_ref().map(|legs| legs.emergency > 0);
        match (self.has_site, is_emergency) {
            (true, Some(false)) => 0,
            (true, Some(true)) => 9,
            (false, Some(true)) => 10,
            (_, None) | (false, Some(false)) => 1,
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
        lines.push(match self.last_emergency {
            LastEmergency::Never => "LAST CALL TO 000: there is none in the record.".into(),
            LastEmergency::Unknown => {
                "LAST CALL TO 000: nobody knows, because the server cannot read its record.".into()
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
        for (emergency, wanted) in [(0, 1), (1, 10)] {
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

    /// What it has said last is better than nothing.
    #[tokio::test(start_paused = true)]
    async fn an_engine_that_does_not_say_how_it_is_keeps_nobody_waiting() {
        let mut mute = Engine::new(|now| (None, now > 0.5, 1));
        mute.is_mute = true;
        let (code, took) = mute.wait().await;
        assert!(code == 9 && (4.0..5.0).contains(&took), "{code} {took}");
        let nothing = wait(async || {
            let mut answer = Engine::new(|_| (None, true, 0)).ask();
            answer.legs = None;
            Ok(answer)
        });
        assert_eq!(nothing.await.unwrap().code(), 1);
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

        answer.away_ms = Some(35_200);
        answer.has_site = false;
        answer.legs = None;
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
