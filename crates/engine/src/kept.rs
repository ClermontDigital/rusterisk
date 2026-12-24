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
/// So long can a person look at a site that was left out, once it is of no more use to the engine.
/// It holds digests of phones that may have been removed.
const ASIDES_STAY: Duration = Duration::from_secs(24 * 60 * 60);
/// Without phones, a site that has failed may be worth another try. The first one comes soon, and
/// the others do not disturb anyone who calls for help.
const FIRST_TRY: Duration = Duration::from_secs(10 * 60);
const NEXT_TRIES: Duration = Duration::from_secs(60 * 60);

const SITES: &str = "sites";
const EMERGENCY: &str = "emergency.json";
const EMERGENCY_ASIDE: &str = "emergency.aside.json";
const RECORD: &str = "starts.json";
const RELEASE: &str = env!("CARGO_PKG_VERSION");
/// It came as a message, which does not have to say everything that is written here.
const SITE_BYTES: usize = 2 * limits::APPLY_BYTES;
const RECORD_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Place {
    Current,
    Previous,
    /// Only for calls to emergency services.
    Small,
}

impl Place {
    /// The newest first.
    const WHOLE: [Self; 2] = [Self::Current, Self::Previous];
    const ALL: [Self; 3] = [Self::Current, Self::Previous, Self::Small];

    fn name(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::Previous => "previous",
            Self::Small => "emergency",
        }
    }

    fn path(self) -> String {
        match self {
            Self::Small => EMERGENCY.into(),
            _ => format!("{SITES}/{FORMAT}/{}.json", self.name()),
        }
    }

    /// For a site that was left out, so that a person can still look at it. There is only the last
    /// one.
    fn aside(self) -> String {
        match self {
            Self::Small => EMERGENCY_ASIDE.into(),
            _ => format!("{SITES}/{FORMAT}/{}.aside.json", self.name()),
        }
    }

    /// The one to try when the engine has failed with this one.
    fn next(self) -> Option<Self> {
        match self {
            Self::Current => Some(Self::Previous),
            Self::Previous => Some(Self::Small),
            Self::Small => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// The server, or the place where the site of the server is kept.
    Server,
    /// The small one in its place.
    Small,
    /// It gets another try, from the place for those that were left out or from its own.
    Again { place: Place, is_aside: bool },
}

#[derive(Clone)]
struct InUse {
    site: Arc<Site>,
    source: Source,
    /// Of its file.
    sum: Box<str>,
    /// What has to be in its file. `None`: it is there.
    unsaved: Option<Vec<u8>>,
    /// The small one was made of it.
    has_small: bool,
    /// The first rule that it breaks, and where. Another release can have written it.
    breaks: Option<Box<str>>,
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
            breaks: None,
        }
    }

    /// Whether it is only for calls to emergency services.
    fn is_small(&self) -> bool {
        let Source::Again { place, .. } = self.source else {
            return self.source == Source::Small;
        };
        place == Place::Small
    }

    fn is_on_trial(&self) -> bool {
        matches!(self.source, Source::Again { .. })
    }

    fn named(&self) -> Named {
        Named {
            revision: self.site.revision,
            sum: self.sum.clone(),
        }
    }
}

/// Everything that was left out at some time.
fn asides() -> [String; 4] {
    let [current, previous, small] = Place::ALL.map(Place::aside);
    [current, previous, small, phones::FILE_ASIDE.into()]
}

