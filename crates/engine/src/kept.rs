//! What the engine keeps of its sites: the one in use, the one before it, and a small one that is
//! enough for calls to emergency services.

use std::{io, sync::Arc, time::Duration};

use link::{Broken, FORMAT, Site};
use serde::{Deserialize, Serialize};
use tracing::{error, info, warn};
use types::limits;

use crate::files::{self, Files};

/// A site is good once the engine has run with it for this long.
const GOOD_AFTER: Duration = Duration::from_secs(60);
const TRY_AGAIN: Duration = Duration::from_secs(10);
/// So long can an engine come back that writes another format.
const OTHER_FORMATS_STAY: Duration = Duration::from_secs(24 * 60 * 60);

const SITES: &str = "sites";
const EMERGENCY: &str = "emergency.json";
const RECORD: &str = "starts.json";
/// It came as a message, which does not have to say everything that is written here.
const SITE_BYTES: usize = 2 * limits::APPLY_BYTES;
const RECORD_BYTES: usize = 64 * 1024;

/// What is written down about the sites. A newer engine can say more in it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Record {
    /// The sum of the last site that was good.
    good: Option<Box<str>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Current,
    Previous,
}

impl Place {
    fn path(self) -> String {
        let name = match self {
            Self::Current => "current",
            Self::Previous => "previous",
        };
        format!("{SITES}/{FORMAT}/{name}.json")
    }
}

struct InUse {
    site: Arc<Site>,
    /// Of the file that it is in. `None`: it is not on the disk.
    sum: Option<Box<str>>,
    /// It is itself the one for calls to emergency services.
    is_small: bool,
    /// The small one was made of it.
    has_small: bool,
}

pub struct Kept<F> {
    files: F,
    record: Record,
    /// As it is on the disk. `None`: nobody knows.
    written: Option<Record>,
    /// `None`: there is none, or it is not from here.
    in_use: Option<InUse>,
    /// Since when, counted from the start.
    since: Duration,
    is_good: bool,
    /// When a site of this format was first on the disk, until the others are gone.
    first_saved: Option<Duration>,
    /// When to do again what has failed.
    again: Option<Duration>,
}

impl<F: Files> Kept<F> {
    pub fn open(files: F) -> Self {
        let record = files::read_json(&files, RECORD, RECORD_BYTES);
        let record = record.unwrap_or_else(|error| {
            warn!(file = RECORD, %error, "a file on the disk cannot be read");
            None
        });
        Self {
            files,
            written: record.clone(),
            record: record.unwrap_or_default(),
            in_use: None,
            since: Duration::ZERO,
            is_good: false,
            first_saved: None,
            again: None,
        }
    }

    /// The best site that is there, to begin with.
    pub fn choose(&mut self) -> Option<Arc<Site>> {
        let mut places = [Place::Current, Place::Previous].into_iter();
        let found = places.find_map(|place| self.read_site(&place.path()));
        if found.is_some() {
            self.first_saved = Some(Duration::ZERO);
        }
        let small = || {
            let is_small = true;
            let small = self.read_site(EMERGENCY)?;
            Some(InUse { is_small, ..small })
        };
        self.in_use = found.or_else(small);
        let in_use = self.in_use.as_ref()?;
        Some(Arc::clone(&in_use.site))
    }

    fn read_site(&self, path: &str) -> Option<InUse> {
        let read = || -> io::Result<Option<InUse>> {
            let Some(json) = files::read(&self.files, path, SITE_BYTES)? else {
                return Ok(None);
            };
            let site: Site = serde_json::from_slice(&json)
                .map_err(|error| io::Error::other(link::explain(&error)))?;
            link::check(&site).map_err(|broken| {
                let first = broken.first();
                let first = first.map(|Broken { row, rule }| format!("{row}: {rule}"));
                io::Error::other(first.unwrap_or_default())
            })?;
            let (site, sum) = (Arc::new(site), Some(files::sum(&json).into()));
            Ok(Some(InUse {
                site,
                sum,
                is_small: false,
                has_small: false,
            }))
        };
        read().unwrap_or_else(|error| {
            error!(file = path, %error, "a site on the disk cannot be used");
            None
        })
    }

    /// The whole engine uses this one now.
    pub fn uses(&mut self, now: Duration, site: Arc<Site>) {
        self.in_use = Some(InUse {
            site,
            sum: None,
            is_small: false,
            has_small: false,
        });
        self.since = now;
        self.is_good = false;
        self.catch_up(now);
    }

    /// The site in use, if the next start would find it.
    pub fn saved(&self) -> Option<&Arc<Site>> {
        let in_use = self.in_use.as_ref()?;
        in_use.sum.as_ref().map(|_| &in_use.site)
    }

