//! Limits each part of what the engine says, before anything uses it.
//!
//! The engine reads what strangers send, so it can be the first to be taken over. A message has a
//! limit as a whole, but one part of it could still fill the disk, the log or a page.

use ::types::limits::{
    BROKEN_ROWS_TOLD, DEVICES, DROPPED_SENDERS_TOLD, OFFICES, STRANGE_THINGS_TOLD, TRUNKS,
    WARNINGS_TOLD,
};
use link::{Broken, EngineStatus, Event, Unreadable};

use crate::types::hides_text;

/// In bytes, of an entry of the journal. No real one is so long.
const LONGEST_ENTRY: usize = 2_000;

/// In characters. Such a text goes into the log, the status or a mail.
const LONGEST_TEXT: usize = 200;
const FORMATS: usize = 20;

pub(super) fn limited(message: Result<Event, Unreadable>) -> Result<Event, Unreadable> {
    match message {
        Ok(Event::Hello {
            protocol,
            mut formats,
            database,
            revision,
            set_aside,
            journal,
            uses_lines,
        }) => {
            formats.truncate(FORMATS);
            Ok(Event::Hello {
                protocol,
                formats,
                database,
                revision,
                set_aside,
                journal,
                uses_lines,
            })
        }
        Ok(Event::Rejected { revision, mut why }) => {
            why.truncate(BROKEN_ROWS_TOLD);
            for Broken { row, rule } in &mut why {
                limit(row);
                limit(rule);
            }
            Ok(Event::Rejected { revision, why })
        }
        Ok(Event::Status(mut status)) => {
            limit_status(&mut status);
            Ok(Event::Status(status))
        }
        Ok(Event::Done {
            request,
            mut failed,
        }) => {
            if let Some(why) = &mut failed {
                limit(why);
            }
            Ok(Event::Done { request, failed })
        }
        Ok(Event::Journal {
            store,
            seq,
            at,
            entry,
        }) => match serde_json::to_string(&entry) {
            Ok(json) if json.len() > LONGEST_ENTRY => Err(Unreadable::Entry {
                store,
                seq,
                at,
                json: beginning(&json),
            }),
            _ => Ok(Event::Journal {
                store,
                seq,
                at,
                entry,
            }),
        },
        // Nothing in these has a length.
        Ok(
            other @ (Event::Alive
            | Event::Applied { .. }
            | Event::Ring { .. }
            | Event::RingOver { .. }),
        ) => Ok(other),
        Err(Unreadable::Entry {
            store,
            seq,
            at,
            json,
        }) => Err(Unreadable::Entry {
            store,
            seq,
            at,
            json: beginning(&json),
        }),
        Err(Unreadable::Site { revision, mut why }) => {
            limit(&mut why);
            Err(Unreadable::Site { revision, why })
        }
        Err(Unreadable::Other { mut why }) => {
            limit(&mut why);
            Err(Unreadable::Other { why })
        }
    }
}

fn limit_status(status: &mut EngineStatus) {
    limit(&mut status.version);
    status.phones.truncate(DEVICES);
    status.offices.truncate(OFFICES);
    status.dropped.truncate(DROPPED_SENDERS_TOLD);
    status.warnings.truncate(WARNINGS_TOLD);
    status.warnings.iter_mut().for_each(limit);
    status.lines.truncate(TRUNKS);
    for line in &mut status.lines {
        line.unlisted.truncate(STRANGE_THINGS_TOLD);
        line.unknown.truncate(STRANGE_THINGS_TOLD);
        line.why_failed.iter_mut().for_each(limit);
    }
}

/// One line that does not look like something else.
fn limit(text: &mut Box<str>) {
    let shown = text.chars().take(LONGEST_TEXT);
    *text = shown.map(|c| if hides_text(c) { ' ' } else { c }).collect();
}

fn beginning(json: &str) -> Box<str> {
    let end = json.floor_char_boundary(LONGEST_ENTRY);
    json.get(..end).unwrap_or_default().into()
}

#[cfg(test)]
mod tests {
    use std::net::IpAddr;

    use ::types::{
        Dialled, JournalId, OfficeId, RecordId, RequestId, Timestamp, TrunkId, TrunkState,
    };
    use link::{EmergencyState, Entry, LineStatus, OfficeStatus, Store};

    use super::*;
    use crate::{
        fake_engine::phone,
        types::{new_device_id, new_extension_id},
    };

    /// What an engine can say at most in one text, with what would begin a line in the log.
    fn text() -> Box<str> {
        format!("\n\r\u{2028}{}", "\u{e9}".repeat(100_000)).into()
    }

    fn assert_is_limited(text: &str) {
        assert_eq!(text, format!("   {}", "\u{e9}".repeat(LONGEST_TEXT - 3)));
    }

    fn entry(entry: Entry) -> Event {
        Event::Journal {
            store: Store::Calls,
            seq: 1,
            at: Timestamp::UNIX_EPOCH,
            entry,
        }
    }