pub struct Kept<F> {
    files: F,
    /// What the clock said when the engine started.
    started: Timestamp,
    record: Record,
    /// As it is on the disk. `None`: nobody knows.
    written: Option<Record>,
    leaves_out: LeavesOut,
    /// Whether the next start should know how this one has ended.
    counts: bool,
    /// `None`: there is none, or it is not from here.
    in_use: Option<InUse>,
    /// The other threads may use it any moment.
    about: Option<InUse>,
    /// It was found when nobody waited for it any more.
    late: Option<InUse>,
    /// Since when, counted from the start.
    since: Duration,
    is_good: bool,
    /// Somebody has asked the engine to end. Whatever happens now is no fault of a site.
    is_ending: bool,
    /// When a site of this format was first on the disk, until the others are gone.
    first_saved: Option<Duration>,
    /// Whether there are files that were left out.
    has_asides: bool,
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
    pub fn open(files: F, machine: Option<Box<str>>, now: Now) -> Self {
        let mut kept = Self::open_uncounted(files, now);
        kept.counts = true;
        kept.leaves_out = kept.record.begin(machine, RELEASE, now.wall);
        // Before anything else is read, because that can be what the engine fails with.
        kept.catch_up(Duration::ZERO);
        if kept.leaves_out != LeavesOut::Nothing {
            warn!("the engine has failed again and again, so its phones have to sign in again");
            kept.record.asides_go_at = None;
            if let Err(error) = Phones::leave_out(&kept.files) {
                warn!(%error, "what is known about the phones stays where it is");
            }
        }
        kept
    }

    /// For tests in which neither the machine nor the time matters.
    #[cfg(test)]
    pub fn open_somewhere(files: F) -> Self {
        let now = Now {
            since_start: Duration::ZERO,
            wall: Timestamp::UNIX_EPOCH,
        };
        Self::open(files, None, now)
    }

    /// For an engine that has its site from elsewhere. If it fails, nothing here is to blame, until
    /// the server has sent a site.
    pub fn open_uncounted(files: F, now: Now) -> Self {
        let read = files::read_json(&files, RECORD, RECORD_BYTES);
        let written: Option<Record> = read.unwrap_or_else(|error| {
            warn!(file = RECORD, %error, "a file on the disk cannot be read");
            None
        });
        let started = now.wall.checked_sub(now.since_start);
        Self {
            files,
            started: started.unwrap_or(now.wall),
            record: written.clone().unwrap_or_default(),
            written,
            leaves_out: LeavesOut::Nothing,
            counts: false,
            in_use: None,
            about: None,
            late: None,
            since: Duration::ZERO,
            is_good: false,
            is_ending: false,
            first_saved: None,
            has_asides: false,
            again: None,
            try_at: None,
            can_try: false,
            phones: Phones::default(),
            has_phones: true,
        }
    }

    pub fn files(&self) -> &F {
        &self.files
    }

    /// The engine has failed while it was reading, so it leaves out what it can.
    pub fn reads_nothing(&self) -> bool {
        self.record.reads_nothing
    }

    /// The best site that is there, to begin with.
    pub fn choose(&mut self) -> Option<Arc<Site>> {
        self.in_use = self.find();
        self.plan(Duration::ZERO);
        self.first_saved = self.has_phones.then_some(Duration::ZERO);
        self.has_asides = asides().iter().any(|path| self.has_file(path));
        self.record.is_reading = false;
        self.catch_up(Duration::ZERO);
        let in_use = self.in_use.as_ref()?;
        Some(Arc::clone(&in_use.site))
    }

    /// The disk was so slow that the engine has begun without what `choose` has found. Unless the
    /// server brings a site, `try_again` gives this one.
    pub fn came_too_late(&mut self, now: Duration) {
        let Some(found) = self.in_use.take() else {
            return;
        };
        self.late = Some(found);
        // The note about this start stays, because soon this site is in use after all.
        self.since = now;
        self.has_phones = false;
        self.try_at = None;
        self.can_try = true;
    }

