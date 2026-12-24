//! What the engine keeps for its next start: the site in use, the one before it, a small one that is
//! enough for calls to emergency services, and where the phones are. What of it the next start uses
//! depends on how the last ones have ended.

use std::{
    io, mem,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
    time::Duration,
};

use link::{Broken, FORMAT, Site};
use serde::{Deserialize, Serialize};
use tracing::{error, info, warn};
use types::{Now, Registration, Timestamp, limits};

use self::{
    phones::Phones,
    record::{LeavesOut, Named, Record, Trying},
};
use crate::files::{self, Files};

mod phones;
mod record;

/// A site is good once the engine has run with it for this long.
const GOOD_AFTER: Duration = Duration::from_secs(60);
const TRY_AGAIN: Duration = Duration::from_secs(10);
/// So long can an engine come back that writes another format.
const OTHER_FORMATS_STAY: Duration = Duration::from_secs(24 * 60 * 60);
/// Without phones, a site that has failed may be worth another try. The first one comes soon, and
/// the others do not disturb anyone who calls for help.
const FIRST_TRY: Duration = Duration::from_secs(10 * 60);
const NEXT_TRIES: Duration = Duration::from_secs(60 * 60);

const SITES: &str = "sites";
const EMERGENCY: &str = "emergency.json";
const EMERGENCY_ASIDE: &str = "emergency.aside.json";
const RECORD: &str = "starts.json";
/// It came as a message, which does not have to say everything that is written here.
const SITE_BYTES: usize = 2 * limits::APPLY_BYTES;
const RECORD_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Place {
    Current,
    Previous,
}

impl Place {
    /// The newest first.
    const ALL: [Self; 2] = [Self::Current, Self::Previous];

    fn name(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::Previous => "previous",
        }
    }

    fn path(self) -> String {
        format!("{SITES}/{FORMAT}/{}.json", self.name())
    }

    /// For a site that was left out, so that a person can still look at it. There is only the last
    /// one.
    fn aside(self) -> String {
        format!("{SITES}/{FORMAT}/{}.aside.json", self.name())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// The server, or the place where the site of the server is kept.
    Server,
    /// It is itself the one for calls to emergency services.
    Small,
    /// It was left out, and gets another try.
    Aside(Place),
}

struct InUse {
    site: Arc<Site>,
    source: Source,
    /// Of its file.
    sum: Box<str>,
    /// What has to be in its file. `None`: it is there.
    unsaved: Option<Vec<u8>>,
    /// The small one was made of it.
    has_small: bool,
}

impl InUse {
    fn new(site: Arc<Site>) -> Self {
        // It came as JSON, so it can be written as JSON.
        let json = serde_json::to_vec(&*site).unwrap_or_default();
        Self {
            site,
            source: Source::Server,
            sum: files::sum(&json).into(),
            unsaved: Some(json),
            has_small: false,
        }
    }

    fn named(&self) -> Named {
        Named {
            revision: self.site.revision,
            sum: self.sum.clone(),
        }
    }
}

pub struct Kept<F> {
    files: F,
    record: Record,
    /// As it is on the disk. `None`: nobody knows.
    written: Option<Record>,
    leaves_out: LeavesOut,
    /// `None`: there is none, or it is not from here.
    in_use: Option<InUse>,
    /// The other threads may use it any moment.
    about: Option<InUse>,
    /// Since when, counted from the start.
    since: Duration,
    is_good: bool,
    /// Somebody has asked the engine to end. Whatever happens now is no fault of a site.
    is_ending: bool,
    /// When a site of this format was first on the disk, until the others are gone.
    first_saved: Option<Duration>,
    /// When to do again what has failed.
    again: Option<Duration>,
    /// When a site that was left out gets another try.
    try_at: Option<Duration>,
    can_try: bool,
    phones: Phones,
    /// Without a site there are no phones, and that says nothing about where they are.
    has_phones: bool,
}