    /// When to call `due`, counted from the start.
    pub fn next_due(&self) -> Option<Duration> {
        let good = (!self.is_good).then(|| self.since.saturating_add(GOOD_AFTER));
        let first_saved = self.first_saved;
        let others = first_saved.map(|first| first.saturating_add(OTHER_FORMATS_STAY));
        [good, others, self.again].into_iter().flatten().min()
    }

    pub fn due(&mut self, now: Duration) {
        let has_come = |time: Duration| time <= now;
        if !self.is_good && has_come(self.since.saturating_add(GOOD_AFTER)) {
            self.is_good = true;
            self.catch_up(now);
        }
        if self.again.is_some_and(has_come) {
            self.catch_up(now);
        }
        if let Some(first) = self.first_saved
            && has_come(first.saturating_add(OTHER_FORMATS_STAY))
        {
            self.first_saved = None;
            self.remove_other_formats();
        }
    }

    /// Writes everything that is not on the disk yet.
    fn catch_up(&mut self, now: Duration) {
        let results = [
            self.save_site(now),
            self.save_small(),
            self.save_record(),
        ];
        let failed = results.into_iter().find_map(Result::err);
        match &failed {
            Some(error) if self.again.is_none() => {
                error!(%error, "the engine cannot write to its disk. It tries again");
            }
            None if self.again.is_some() => info!("everything is on the disk again"),
            _ => {}
        }
        self.again = failed.map(|_| now.saturating_add(TRY_AGAIN));
    }

    fn save_site(&mut self, now: Duration) -> io::Result<()> {
        let Some(in_use) = self.in_use.as_mut().filter(|it| it.sum.is_none()) else {
            return Ok(());
        };
        let json = serde_json::to_vec(&*in_use.site)?;
        let current = Place::Current.path();
        // One that was not good yet is lost. So after two changes at once, the last good site is
        // still there. What cannot be read was not good either.
        if let Ok(Some(old)) = files::read(&self.files, &current, SITE_BYTES)
            && old != json
            && self.record.good.as_deref() == Some(&*files::sum(&old))
        {
            files::replace(&self.files, &Place::Previous.path(), &old)?;
        }
        files::replace(&self.files, &current, &json)?;
        in_use.sum = Some(files::sum(&json).into());
        self.first_saved.get_or_insert(now);
        Ok(())
    }

    /// The last net must not have the fault of a site that is not good. But any is better than none.
    fn save_small(&mut self) -> io::Result<()> {
        let Some(in_use) = self.in_use.as_ref().filter(|it| !it.is_small && !it.has_small) else {
            return Ok(());
        };
        let has_to_wait = || !self.is_good && self.read_site(EMERGENCY).is_some();
        if in_use.site.trunks.is_empty() || has_to_wait() {
            return Ok(());
        }
        let json = serde_json::to_vec(&in_use.site.for_emergency())?;
        let old = files::read(&self.files, EMERGENCY, SITE_BYTES);
        if !old.is_ok_and(|old| old.as_ref() == Some(&json)) {
            files::replace(&self.files, EMERGENCY, &json)?;
        }
        if let Some(in_use) = &mut self.in_use {
            in_use.has_small = self.is_good;
        }
        Ok(())
    }

    fn save_record(&mut self) -> io::Result<()> {
        if let Some(in_use) = &self.in_use
            && let Some(sum) = &in_use.sum
            && self.is_good
            && !in_use.is_small
        {
            self.record.good = Some(sum.clone());
        }
        if self.written.as_ref() != Some(&self.record) {
            files::replace_json(&self.files, RECORD, &self.record)?;
            self.written = Some(self.record.clone());
        }
        Ok(())
    }

    fn remove_other_formats(&self) {
        let folders = self.files.names(SITES).unwrap_or_default();
        let is_other = |name: &&String| name.parse().is_ok_and(|format: u16| format != FORMAT);
        for folder in folders.iter().filter(is_other) {
            match self.remove_format(&format!("{SITES}/{folder}")) {
                Ok(()) => info!(%folder, "removed the sites of another format"),
                Err(error) => warn!(%folder, %error, "sites of another format stay"),
            }
        }
    }

    /// Nobody deletes what is not ours, so the folder stays if there is something else in it.
    fn remove_format(&self, folder: &str) -> io::Result<()> {
        for file in self.files.names(folder)? {
            let name = file.strip_suffix(".new").unwrap_or(&file);
            if ["current.json", "previous.json"].contains(&name) {
                self.files.remove(&format!("{folder}/{file}"))?;
            }
        }
        self.files.remove_folder(folder)
    }
}

#[cfg(test)]
mod tests;