    fn find(&mut self) -> Option<InUse> {
        let again = match self.record.trying {
            Some(Trying::Again(place)) => Some(place),
            _ => None,
        };
        let mut place = again;
        while let Some(whole) = place.filter(|place| *place != Place::Small) {
            let found = self.read_again(whole);
            if whole == Place::Current {
                self.record.tries(found.as_ref().map(|it| &*it.sum));
            }
            if found.is_some() {
                return found;
            }
            place = whole.next();
        }
        let small_again = |kept: &Self| again.and_then(|_| kept.read_again(Place::Small));
        if self.record.reads_nothing {
            error!("the engine fails while it reads its sites, so it leaves out what it can");
            return small_again(self);
        }
        for place in Place::WHOLE {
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
            self.set_aside(place);
        }
        if mem::take(&mut self.leaves_out) == LeavesOut::TheBest {
            warn!("the engine has failed with the small site too, and goes on without any");
            self.set_aside(Place::Small);
            self.record.has_tried_small = false;
        }
        let small = self.read_site(EMERGENCY, Source::Small);
        small.or_else(|| small_again(self))
    }

    fn set_aside(&mut self, place: Place) {
        self.record.asides_go_at = None;
        let path = place.path();
        if let Err(error) = files::rename(&self.files, &path, &place.aside()) {
            warn!(file = path, %error, "a file on the disk stays where it is");
        }
    }

    fn has_file(&self, path: &str) -> bool {
        let (folder, file) = path.rsplit_once('/').unwrap_or(("", path));
        let names = self.files.names(folder).unwrap_or_default();
        names.iter().any(|name| name == file)
    }

    /// What was left out of this place, or could not even be read.
    fn read_again(&self, place: Place) -> Option<InUse> {
        let read = |path: &str, is_aside| {
            let found = self.read_site(path, Source::Again { place, is_aside })?;
            // A whole one can be of long ago, with phones that nobody uses any more.
            let is_known = |sum: &str| place == Place::Small || self.record.is_left_out(sum);
            (!is_aside || is_known(&found.sum)).then_some(found)
        };
        // Then nothing was put aside.
        let there = self.record.reads_nothing;
        let there = there.then(|| read(&place.path(), false)).flatten();
        let found = there.or_else(|| read(&place.aside(), true))?;
        let revision = found.site.revision;
        info!(
            revision,
            "trying a site again that the engine has failed with"
        );
        Some(found)
    }