    #[test]
    fn every_part_of_the_status_has_a_limit() {
        let address = IpAddr::from([192, 0, 2, 1]);
        let line = LineStatus {
            trunk: TrunkId(1),
            state: TrunkState::Ready,
            since: Timestamp::UNIX_EPOCH,
            calls: 0,
            minutes: 0,
            seen_at: None,
            seen_port: None,
            unlisted: vec![address; 1_000],
            unknown: vec![Dialled::parse("101").unwrap(); 1_000],
            lacks_password: false,
            signed_in_elsewhere: false,
            held_back: false,
            why_failed: Some(text()),
        };
        let office = OfficeStatus {
            office: OfficeId(1),
            emergency: EmergencyState::NoRoute,
        };
        let status = EngineStatus {
            version: text(),
            revision: 1,
            saved: true,
            takes_apps: false,
            takes_messages: false,
            legs: 0,
            emergency_legs: 0,
            memory_kb: 0,
            processor_ms: 0,
            phones: vec![phone(&new_device_id()); 13_000],
            lines: vec![line; 1_000],
            offices: vec![office; 1_000],
            minutes: 0,
            overseas_minutes: 0,
            dropped: vec![(address, 1); 1_000],
            warnings: vec![text(); 1_000],
        };
        let Ok(Event::Status(status)) = limited(Ok(Event::Status(Box::new(status)))) else {
            panic!("it is still a status");
        };
        assert_is_limited(&status.version);
        assert_eq!(status.phones.len(), DEVICES);
        assert_eq!(status.offices.len(), OFFICES);
        assert_eq!(status.dropped.len(), DROPPED_SENDERS_TOLD);
        assert_eq!(status.warnings.len(), WARNINGS_TOLD);
        status
            .warnings
            .iter()
            .for_each(|text| assert_is_limited(text));
        assert_eq!(status.lines.len(), TRUNKS);
        for line in &status.lines {
            assert_eq!(line.unlisted.len(), STRANGE_THINGS_TOLD);
            assert_eq!(line.unknown.len(), STRANGE_THINGS_TOLD);
            assert_is_limited(line.why_failed.as_ref().unwrap());
        }
    }

    #[test]
    fn every_reason_has_a_limit() {
        let broken = Broken {
            row: text(),
            rule: text(),
        };
        let rejected = Event::Rejected {
            revision: 1,
            why: vec![broken; 1_000],
        };
        let Ok(Event::Rejected { why, .. }) = limited(Ok(rejected)) else {
            panic!("it is still a refusal");
        };
        assert_eq!(why.len(), BROKEN_ROWS_TOLD);
        for Broken { row, rule } in &why {
            assert_is_limited(row);
            assert_is_limited(rule);
        }
        let done = Event::Done {
            request: RequestId(1),
            failed: Some(text()),
        };
        let Ok(Event::Done { failed, .. }) = limited(Ok(done)) else {
            panic!("it is still an answer");
        };
        assert_is_limited(&failed.unwrap());
        let hello = Event::Hello {
            protocol: 1,
            formats: vec![1; 1_000],
            database: None,
            revision: 0,
            set_aside: None,
            journal: JournalId::parse(&"a".repeat(32)).unwrap(),
            uses_lines: true,
        };
        let Ok(Event::Hello {
            formats,
            uses_lines,
            ..
        }) = limited(Ok(hello))
        else {
            panic!("it is still a greeting");
        };
        assert_eq!((formats.len(), uses_lines), (FORMATS, true));
        for unreadable in [
            Unreadable::Other { why: text() },
            Unreadable::Site {
                revision: 1,
                why: text(),
            },
        ] {
            let Err(Unreadable::Other { why } | Unreadable::Site { why, .. }) =
                limited(Err(unreadable))
            else {
                panic!("nobody can read it now either");
            };
            assert_is_limited(&why);
        }
    }

    #[test]
    fn only_the_beginning_of_an_entry_that_is_too_long_is_kept() {
        let record = RecordId::parse(&"a".repeat(32)).unwrap();
        let normal = entry(Entry::Rings {
            record,
            extensions: vec![new_extension_id(); 32],
        });
        assert_eq!(limited(Ok(normal.clone())), Ok(normal));

        let rings = Entry::Rings {
            record,
            extensions: vec![new_extension_id(); 6_000],
        };
        let limit = Entry::LimitReached {
            limit: text(),
            device: None,
        };
        for long in [rings, limit] {
            let whole = serde_json::to_string(&long).unwrap();
            let unreadable = Unreadable::Entry {
                store: Store::Calls,
                seq: 1,
                at: Timestamp::UNIX_EPOCH,
                json: whole.as_str().into(),
            };
            for message in [Ok(entry(long)), Err(unreadable)] {
                let Err(Unreadable::Entry { seq, json, .. }) = limited(message) else {
                    panic!("it is kept as it came");
                };
                assert_eq!(seq, 1);
                assert!(json.len() <= LONGEST_ENTRY && json.len() + 4 > LONGEST_ENTRY);
                assert!(whole.starts_with(&*json));
            }
        }
    }
}