impl<F: Files> Kept<F> {
    /// This counts as a start. `machine` says which start of the machine it belongs to, if anyone
    /// knows.
    pub fn open(files: F, machine: Option<Box<str>>) -> Self {
        let read = files::read_json(&files, RECORD, RECORD_BYTES);
        let written = read.unwrap_or_else(|error| {
            warn!(file = RECORD, %error, "a file on the disk cannot be read");
            None
        });
        let mut record: Record = written.clone().unwrap_or_default();
        let leaves_out = record.begin(machine);
        let mut kept = Self {
            files,
            record,
            written,
            leaves_out,
            in_use: None,
            about: None,
            since: Duration::ZERO,
            is_good: false,
            is_ending: false,
            first_saved: None,
            again: None,
            try_at: None,
            can_try: false,
            phones: Phones::default(),
            has_phones: true,
        };
        // Before anything else is read, because that can be what the engine fails with.
        kept.catch_up(Duration::ZERO);
        if leaves_out != LeavesOut::Nothing {
            warn!("the engine has failed again and again, so its phones have to sign in again");
            if let Err(error) = Phones::leave_out(&kept.files) {
                warn!(%error, "what is known about the phones stays where it is");
            }
        }
        kept
    }

    pub fn files(&self) -> &F {
        &self.files
    }

    /// The best site that is there, to begin with.
    pub fn choose(&mut self) -> Option<Arc<Site>> {
        self.in_use = self.find();
        self.record.is_reading = false;
        // Whatever was to be tried is found by now, or gone.
        self.note_risk();
        let source = self.in_use.as_ref().map(|in_use| in_use.source);
        if matches!(source, None | Some(Source::Small)) {
            self.has_phones = false;
            let has_tried = self.record.has_tried;
            let first = if has_tried { NEXT_TRIES } else { FIRST_TRY };
            self.try_at = (!self.record.left_out.is_empty()).then_some(first);
        } else {
            self.first_saved = Some(Duration::ZERO);
        }
        self.catch_up(Duration::ZERO);
        let in_use = self.in_use.as_ref()?;
        Some(Arc::clone(&in_use.site))
    }

    fn find(&mut self) -> Option<InUse> {
        if self.leaves_out == LeavesOut::Everything {
            error!("the engine fails while it reads its sites, so this time it reads none");
            return None;
        }
        for place in Place::ALL {
            let Some(found) = self.read_site(&place.path(), Source::Server) else {
                continue;
            };
            if !self.record.is_left_out(&found.sum) {
                if mem::take(&mut self.leaves_out) != LeavesOut::TheBest {
                    return Some(found);
                }
                self.record.set_aside(found.named());
                // First, so that the next start knows it even if the power fails now.
                self.catch_up(Duration::ZERO);
            }
            let revision = found.site.revision;
            warn!(
                revision,
                "the engine has failed with this site, and goes on without it"
            );
            self.set_aside(&place.path(), &place.aside());
        }
        if let Some(Trying::Again(place)) = self.record.trying
            && let Some(found) = self.read_left_out(place)
        {
            let revision = found.site.revision;
            info!(
                revision,
                "trying a site again that the engine has failed with"
            );
            return Some(found);
        }
        if mem::take(&mut self.leaves_out) == LeavesOut::TheBest {
            warn!("the engine has failed with the small site too, and goes on without any");
            self.set_aside(EMERGENCY, EMERGENCY_ASIDE);
        }
        self.read_site(EMERGENCY, Source::Small)
    }

    fn set_aside(&self, path: &str, aside: &str) {
        if let Err(error) = files::rename(&self.files, path, aside) {
            warn!(file = path, %error, "a file on the disk stays where it is");
        }
    }

    fn read_left_out(&self, place: Place) -> Option<InUse> {
        let found = self.read_site(&place.aside(), Source::Aside(place))?;
        // It can be one of long ago, which has phones that nobody uses any more.
        self.record.is_left_out(&found.sum).then_some(found)
    }