    fn read_site(&self, path: &str, source: Source) -> Option<InUse> {
        let read = || -> io::Result<Option<InUse>> {
            let Some(json) = files::read(&self.files, path, SITE_BYTES)? else {
                return Ok(None);
            };
            let site: Site = serde_json::from_slice(&json)
                .map_err(|error| io::Error::other(link::explain(&error)))?;
            // The engine has written it itself, and an earlier release can have had other rules.
            // Without this one there may be no phones at all.
            let broken = link::check(&site).err().unwrap_or_default();
            let first = broken.into_iter().next();
            let breaks = first.map(|Broken { row, rule }| format!("{row}: {rule}"));
            if let Some(rule) = &breaks {
                warn!(
                    file = path,
                    %rule,
                    "a site on the disk breaks a rule, and is used all the same"
                );
            }
            Ok(Some(InUse {
                site: Arc::new(site),
                source,
                sum: files::sum(&json).into(),
                unsaved: None,
                has_small: false,
                breaks: breaks.map(Into::into),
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

    /// Whether there may be a small site to try again. If it never had a line, there is none.
    fn has_small_again(&self) -> bool {
        let may_be_there = || self.record.reads_nothing || self.has_file(EMERGENCY_ASIDE);
        self.in_use.is_none() && may_be_there()
    }

    /// Without phones, a site that has failed may work now.
    fn plan(&mut self, now: Duration) {
        self.has_phones = self.in_use.as_ref().is_some_and(|it| !it.is_small());
        self.can_try = false;
        let has_small = self.has_small_again();
        let has_whole = self.record.reads_nothing || !self.record.left_out.is_empty();
        let wait = if self.has_phones || !(has_small || has_whole) {
            None
        } else if has_small && !self.record.has_tried_small {
            // Nobody can call for help until then.
            Some(GOOD_AFTER)
        } else if has_whole && !self.record.has_tried {
            Some(FIRST_TRY)
        } else {
            Some(NEXT_TRIES)
        };
        self.try_at = wait.map(|wait| now.saturating_add(wait));
    }

    /// The best one of those that were left out, announced like one of the server.
    pub fn try_again(&mut self, now: Duration) -> Option<Arc<Site>> {
        if !mem::take(&mut self.can_try) {
            return None;
        }
        if let Some(late) = self.late.clone() {
            return Some(self.offer(late));
        }
        let has_none = self.in_use.is_none();
        let is_first = self.has_small_again() && !self.record.has_tried_small;
        self.record.has_tried_small |= has_none;
        self.record.has_tried |= !is_first;
        self.plan(now);
        let mut next = Some(if is_first {
            Place::Small
        } else {
            Place::Current
        });
        while let Some(place) = next {
            // First, because the engine can also fail while it reads. Without a note, it could fail
            // with it every time.
            let is_in_use = place == Place::Small && !has_none;
            if is_in_use || !self.mark(Trying::Again(place)) {
                break;
            }
            if let Some(found) = self.read_again(place) {
                return Some(self.offer(found));
            }
            next = place.next();
        }
        self.catch_up(now);
        None
    }

    fn offer(&mut self, about: InUse) -> Arc<Site> {
        let site = Arc::clone(&about.site);
        self.about = Some(about);
        site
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
        self.can_try |= self.late.is_some();
        self.catch_up(now);
    }

    /// The whole engine uses this one now.
    pub fn uses(&mut self, now: Duration, site: Arc<Site>) {
        let about = self.about.take();
        let about = about.filter(|about| Arc::ptr_eq(&about.site, &site));
        let in_use = about.unwrap_or_else(|| InUse::new(site));
        let is_new = in_use.unsaved.is_some();
        if is_new {
            self.record.take(&in_use.sum);
        }
        self.in_use = Some(in_use);
        self.late = None;
        self.since = now;
        self.is_good = false;
        self.counts = true;
        self.record.is_running = !self.is_ending;
        self.record.is_reading = false;
        self.plan(now);
        if !is_new && self.has_phones {
            self.first_saved.get_or_insert(now);
        }
        self.catch_up(now);
    }

    /// What the next start has to know if the engine fails now.
    fn note_risk(&mut self) {
        if !self.counts || self.record.is_reading || self.about.is_some() {
            return;
        }
        self.record.at_risk = !self.is_good && !self.is_ending;
        let good = &self.record.good;
        self.record.trying = self.in_use.as_ref().and_then(|in_use| match in_use.source {
            Source::Again { place, .. } => Some(Trying::Again(place)),
            // It is the only one that the next start reads.
            Source::Small if self.record.reads_nothing => Some(Trying::Again(Place::Small)),
            // The next start does not find it, and would blame the one that it finds. Once this one
            // is good, a fault of next week is none of its own.
            Source::Server if in_use.unsaved.is_some() && !self.is_good => {
                (good.as_ref() != Some(&in_use.sum)).then(|| Trying::New(in_use.named()))
            }
            _ => None,
        });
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
        if self.counts {
            self.record.at_risk = false;
            self.record.is_running = false;
        }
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

    /// When the engine has failed. Who asks looks which ones are still of interest.
    pub fn failed_at(&self) -> &[Timestamp] {
        &self.record.failed_at
    }

    /// Something could not be written, and will be tried again.
    pub fn is_behind(&self) -> bool {
        self.again.is_some()
    }

    /// The rule that the site in use breaks, if it was kept by a release with other rules.
    pub fn breaks(&self) -> Option<&str> {
        self.in_use.as_ref()?.breaks.as_deref()
    }

    /// Whether it is time for `try_again`, once there is no call.
    pub fn can_try(&self) -> bool {
        self.can_try
    }

    /// When the site in use will be good. Not while another one may take its place.
    fn good_at(&self) -> Option<Duration> {
        let is_open = self.counts && !self.is_good && self.about.is_none();
        is_open.then(|| self.since.saturating_add(GOOD_AFTER))
    }

    /// Not before the site in use has worked for a minute with this start as well.
    fn asides_go_at(&self) -> Option<Duration> {
        let is_open = self.is_good && self.has_asides;
        let go_at = self.record.asides_go_at.filter(|_| is_open)?;
        // Below nothing if it was before this start.
        let from_start = Duration::try_from(go_at.duration_since(self.started));
        Some(from_start.unwrap_or_default())
    }

    /// When to call `due`, counted from the start.
    pub fn next_due(&self) -> Option<Duration> {
        let first_saved = self.first_saved;
        let others = first_saved.map(|first| first.saturating_add(OTHER_FORMATS_STAY));
        let try_at = self.try_at.filter(|_| !self.can_try);
        let asides = self.asides_go_at();
        let all = [self.good_at(), others, asides, self.again, try_at];
        all.into_iter().flatten().min()
    }

    pub fn due(&mut self, now: Duration) {
        let has_come = |time: Duration| time <= now;
        if self.good_at().is_some_and(has_come) {
            self.is_good = true;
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
        if self.asides_go_at().is_some_and(has_come) {
            self.remove_asides();
            self.catch_up(now);
        }
    }

    /// Writes everything that is not on the disk yet.
    fn catch_up(&mut self, now: Duration) {
        let results = [
            self.trust(),
            self.save_site(now),
            self.save_small(),
            {
                self.note_risk();
                self.plan_asides(now);
                self.save_record()
            },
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

    /// The sites that were left out are of no more use once a whole one is good. A new start does
    /// not make them stay any longer.
    fn plan_asides(&mut self, now: Duration) {
        if self.record.reads_nothing || !self.record.left_out.is_empty() {
            self.record.asides_go_at = None;
        } else if self.is_good && self.has_phones && self.has_asides {
            let latest = self.started.checked_add(now.saturating_add(ASIDES_STAY));
            let latest = latest.unwrap_or(self.started);
            // If the clock was wrong when it was written, a day is still the most.
            let go_at = self.record.asides_go_at.unwrap_or(latest).min(latest);
            self.record.asides_go_at = Some(go_at);
        }
    }

    /// A good site that was left out is not left out any more.
    fn trust(&mut self) -> io::Result<()> {
        let Some(in_use) = self.in_use.as_mut().filter(|_| self.is_good) else {
            return Ok(());
        };
        if let Source::Again { place, is_aside } = in_use.source {
            if is_aside {
                files::rename(&self.files, &place.aside(), &place.path())?;
            } else if place == Place::Previous {
                // The next start reads again, and must not find what the engine could not read.
                let current = Place::Current;
                files::rename(&self.files, &current.path(), &current.aside())?;
                self.has_asides = true;
                self.record.asides_go_at = None;
            }
            in_use.source = match place {
                Place::Small => Source::Small,
                _ => Source::Server,
            };
        }
        if in_use.is_small() {
            self.record.has_tried_small = false;
        } else {
            self.record.trust(&in_use.sum);
        }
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
        let is_done = |in_use: &&InUse| in_use.is_small() || in_use.has_small;
        let Some(in_use) = self.in_use.as_ref().filter(|in_use| !is_done(in_use)) else {
            return Ok(());
        };
        let is_suspect = in_use.is_on_trial() || self.record.reads_nothing;
        let has_one = || is_suspect || self.read_site(EMERGENCY, Source::Small).is_some();
        if in_use.site.trunks.is_empty() || (!self.is_good && has_one()) {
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

    fn remove_asides(&mut self) {
        self.record.asides_go_at = None;
        let removed = asides()
            .into_iter()
            .try_for_each(|path| self.files.remove(&path));
        match removed {
            Ok(()) => {
                self.has_asides = false;
                info!("removed the sites that the engine has once failed with");
            }
            Err(error) => warn!(%error, "sites that the engine has once failed with stay"),
        }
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
            if Place::WHOLE.iter().any(|place| place.name() == name) {
                self.files.remove(&format!("{folder}/{file}"))?;
            }
        }
        self.files.remove_folder(folder)
    }
}

#[cfg(test)]
mod tests;
