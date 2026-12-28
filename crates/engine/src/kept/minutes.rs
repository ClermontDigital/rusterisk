//! How many minutes to the outside are used up, so that nobody begins them anew with a start of the
//! engine.

use std::{io, time::Duration};

use calls::UsedUp;
use link::Budget;
use serde::{Deserialize, Serialize};
use types::{
    Now, Timestamp,
    limits::{MINUTES_COUNT_FOR, MINUTES_TOGETHER},
};

use crate::files::{self, Files};

pub const FILE: &str = "minutes.json";
/// It has room for a day in which everybody calls somebody outside all the time, and each number is
/// passed on.
const FILE_BYTES: usize = 8 * 1024 * 1024;
/// No part counts for longer than this, whatever the file says: the longest that the rules keep
/// one, and the second that is added when it is written.
const LONGEST: Duration =
    Duration::from_secs(MINUTES_COUNT_FOR.as_secs() + MINUTES_TOGETHER.as_secs() + 1);

/// A newer engine can say more in it.
#[derive(Debug, Serialize, Deserialize)]
struct Content {
    /// By the clock of the machine, which can be wrong. So there is only one such time in it.
    written_at: Timestamp,
    parts: Vec<Part>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Part {
    /// For so long this part still counts.
    seconds_left: u64,
    minutes: Vec<(Budget, u32)>,
}

/// So much time has passed for them while no engine counted.
pub fn go_on(parts: &mut Vec<UsedUp>, time: Duration) {
    parts.retain_mut(|part| {
        part.left = part.left.saturating_sub(time);
        !part.left.is_zero()
    });
}

/// What the last engine has counted.
pub fn read(files: &impl Files, now: Timestamp) -> io::Result<Vec<UsedUp>> {
    let content: Option<Content> = files::read_json(files, FILE, FILE_BYTES)?;
    let Some(Content { written_at, parts }) = content else {
        return Ok(Vec::new());
    };
    let parts = parts.into_iter().map(|part| UsedUp {
        left: Duration::from_secs(part.seconds_left).min(LONGEST),
        minutes: part.minutes,
    });
    let mut parts = parts.collect();
    // Below nothing, the clock is wrong. Then they count for as long as they did, a day at most.
    let gone_for = Duration::try_from(now.duration_since(written_at)).unwrap_or_default();
    go_on(&mut parts, gone_for);
    Ok(parts)
}

/// What is not on the disk yet.
#[derive(Default)]
pub struct Minutes(Option<(Now, Vec<UsedUp>)>);

impl Minutes {
    pub fn set(&mut self, at: Now, parts: Vec<UsedUp>) {
        self.0 = Some((at, parts));
    }

    pub fn save(&mut self, files: &impl Files) -> io::Result<()> {
        if let Some((at, parts)) = &self.0 {
            let parts = parts.iter().map(|part| Part {
                // Rather a second too long than none at all.
                seconds_left: part.left.as_secs().saturating_add(1),
                minutes: part.minutes.clone(),
            });
            let content = Content {
                written_at: at.wall,
                parts: parts.collect(),
            };
            files::replace_json(files, FILE, &content)?;
            self.0 = None;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use types::{
        ExtensionId, FullNumber, Repeatable, TrunkId,
        limits::{EXTENSIONS, NUMBERS, TRUNKS},
    };

    use super::*;
    use crate::files::made_up::MadeUp;

    const DAY: u64 = 24 * 60 * 60;

    /// The wall clock begins with a day.
    fn at(wall: u64) -> Now {
        Now {
            since_start: Duration::from_secs(7),
            wall: Timestamp::from_second(i64::try_from(DAY + wall).unwrap()).unwrap(),
        }
    }

    fn part(left: u64, minutes: u32) -> UsedUp {
        UsedUp {
            left: Duration::from_secs(left),
            minutes: vec![(Budget::Site, minutes), (Budget::Line(TrunkId(3)), 1)],
        }
    }

    #[test]
    fn they_go_on_while_the_engine_is_gone() {
        let files = MadeUp::default();
        assert_eq!(read(&files, at(0).wall).unwrap(), []);
        let mut minutes = Minutes::default();
        minutes.set(at(1000), vec![part(59, 5), part(5000, 6)]);
        minutes.save(&files).unwrap();
        assert!(minutes.0.is_none());
        // There is nothing new, so nothing takes the place of what is there.
        minutes.save(&files).unwrap();
        let files = files.power_cut(&mut Repeatable::new(1));
        for (wall, expected) in [
            (1000, vec![part(60, 5), part(5001, 6)]),
            (1059, vec![part(1, 5), part(4942, 6)]),
            (1060, vec![part(4941, 6)]),
            (6001, vec![]),
            (100 * DAY, vec![]),
            // The clock of this machine has lost the time.
            (999, vec![part(60, 5), part(5001, 6)]),
        ] {
            assert_eq!(read(&files, at(wall).wall).unwrap(), expected, "{wall}");
        }
        assert_eq!(read(&files, Timestamp::MIN).unwrap().len(), 2);
        assert_eq!(read(&files, Timestamp::MAX).unwrap(), []);
    }

    /// Whatever wrote the file, a minute that was used does not count for ever.
    #[test]
    fn no_part_counts_for_longer_than_the_rules_keep_one() {
        let files = MadeUp::default();
        let content = Content {
            written_at: at(0).wall,
            parts: vec![Part {
                seconds_left: u64::MAX,
                minutes: part(0, 5).minutes,
            }],
        };
        files::replace_json(&files, FILE, &content).unwrap();
        let read_at = |wall| read(&files, at(wall).wall).unwrap();
        assert_eq!(read_at(0), [part(LONGEST.as_secs(), 5)]);
        assert_eq!(read_at(LONGEST.as_secs() - 1), [part(1, 5)]);
        assert_eq!(read_at(LONGEST.as_secs()), []);
    }

    #[test]
    fn the_file_has_room_for_the_busiest_day() {
        let mut random = Repeatable::new(1);
        let extensions = (0..EXTENSIONS).map(|_| ExtensionId::generate(&mut random));
        let numbers =
            (0..NUMBERS).map(|n| FullNumber::parse(&format!("+{:015}", 10u64.pow(14) + n as u64)));
        let all = [Budget::Site, Budget::Overseas].into_iter();
        let all = all.chain((0..TRUNKS).map(|_| Budget::Line(TrunkId(u32::MAX))));
        let all = all.chain(extensions.map(Budget::Extension));
        let all = all.chain(numbers.map(|number| Budget::Diversion(number.unwrap())));
        let minutes: Vec<_> = all.map(|budget| (budget, u32::MAX)).collect();
        let longest = MINUTES_COUNT_FOR + MINUTES_TOGETHER;
        let count = longest.as_secs() / MINUTES_TOGETHER.as_secs() + 1;
        let part = UsedUp {
            left: longest,
            minutes,
        };
        let files = MadeUp::default();
        let mut minutes = Minutes::default();
        let parts = vec![part; usize::try_from(count).unwrap()];
        minutes.set(at(0), parts.clone());
        minutes.save(&files).unwrap();
        assert_eq!(read(&files, at(1).wall).unwrap(), parts);
    }
}