    fn read_site(&self, path: &str, source: Source) -> Option<InUse> {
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
            Ok(Some(InUse {
                site: Arc::new(site),
                source,
                sum: files::sum(&json).into(),
                unsaved: None,
                has_small: false,
            }))
        };
        // There is another one, which may be easier to read.
        let read = catch_unwind(AssertUnwindSafe(read));
        let read = read.unwrap_or_else(|_| Err(io::Error::other("the engine fails with it")));
        read.unwrap_or_else(|error| {
            error!(file = path, %error, "a site on the disk cannot be used");
            None
        })
    }

    /// The other threads are about to use this one. If the engine fails with it at once, the next
    /// start must not use it. Without a disk that works, nobody can know.
    pub fn announce(&mut self, site: Arc<Site>) {
        let about = InUse::new(site);
        if self.record.good.as_ref() != Some(&about.sum) {
            self.mark(Trying::New(about.named()));
        }
        self.about = Some(about);
    }

    /// The best one of those that were left out, announced like one of the server.
    pub fn try_again(&mut self, now: Duration) -> Option<Arc<Site>> {
        if !mem::take(&mut self.can_try) {
            return None;
        }
        self.try_at = Some(now.saturating_add(NEXT_TRIES));
        self.record.has_tried = true;
        let find = |place| Some((place, self.read_left_out(place)?));
        let (place, about) = Place::ALL.into_iter().find_map(find)?;
        // Otherwise the engine could fail with it every time.
        if !self.mark(Trying::Again(place)) {
            return None;
        }
        let site = Arc::clone(&about.site);
        self.about = Some(about);
        Some(site)
    }

    /// Whether the next start will know of it.
    fn mark(&mut self, trying: Trying) -> bool {
        let before = self.record.clone();
        self.record.trying = Some(trying);
        self.record.at_risk = !self.is_ending;
        let saved = self.save_record();
        if let Err(error) = &saved {
            warn!(%error, "a new site is used without a note on the disk");
            // Nobody writes it later, when the site is good.
            self.record = before;
        }
        saved.is_ok()
    }

    /// The other threads did not take what was announced.
    pub fn take_back(&mut self, now: Duration) {
        self.about = None;
        self.note_risk();
        self.catch_up(now);
    }

    /// The whole engine uses this one now.
    pub fn uses(&mut self, now: Duration, site: Arc<Site>) {
        let about = self.about.take();
        let about = about.filter(|about| Arc::ptr_eq(&about.site, &site));
        let in_use = about.unwrap_or_else(|| InUse::new(site));
        if in_use.source == Source::Server {
            self.record.take(&in_use.sum);
        }
        self.in_use = Some(in_use);
        self.since = now;
        self.is_good = false;
        self.has_phones = true;
        self.try_at = None;
        self.can_try = false;
        // The note about a new one goes, also if it could not be saved. A site that works must not
        // be set aside after a fault of next week.
        self.note_risk();
        self.catch_up(now);
    }

    /// What the next start has to know if the engine fails now.
    fn note_risk(&mut self) {
        self.record.at_risk = !self.is_good && !self.is_ending;
        let source = self.in_use.as_ref().map(|in_use| in_use.source);
        self.record.trying = match source {
            Some(Source::Aside(place)) => Some(Trying::Again(place)),
            _ => None,
        };
    }

    /// Where the last engine has seen phones.
    pub fn read_phones(&self, now: Timestamp) -> Vec<Registration> {
        Phones::read(&self.files, now).unwrap_or_else(|error| {
            warn!(%error, "nobody knows where the phones are, so they have to sign in again");
            Vec::new()
        })
    }

    /// Where the phones are now.
    pub fn set_phones(&mut self, now: Now, phones: Vec<Registration>) {
        if self.has_phones {
            self.phones.set(now, phones, self.is_ending);
        }
        if self.phones.has_unsaved() && self.again.is_none() {
            self.catch_up(now.since_start);
        }
    }

    pub fn end(&mut self, now: Duration) {
        self.is_ending = true;
        self.record.at_risk = false;
        self.catch_up(now);
    }

    /// The site in use, if the next start would find it.
    pub fn saved(&self) -> Option<&Arc<Site>> {
        let in_use = self.in_use.as_ref()?;
        in_use.unsaved.is_none().then_some(&in_use.site)
    }

    /// The last site of the server that the engine has failed with. It ends when that one or a
    /// later one is good. The server knows only its number, so it also ends when another one with
    /// that number is in use.
    pub fn failed_with(&self) -> Option<u64> {
        let failed = self.record.set_aside.as_ref()?;
        let in_use = self.in_use.as_ref().map(InUse::named);
        let is_another = |it: Named| it.revision == failed.revision && it.sum != failed.sum;
        (!in_use.is_some_and(is_another)).then_some(failed.revision)
    }

    /// Whether it is time for `try_again`, once there is no call.
    pub fn can_try(&self) -> bool {
        self.can_try
    }

    /// When the site in use will be good. Not while another one may take its place.
    fn good_at(&self) -> Option<Duration> {
        let is_open = !self.is_good && self.about.is_none();
        is_open.then(|| self.since.saturating_add(GOOD_AFTER))
    }

    /// When to call `due`, counted from the start.
    pub fn next_due(&self) -> Option<Duration> {
        let first_saved = self.first_saved;
        let others = first_saved.map(|first| first.saturating_add(OTHER_FORMATS_STAY));
        let try_at = self.try_at.filter(|_| !self.can_try);
        let all = [self.good_at(), others, self.again, try_at];
        all.into_iter().flatten().min()
    }

    pub fn due(&mut self, now: Duration) {
        let has_come = |time: Duration| time <= now;
        if self.good_at().is_some_and(has_come) {
            self.is_good = true;
            self.record.at_risk = false;
            self.record.failures = 0;
            self.catch_up(now);
        }
        if self.again.is_some_and(has_come) {
            self.catch_up(now);
        }
        if self.try_at.is_some_and(has_come) {
            self.can_try = true;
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
            self.trust(),
            self.save_site(now),
            self.save_small(),
            self.save_record(),
            self.phones.save(&self.files),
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

    /// A good site that was left out is not left out any more.
    fn trust(&mut self) -> io::Result<()> {
        let is_whole = |in_use: &&mut InUse| in_use.source != Source::Small;
        let in_use = self.in_use.as_mut().filter(is_whole);
        let Some(in_use) = in_use.filter(|_| self.is_good) else {
            return Ok(());
        };
        if let Source::Aside(place) = in_use.source {
            files::rename(&self.files, &place.aside(), &place.path())?;
            in_use.source = Source::Server;
        }
        self.record.trust(&in_use.sum);
        Ok(())
    }

    fn save_site(&mut self, now: Duration) -> io::Result<()> {
        let Some(in_use) = &mut self.in_use else {
            return Ok(());
        };
        let Some(json) = &in_use.unsaved else {
            return Ok(());
        };
        let current = Place::Current.path();
        // One that was not good yet is lost. So after two changes at once, the last good site is
        // still there. What cannot be read was not good either.
        if let Ok(Some(old)) = files::read(&self.files, &current, SITE_BYTES)
            && old != *json
            && self.record.good.as_deref() == Some(&*files::sum(&old))
        {
            files::replace(&self.files, &Place::Previous.path(), &old)?;
        }
        files::replace(&self.files, &current, json)?;
        in_use.unsaved = None;
        self.first_saved.get_or_insert(now);
        Ok(())
    }

    /// The last net must not have the fault of a site that is not good. But any is better than none.
    fn save_small(&mut self) -> io::Result<()> {
        let is_done = |in_use: &&InUse| in_use.source == Source::Small || in_use.has_small;
        let Some(in_use) = self.in_use.as_ref().filter(|in_use| !is_done(in_use)) else {
            return Ok(());
        };
        let has_to_wait = || !self.is_good && self.read_site(EMERGENCY, Source::Small).is_some();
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
            && self.is_good
            && in_use.unsaved.is_none()
            && in_use.source == Source::Server
        {
            self.record.good = Some(in_use.sum.clone());
        }
        if self.written.as_ref() != Some(&self.record) {
            // If it fails, either of them can be there.
            self.written = None;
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
            let name = name.strip_suffix(".json").unwrap_or_default();
            let name = name.strip_suffix(".aside").unwrap_or(name);
            if Place::ALL.iter().any(|place| place.name() == name) {
                self.files.remove(&format!("{folder}/{file}"))?;
            }
        }
        self.files.remove_folder(folder)
    }
}

#[cfg(test)]
mod tests;
