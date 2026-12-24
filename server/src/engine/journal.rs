//! Saves what the engine writes down about calls.
//!
//! An entry and its number go into the database together, and only then the engine hears that it can
//! forget the entry. So wherever one of the two stops, what was not saved comes again, and nothing
//! is saved twice.

use std::mem;

use ::types::JournalId;
use link::{Event, Store, Unreadable};
use tokio::time::Instant;

use super::Worker;
use crate::db::JournalEntry;

/// Of an entry that this server cannot read. No real one is so long.
const LONGEST: usize = 2_000;

/// What has come of the journal on this connection.
pub(super) struct Incoming {
    journal: JournalId,
    /// Not saved yet.
    entries: Vec<JournalEntry>,
    /// Saved, and the engine has not heard that yet. At most one number for each store.
    pub(super) saved: Vec<(Store, u64)>,
    /// Some could not be saved, and the connection ends then, so that they come again. Until then
    /// nothing else is saved: the engine would hear that it can forget everything before it.
    pub(super) ends: Option<Instant>,
}

impl Incoming {
    pub(super) fn new(journal: JournalId) -> Self {
        Self {
            journal,
            entries: Vec::new(),
            saved: Vec::new(),
            ends: None,
        }
    }

    /// Gives back a message that is about something else.
    pub(super) fn add(
        &mut self,
        message: Result<Event, Unreadable>,
    ) -> Option<Result<Event, Unreadable>> {
        let (store, seq, at, entry) = match message {
            Ok(Event::Journal {
                store,
                seq,
                at,
                entry,
            }) => (store, seq, at, Ok(entry)),
            Err(Unreadable::Entry {
                store,
                seq,
                at,
                json,
            }) => {
                let json: String = json.chars().take(LONGEST).collect();
                (store, seq, at, Err(json.into()))
            }
            other => return Some(other),
        };
        if self.ends.is_none() {
            self.entries.push(JournalEntry {
                store,
                seq,
                at,
                entry,
            });
        }
        None
    }

    /// Those that came together are saved together. More is read only after that, so there are never
    /// many of them, and the engine has to wait when the disk is slow.
    pub(super) fn is_due(&self, has_more: bool) -> bool {
        !self.entries.is_empty() && !has_more
    }
}

impl Worker {
    pub(super) async fn save_journal(&mut self, incoming: &mut Incoming) {
        let entries = mem::take(&mut incoming.entries);
        let saved = self.db.save_journal(incoming.journal, &entries).await;
        self.progress.send_if_modified(|progress| {
            mem::replace(&mut progress.journal_fails, saved.is_err()) != saved.is_err()
        });
        match saved {
            Ok(saved) => {
                for (store, last) in saved {
                    incoming.saved.retain(|(known, _)| *known != store);
                    incoming.saved.push((store, last));
                }
            }
            Err(error) => {
                incoming.ends = Some(Instant::now() + self.timing.journal_again);
                self.complaints.add(&format!(
                    "what the call engine has written down could not be saved: {error}"
                ));
            }
        }
    }
}
