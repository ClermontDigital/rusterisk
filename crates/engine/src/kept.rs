//! What the engine keeps for its next start: the site in use, the one before it, a small one that is
//! enough for calls to emergency services, which desk phones there are, and where they are. What of
//! it the next start uses depends on how the last ones have ended.
//!
//! A phone that was removed must not come back with an older site. So which phones count is in a
//! list of its own. Only a site from the server changes that, and nobody uses a site from the disk
//! before it is cut to that list.

use std::{
    io, mem,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
    time::Duration,
};

use calls::UsedUp;
use link::{Broken, DeskPhones, FORMAT, KeptSite, Renumbered, Site};
use serde::{Deserialize, Serialize};
use tracing::{error, info, warn};
use types::{FileSum, Now, Timestamp, limits};

use self::{
    machine::{Past, Whose},
    minutes::Minutes,
    phones::Phones,
    record::{LeavesOut, Named, Record, Trying},
};
use crate::{
    complaints::{Discreet, first_names},
    files::{self, Files},
};

mod machine;
pub mod minutes;
mod phones;
mod record;

pub use self::{
    machine::{Id, Machine},
    phones::Places,
};

/// A site is good once the engine has run with it for this long.
const GOOD_AFTER: Duration = Duration::from_secs(60);
const TRY_AGAIN: Duration = Duration::from_secs(10);
/// So long can a person look at a site that was left out, once it is of no more use to the engine.
/// It holds digests of phones that may have been removed.
const ASIDES_STAY: Duration = Duration::from_secs(24 * 60 * 60);
/// Without phones, a site that has failed may be worth another try. The first one comes soon, and
/// the others do not disturb anyone who calls for help.
const FIRST_TRY: Duration = Duration::from_secs(10 * 60);
const NEXT_TRIES: Duration = Duration::from_secs(60 * 60);

const SITES: &str = "sites";
/// The desk phones of the last site that the server has sent.
const LIST: &str = "devices.json";
const LIST_ASIDE: &str = "devices.aside.json";
const RECORD: &str = "starts.json";
/// It came as a message, which does not have to say everything that is written here.
const SITE_BYTES: usize = 2 * limits::APPLY_BYTES;
/// It has room for as many phones as there can be, each with the longest name.
const LIST_BYTES: usize = 1024 * 1024;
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

    /// Each format has its own, so whoever goes back to an older engine finds all three of it.
    fn path(self) -> String {
        self.path_in(FORMAT)
    }

    fn path_in(self, format: u16) -> String {
        format!("{SITES}/{format}/{}.json", self.name())
    }

    /// For a site that was left out, so that a person can still look at it. There is only the last
    /// one.
    fn aside(self) -> String {
        format!("{SITES}/{FORMAT}/{}.aside.json", self.name())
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
    /// The server has sent it in this run.
    Server,
    /// The disk, from the place where it belongs.
    Place(Place),
    /// It gets another try, from the place for those that were left out or from its own.
    Again { place: Place, is_aside: bool },
}

impl Source {
    /// `None`: it is not from the disk.
    fn path(self) -> Option<String> {
        match self {
            Self::Server => None,
            Self::Again {
                place,
                is_aside: true,
            } => Some(place.aside()),
            Self::Place(place) | Self::Again { place, .. } => Some(place.path()),
        }
    }

    /// Whether it is only for calls to emergency services.
    fn is_small(self) -> bool {
        match self {
            Self::Server => false,
            Self::Place(place) | Self::Again { place, .. } => place == Place::Small,
        }
    }
}

/// A site that the engine uses or is about to use, and what the disk has of it.
#[derive(Clone)]
pub struct Chosen {
    site: Arc<Site>,
    source: Source,
    /// Of its file. What is left of a site has the revision 0, and here is that of the whole one.
    named: Named,
    /// Something of it is missing, such as its apps. However well the engine runs with the rest,
    /// that says nothing about the whole one.
    is_cut: bool,
    /// Nobody knows which of its phones are still there, so it has none.
    has_no_list: bool,
    renumbered: Arc<[Renumbered]>,
    /// The first rule that it breaks, and where. Another release can have written it.
    breaks: Option<Box<str>>,
    /// What has to be in its file. `None`: it is there.
    unsaved: Option<Arc<[u8]>>,
    /// Only with a site of the server, and until `Kept` has taken it.
    list: Option<Arc<DeskPhones>>,
    /// The small one was made of it.
    has_small: bool,
    /// The one in `current.json` says the same, but for who is away. So that one is no way back.
    keeps_previous: bool,
}

impl Chosen {
    /// One that the server has just sent. `None`: its revision is 0, so it is only what was left of
    /// another one.
    pub fn new(site: Arc<Site>) -> Option<Self> {
        // It came as JSON, so it can be written as JSON.
        let json = serde_json::to_vec(&*site).unwrap_or_default();
        let sum = FileSum::of(&json);
        let list = DeskPhones::of(&site, sum)?;
        let revision = site.revision;
        Some(Self {
            site,
            source: Source::Server,
            named: Named { revision, sum },
            is_cut: false,
            has_no_list: false,
            renumbered: Arc::default(),
            breaks: None,
            unsaved: Some(json.into()),
            list: Some(Arc::new(list)),
            has_small: false,
            keeps_previous: false,
        })
    }

    pub fn site(&self) -> &Arc<Site> {
        &self.site
    }

    /// Whether the last site of the server would do more for the office than this one.
    fn is_rest(&self) -> bool {
        self.is_cut || self.source.is_small()
    }

    fn say_what_is_missing(&self) {
        let revision = self.named.revision;
        if self.is_cut {
            info!(
                revision,
                "of this site from the disk, only the desk phones count that are still there"
            );
        }
        if self.has_no_list {
            warn!(
                file = LIST,
                "nobody knows which phones are still there, so none can sign in until the server \
                 sends its site"
            );
        }
        if !self.renumbered.is_empty() {
            let numbers = first_names(self.renumbered.iter().map(|it| &it.before));
            warn!(%numbers, "somebody else has these numbers now, until the server sends its site");
        }
    }
}

pub fn has_phones(site: &Site) -> bool {
    site.extensions.iter().any(|it| !it.devices.is_empty())
}

/// Their revisions do not matter, because each change has another one.
fn differ_only_in_away(one: &Site, other: &Site) -> bool {
    let mut other = other.clone();
    other.revision = one.revision;
    for (extension, its) in other.extensions.iter_mut().zip(&one.extensions) {
        extension.away = its.away;
    }
    *one == other
}

/// Everything that was left out at some time.
fn asides() -> [String; 5] {
    let [current, previous, small] = Place::ALL.map(Place::aside);
    let [list, phones] = [LIST_ASIDE, phones::FILE_ASIDE].map(Into::into);
    [current, previous, small, list, phones]
}

pub struct Kept<F> {
    files: F,
    /// What the clock said when the engine started.
    started: Timestamp,
    record: Record,
    /// As it is on the disk. `None`: nobody knows.
    written: Option<Record>,
    /// What it says there about the last site of the server, if that is certain.
    noted: Option<FileSum>,
    leaves_out: LeavesOut,
    /// Whether the next start should know how this one has ended.
    counts: bool,
    /// `None`: there is none, or it is not from here.
    in_use: Option<Chosen>,
    /// The other threads may use it any moment.
    about: Option<Chosen>,
    /// The desk phones of the last site that the server has sent, whichever is in use. `None`: they
    /// are in the file.
    unsaved_list: Option<Arc<DeskPhones>>,
    /// Where the one is that was found when nobody waited for it any more.
    late: Option<Source>,
    /// Since when, counted from the start.
    since: Duration,
    is_good: bool,
    /// Somebody has asked the engine to end. Whatever happens now is no fault of a site.
    is_ending: bool,
    /// Whether there are files that were left out.
    has_asides: bool,
    /// When to do again what has failed.
    again: Option<Duration>,
    /// When a site that was left out gets another try.
    try_at: Option<Duration>,
    can_try: bool,
    whose: Whose,
    phones: Phones,
    minutes: Minutes,
    /// While the engine does not know which phones there are, that says nothing about where they
    /// are.
    has_phones: bool,
}

impl<F: Files> Kept<F> {
    /// This counts as a start. `machine` says which start of the machine it belongs to, if anyone
    /// knows, and `release` is the one of `world`.
    pub fn open(files: F, machine: Option<Box<str>>, release: &str, now: Now) -> Self {
        let mut kept = Self::open_uncounted(files, now);
        kept.counts = true;
        let marked = kept.record.clone();
        let can_do_without = kept.look_at_mark();
        let unmarked = kept.record.clone();
        kept.leaves_out = kept.record.begin(machine.clone(), release, now.wall);
        // Before a site is read, because that can be what the engine fails with.
        kept.catch_up(Duration::ZERO);
        if kept.written.is_none() {
            // Nobody counts how often the engine fails with a site that is saved and still has its
            // mark, so once has to be enough. And another release would begin anew at every start.
            // It goes on like the last one, until there is a start that can write it down.
            kept.record = if can_do_without { marked } else { unmarked };
            let last = kept.record.release.clone();
            let release = last.as_deref().unwrap_or(release);
            kept.leaves_out = kept.record.begin(machine, release, now.wall);
        }
        if kept.leaves_out != LeavesOut::Nothing {
            warn!("the engine has failed again and again, so its phones have to sign in again");
            kept.record.asides_go_at = None;
            if let Err(error) = Phones::leave_out(&kept.files) {
                warn!(%error, "what is known about the phones stays where it is");
            }
        }
        kept
    }

    /// Whether there is one of a site that is saved, and another one to begin with instead.
    fn look_at_mark(&mut self) -> bool {
        if !matches!(self.record.trying, Some(Trying::New(_))) {
            return false;
        }
        let [current, previous, small] = Place::ALL.map(|place| self.sum_of(place));
        let has_older = previous.or(small).is_some();
        let has_other = has_older || current.is_some();
        self.record.look_at_mark(current, has_other) && has_older
    }

    /// Only of its bytes. What they mean can be what the engine fails with. `None`: there is no
    /// file, or none that can be read.
    fn sum_of(&self, place: Place) -> Option<FileSum> {
        let path = place.path();
        let json = with_care(&path, || files::read(&self.files, &path, SITE_BYTES));
        json.ok().flatten().map(|json| FileSum::of(&json))
    }

    /// For tests in which neither the machine nor the time matters.
    #[cfg(test)]
    pub fn open_somewhere(files: F) -> Self {
        let now = Now {
            since_start: Duration::ZERO,
            wall: Timestamp::UNIX_EPOCH,
        };
        Self::open(files, None, crate::test_support::RELEASE, now)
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
            noted: written.as_ref().and_then(|it| it.newest),
            written,
            leaves_out: LeavesOut::Nothing,
            counts: false,
            in_use: None,
            about: None,
            unsaved_list: None,
            late: None,
            since: Duration::ZERO,
            is_good: false,
            is_ending: false,
            has_asides: false,
            again: None,
            try_at: None,
            can_try: false,
            whose: Whose::default(),
            phones: Phones::default(),
            minutes: Minutes::default(),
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
        self.has_asides = asides().iter().any(|path| self.has_file(path));
        self.record.is_reading = false;
        self.catch_up(Duration::ZERO);
        let in_use = self.in_use.as_ref()?;
        in_use.say_what_is_missing();
        Some(Arc::clone(&in_use.site))
    }

    /// Whether lines may sign in from this machine, or whether it is a copy of the one that does.
    /// Comes after `choose`.
    pub fn may_sign_in(&mut self, machine: &Machine) -> bool {
        let past = match &self.in_use {
            Some(in_use) => {
                let has_none = !in_use.source.is_small() && in_use.site.trunks.is_empty();
                has_none.then_some(Past::HadNoLine)
            }
            None => self.never_had_site().then_some(Past::HadNoLine),
        };
        let past = past.unwrap_or(Past::MayHaveLines);
        let may = self.whose.decide(&self.files, machine, past);
        let in_use = self.in_use.as_ref();
        let has_lines = in_use.is_some_and(|it| !it.site.trunks.is_empty());
        if let Some(warning) = self.whose.warning.filter(|_| has_lines || !may) {
            warn!("{warning}");
        }
        // Nothing else yet, because the site that is in use can be from elsewhere.
        if let Err(error) = self.whose.save(&self.files) {
            self.falls_behind(Duration::ZERO, &error);
        }
        may
    }

    /// Also none of the format before.
    fn never_had_site(&self) -> bool {
        let formats = [FORMAT, FORMAT - 1];
        let mut all = formats
            .iter()
            .flat_map(|format| Place::ALL.map(|place| place.path_in(*format)))
            .chain(asides());
        // If the disk does not say, there may be one.
        !all.any(|path| self.is_there(&path).unwrap_or(true))
    }

    /// What is wrong with the ID of this machine, or whether it is a copy. That matters only if
    /// there are lines.
    pub fn about_machine(&self) -> Option<&'static str> {
        self.whose.warning
    }

    /// The disk was so slow that the engine has begun without what `choose` has found. Unless the
    /// server brings a site, `try_again` gives this one.
    pub fn came_too_late(&mut self, now: Duration) {
        let Some(found) = self.in_use.take() else {
            return;
        };
        self.late = Some(found.source);
        // The note about this start stays, because soon this site is in use after all.
        self.since = now;
        self.has_phones = false;
        self.try_at = None;
        self.can_try = true;
    }

    fn find(&mut self) -> Option<Chosen> {
        let again = match self.record.trying {
            Some(Trying::Again(place)) => Some(place),
            _ => None,
        };
        let mut place = again;
        while let Some(whole) = place.filter(|place| *place != Place::Small) {
            let found = self.read_again(whole);
            if whole == Place::Current {
                self.record.tries(found.as_ref().map(|it| it.named.sum));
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
            let Some(found) = self.read_site(Source::Place(place)) else {
                continue;
            };
            let named = found.named;
            if !self.record.is_left_out(named.sum) {
                if mem::take(&mut self.leaves_out) != LeavesOut::TheBest {
                    return Some(found);
                }
                self.record.set_aside(named);
                // First, so that the next start knows it even if the power fails now.
                self.catch_up(Duration::ZERO);
            }
            let revision = named.revision;
            warn!(
                revision,
                "the engine has failed with this site, and goes on without it"
            );
            self.set_aside(&place.path(), &place.aside());
        }
        if mem::take(&mut self.leaves_out) == LeavesOut::TheBest {
            if self.has_file(LIST) {
                warn!("the engine has failed with the small site too, and goes on without phones");
                self.set_aside(LIST, LIST_ASIDE);
            } else {
                warn!("the engine has failed with the small site too, and goes on without any");
                self.set_aside(&Place::Small.path(), &Place::Small.aside());
                self.record.has_tried_small = false;
            }
        }
        self.take_over_small();
        let small = self.read_site(Source::Place(Place::Small));
        small.or_else(|| small_again(self))
    }

    /// The first start with a new format finds no site of its own. Until the server has sent one,
    /// the small one of the format before is enough to call for help. It becomes one of this
    /// format, so if the engine fails with it, that one goes aside like any other.
    ///
    /// Whatever there is of this format is newer, also if nobody can read it. A line that it does
    /// not have any more must not come back.
    fn take_over_small(&self) {
        let mut ours = Place::ALL.iter().flat_map(|it| [it.path(), it.aside()]);
        if ours.any(|path| self.is_there(&path).unwrap_or(true)) {
            return;
        }
        let [own, before] = [FORMAT, FORMAT - 1].map(|format| Place::Small.path_in(format));
        let take_over = || {
            let small = files::read(&self.files, &before, SITE_BYTES)?;
            let small = small.map(|json| files::replace(&self.files, &own, &json));
            small.transpose()
        };
        if let Ok(Some(())) = with_care(&before, take_over) {
            info!("this format has no site yet, so the small one of the format before is in use");
        }
    }

    fn set_aside(&mut self, path: &str, aside: &str) {
        self.has_asides = true;
        self.record.asides_go_at = None;
        if let Err(error) = files::rename(&self.files, path, aside) {
            warn!(file = path, %error, "a file on the disk stays where it is");
        }
    }

    fn has_file(&self, path: &str) -> bool {
        self.is_there(path).unwrap_or_default()
    }

    /// The error is that the disk does not say.
    fn is_there(&self, path: &str) -> io::Result<bool> {
        let (folder, file) = path.rsplit_once('/').unwrap_or(("", path));
        let names = self.files.names(folder)?;
        Ok(names.iter().any(|name| name == file))
    }

    /// What was left out of this place, or could not even be read.
    fn read_again(&self, place: Place) -> Option<Chosen> {
        let read = |is_aside| {
            let found = self.read_site(Source::Again { place, is_aside })?;
            // A whole one can be of long ago, with phones that nobody uses any more.
            let is_known = place == Place::Small || self.record.is_left_out(found.named.sum);
            (!is_aside || is_known).then_some(found)
        };
        // Then nothing was put aside.
        let there = self.record.reads_nothing;
        let there = there.then(|| read(false)).flatten();
        let found = there.or_else(|| read(true))?;
        let revision = found.named.revision;
        info!(
            revision,
            "trying a site again that the engine has failed with"
        );
        Some(found)
    }

    /// `None`: nobody can say which phones there are.
    fn read_list(&self, source: Source) -> Option<Arc<DeskPhones>> {
        // Without it, the small one is still enough for calls back from emergency services.
        if source.is_small() && self.record.reads_nothing {
            return None;
        }
        if self.unsaved_list.is_some() {
            return self.unsaved_list.clone();
        }
        let read = |path| with_care(path, || files::read_json(&self.files, path, LIST_BYTES));
        let list = match read(LIST) {
            // It was put aside only to make the small one work.
            Ok(None) if !source.is_small() => read(LIST_ASIDE),
            list => list,
        };
        list.ok().flatten().map(Arc::new)
    }

    /// What counts of it. Nothing else reads a site from the disk.
    fn read_site(&self, source: Source) -> Option<Chosen> {
        let path = source.path()?;
        let path = path.as_str();
        let read = || -> io::Result<Option<Chosen>> {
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
                    rule = %Discreet(rule),
                    "a site on the disk breaks a rule, and is used all the same"
                );
            }
            let named = Named {
                revision: site.revision,
                sum: FileSum::of(&json),
            };
            let list = self.read_list(source);
            let (site, renumbered, is_cut) =
                self.what_counts(site, named.sum, source, list.as_deref());
            Ok(Some(Chosen {
                site: Arc::new(site),
                source,
                named,
                is_cut,
                has_no_list: list.is_none(),
                renumbered: renumbered.into(),
                breaks: breaks.map(Into::into),
                unsaved: None,
                list: None,
                has_small: false,
                keeps_previous: false,
            }))
        };
        // If the engine fails with it, there is another one, which may be easier to read.
        with_care(path, read).ok().flatten()
    }

    /// Also whether something of a whole site is missing.
    fn what_counts(
        &self,
        site: Site,
        sum: FileSum,
        source: Source,
        list: Option<&DeskPhones>,
    ) -> (Site, Vec<Renumbered>, bool) {
        if source.is_small() {
            let Some(list) = list else {
                // Somebody may have put a whole one there by hand.
                return (site.for_emergency(), Vec::new(), false);
            };
            let (site, renumbered) = site.with_desk_phones(list);
            return (site, renumbered, false);
        }
        // Only what is in this place can be the newest. The list alone does not say so: if a site
        // came after it, the disk may not have taken the list of that one.
        let is_current = source == Source::Place(Place::Current);
        let is_newest = is_current && self.record.newest == Some(sum);
        match site.without_removed_phones(is_newest.then_some(sum), list) {
            KeptSite::Newest(site) => (site, Vec::new(), false),
            KeptSite::Cut { site, renumbered } => (site, renumbered, true),
        }
    }

    /// The other threads are about to use this one. If the engine fails with it at once, the next
    /// start must not use it. Without a disk that works, nobody can know.
    ///
    /// Whichever site that start uses instead, a phone that this one has removed stays out.
    pub fn announce(&mut self, mut about: Chosen) {
        self.take_list(&mut about);
        // If it fails, `catch_up` says so and tries again.
        let _ = self.save_list();
        // After the list, so that a start that names this site has its list as well.
        self.mark(Trying::New(about.named));
        self.about = Some(about);
    }

    /// The newest one takes the place of any other. A site that was announced has none any more.
    fn take_list(&mut self, new: &mut Chosen) {
        if new.list.is_some() {
            self.unsaved_list = new.list.take();
        }
    }

    /// Whether there may be a small site to try again. If it never had a line, there is none.
    fn has_small_again(&self) -> bool {
        let aside = Place::Small.aside();
        let may_be_there = || self.record.reads_nothing || self.has_file(&aside);
        self.in_use.is_none() && may_be_there()
    }

    /// While there is only a small site or none, one that has failed may work now.
    fn plan(&mut self, now: Duration) {
        let in_use = self.in_use.as_ref();
        self.has_phones = in_use.is_some_and(|it| !it.site.nobody_can_sign_in());
        let has_most = in_use.is_some_and(|it| !it.source.is_small());
        self.can_try = false;
        let has_small = self.has_small_again();
        let has_whole = self.record.reads_nothing || !self.record.left_out.is_empty();
        let wait = if has_most || !(has_small || has_whole) {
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
    pub fn try_again(&mut self, now: Duration) -> Option<Chosen> {
        if !mem::take(&mut self.can_try) {
            return None;
        }
        if let Some(late) = self.late {
            // What counts of it depends on what the server has sent until now. If nobody can read
            // it any more, the engine takes what a new start would take.
            if let Some(found) = self.read_site(late).or_else(|| self.find()) {
                return Some(self.offer(found));
            }
            self.late = None;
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

    fn offer(&mut self, about: Chosen) -> Chosen {
        about.say_what_is_missing();
        self.about = Some(about.clone());
        about
    }

    /// Whether the next start will know of it.
    fn mark(&mut self, trying: Trying) -> bool {
        let before = self.record.clone();
        self.record.announce(trying, self.is_ending);
        let saved = self.save_record();
        if let Err(error) = &saved {
            warn!(%error, "a new site is used without a note on the disk");
            // The server has sent it, whatever the disk does. The rest nobody writes later, when the
            // site is good.
            self.record = Record {
                newest: self.record.newest,
                ..before
            };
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
    pub fn uses(&mut self, now: Duration, new: Chosen) {
        // The one that was announced knows what of it is on the disk.
        let about = self.about.take();
        let about = about.filter(|about| Arc::ptr_eq(&about.site, &new.site));
        let mut new = about.unwrap_or(new);
        self.take_list(&mut new);
        if new.source == Source::Server {
            self.record.take(new.named.sum);
        }
        let old = self.in_use.take();
        let old = old.filter(|old| !old.is_rest() && !new.is_rest());
        if let Some(old) = old.filter(|old| differ_only_in_away(&old.site, &new.site)) {
            // Its minute goes on, or somebody could keep every site from becoming a good one.
            new.keeps_previous = old.keeps_previous || old.unsaved.is_none();
        } else {
            self.since = now;
            self.is_good = false;
        }
        self.in_use = Some(new);
        self.late = None;
        self.counts = true;
        self.record.is_running = !self.is_ending;
        self.record.is_reading = false;
        self.plan(now);
        self.catch_up(now);
    }

    /// What the next start has to know if the engine fails now.
    fn note_risk(&mut self) {
        if !self.counts || self.record.is_reading || self.about.is_some() {
            return;
        }
        self.record.at_risk = !self.is_good && !self.is_ending;
        let good = self.record.good;
        self.record.trying = self.in_use.as_ref().and_then(|in_use| match in_use.source {
            Source::Again { place, .. } => Some(Trying::Again(place)),
            // It is the only one that the next start reads.
            Source::Place(Place::Small) if self.record.reads_nothing => {
                Some(Trying::Again(Place::Small))
            }
            // The next start does not find it, and would blame the one that it finds. Once this one
            // is good, a fault of next week is none of its own.
            Source::Server if in_use.unsaved.is_some() && !self.is_good => {
                (good != Some(in_use.named.sum)).then_some(Trying::New(in_use.named))
            }
            _ => None,
        });
    }

    /// Where the last engine has seen phones.
    pub fn read_phones(&self, now: Timestamp) -> Places {
        Phones::read(&self.files, now).unwrap_or_else(|error| {
            warn!(%error, "nobody knows where the phones are, so they have to sign in again");
            Places::default()
        })
    }

    /// Where the phones are now.
    pub fn set_phones(&mut self, now: Now, phones: Places) {
        if self.has_phones {
            self.phones.set(now, phones, self.is_ending);
        }
        if self.phones.has_unsaved() && self.again.is_none() {
            self.catch_up(now.since_start);
        }
    }

    /// How many minutes to the outside the last engine has counted. Also an engine that reads as
    /// little as it can reads these, or whoever makes it fail would have new ones.
    pub fn read_minutes(&self, now: Timestamp) -> Vec<UsedUp> {
        let read = || minutes::read(&self.files, now).map(Some);
        let parts = with_care(minutes::FILE, read);
        parts.ok().flatten().unwrap_or_default()
    }

    /// How many there are now.
    pub fn set_minutes(&mut self, now: Now, parts: Vec<UsedUp>) {
        self.minutes.set(now, parts);
        if self.again.is_none() {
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

    /// The site in use, if the next start would find it and everything that counts of it.
    pub fn saved(&self) -> Option<&Arc<Site>> {
        let in_use = self.in_use.as_ref()?;
        // Without the note, the next start takes only a part of a whole site.
        let has_note = in_use.is_rest() || self.noted == Some(in_use.named.sum);
        let is_saved = in_use.unsaved.is_none() && self.unsaved_list.is_none() && has_note;
        is_saved.then_some(&in_use.site)
    }

    /// The last site of the server that the engine has failed with. It ends when that one or a
    /// later one is good. The server knows only its number, so it also ends when it hears that
    /// another one with that number is in use. What is left of such a one has the number 0. Then
    /// this goes on, or the server would send the one that the engine fails with.
    pub fn failed_with(&self) -> Option<u64> {
        let failed = self.record.set_aside?;
        let is_another =
            |it: &Chosen| it.site.revision == failed.revision && it.named.sum != failed.sum;
        let is_over = self.in_use.as_ref().is_some_and(is_another);
        (!is_over).then_some(failed.revision)
    }

    /// Who has another number in the site in use than in the one that it was made of.
    pub fn renumbered(&self) -> Arc<[Renumbered]> {
        let in_use = self.in_use.as_ref();
        in_use
            .map(|it| Arc::clone(&it.renumbered))
            .unwrap_or_default()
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

    /// What is left of a site says nothing about whether the files are still of use.
    fn has_good_whole(&self) -> bool {
        self.is_good && self.in_use.as_ref().is_some_and(|it| !it.is_rest())
    }

    /// Not before the site in use has worked for a minute with this start as well.
    fn asides_go_at(&self) -> Option<Duration> {
        let is_open = self.has_good_whole() && self.has_asides;
        let go_at = self.record.asides_go_at.filter(|_| is_open)?;
        // Below nothing if it was before this start.
        let from_start = Duration::try_from(go_at.duration_since(self.started));
        Some(from_start.unwrap_or_default())
    }

    /// When to call `due`, counted from the start.
    pub fn next_due(&self) -> Option<Duration> {
        let try_at = self.try_at.filter(|_| !self.can_try);
        let asides = self.asides_go_at();
        let all = [self.good_at(), asides, self.again, try_at];
        all.into_iter().flatten().min()
    }

    pub fn due(&mut self, now: Duration) {
        let has_come = |time: Duration| time <= now;
        if self.good_at().is_some_and(has_come) {
            self.is_good = true;
            // Also without a site. Otherwise the next one would pay for the one before it, and a
            // single failure could take it away.
            self.record.failures = 0;
            self.catch_up(now);
        }
        if self.again.is_some_and(has_come) {
            self.catch_up(now);
        }
        if self.try_at.is_some_and(has_come) {
            self.can_try = true;
        }
        if self.asides_go_at().is_some_and(has_come) {
            self.remove_asides();
            self.catch_up(now);
        }
    }

    /// Writes everything that is not on the disk yet. The list comes before its site, so that the
    /// disk never has a site whose phones nobody has compared with it.
    fn catch_up(&mut self, now: Duration) {
        let results = [
            self.whose.save(&self.files),
            self.trust(),
            self.save_list(),
            self.save_site(),
            self.save_small(),
            {
                self.note_risk();
                self.plan_asides(now);
                self.save_record()
            },
            self.phones.save(&self.files),
            self.minutes.save(&self.files),
        ];
        match results.into_iter().find_map(Result::err) {
            Some(error) => self.falls_behind(now, &error),
            None if self.again.take().is_some() => info!("everything is on the disk again"),
            None => {}
        }
    }

    fn falls_behind(&mut self, now: Duration, error: &io::Error) {
        if self.again.is_none() {
            error!(%error, "the engine cannot write to its disk. It tries again");
        }
        self.again = Some(now.saturating_add(TRY_AGAIN));
    }

    /// The sites that were left out are of no more use once a whole one is good. A new start does
    /// not make them stay any longer.
    fn plan_asides(&mut self, now: Duration) {
        if self.record.reads_nothing || !self.record.left_out.is_empty() {
            self.record.asides_go_at = None;
        } else if self.has_good_whole() && self.has_asides {
            let latest = self.started.checked_add(now.saturating_add(ASIDES_STAY));
            let latest = latest.unwrap_or(self.started);
            // If the clock was wrong when it was written, a day is still the most.
            let go_at = self.record.asides_go_at.unwrap_or(latest).min(latest);
            self.record.asides_go_at = Some(go_at);
        }
    }

    /// What it means for the files that the site in use has worked for a minute.
    fn trust(&mut self) -> io::Result<()> {
        let Some(in_use) = self.in_use.as_mut().filter(|_| self.is_good) else {
            return Ok(());
        };
        if let Source::Again { place, is_aside } = in_use.source {
            // A whole one stays aside, because not all of it is in use. The next start tries it at
            // the same place.
            if !is_aside {
                if place == Place::Previous {
                    // The next start reads again, and must not find what the engine could not read.
                    let current = Place::Current;
                    files::rename(&self.files, &current.path(), &current.aside())?;
                    self.has_asides = true;
                    self.record.asides_go_at = None;
                }
                in_use.source = Source::Place(place);
            } else if place == Place::Small {
                files::rename(&self.files, &place.aside(), &place.path())?;
                in_use.source = Source::Place(place);
            }
        }
        if in_use.source.is_small() {
            self.record.has_tried_small = false;
        } else if in_use.is_cut {
            self.record.trust_rest(in_use.named.sum);
        } else {
            self.record.trust(in_use.named.sum);
        }
        Ok(())
    }

    fn save_list(&mut self) -> io::Result<()> {
        if let Some(list) = &self.unsaved_list {
            files::replace_json(&self.files, LIST, &**list)?;
            // One that was put aside is older, and must not count again.
            self.files.remove(LIST_ASIDE)?;
            self.unsaved_list = None;
        }
        Ok(())
    }

    fn save_site(&mut self) -> io::Result<()> {
        let Some(in_use) = &mut self.in_use else {
            return Ok(());
        };
        let Some(json) = &in_use.unsaved else {
            return Ok(());
        };
        let current = Place::Current.path();
        // One that was not good yet is lost. So after two changes at once, the last good site is
        // still there. What cannot be read was not good either.
        if !in_use.keeps_previous
            && let Ok(Some(old)) = files::read(&self.files, &current, SITE_BYTES)
            && old != **json
            && self.record.good == Some(FileSum::of(&old))
        {
            files::replace(&self.files, &Place::Previous.path(), &old)?;
        }
        files::replace(&self.files, &current, json)?;
        in_use.unsaved = None;
        Ok(())
    }

    /// The last net must not have the fault of a site that is not good. But any is better than none.
    fn save_small(&mut self) -> io::Result<()> {
        let is_done = |in_use: &&Chosen| in_use.is_rest() || in_use.has_small;
        let Some(in_use) = self.in_use.as_ref().filter(|in_use| !is_done(in_use)) else {
            return Ok(());
        };
        let small = || self.read_site(Source::Place(Place::Small));
        let has_one = || self.record.reads_nothing || small().is_some();
        if in_use.site.trunks.is_empty() || (!self.is_good && has_one()) {
            return Ok(());
        }
        let json = serde_json::to_vec(&in_use.site.for_emergency())?;
        let path = Place::Small.path();
        let old = files::read(&self.files, &path, SITE_BYTES);
        if !old.is_ok_and(|old| old.as_ref() == Some(&json)) {
            files::replace(&self.files, &path, &json)?;
        }
        if let Some(in_use) = &mut self.in_use {
            in_use.has_small = self.is_good;
        }
        Ok(())
    }

    fn save_record(&mut self) -> io::Result<()> {
        if let Some(in_use) = &self.in_use
            && self.has_good_whole()
            && in_use.unsaved.is_none()
        {
            self.record.good = Some(in_use.named.sum);
        }
        if self.written.as_ref() != Some(&self.record) {
            // If it fails, either of them can be there.
            self.written = None;
            self.noted = self.noted.filter(|sum| self.record.newest == Some(*sum));
            files::replace_json(&self.files, RECORD, &self.record)?;
            self.written = Some(self.record.clone());
            self.noted = self.record.newest;
        }
        Ok(())
    }

    fn remove_asides(&mut self) {
        self.record.asides_go_at = None;
        // As long as there is no other list, this one still says which phones count.
        let still_counts = |path: &String| path == LIST_ASIDE && !self.has_file(LIST);
        let mut others = asides().into_iter().filter(|path| !still_counts(path));
        let removed = others.try_for_each(|path| self.files.remove(&path));
        match removed {
            Ok(()) => {
                self.has_asides = false;
                info!("removed the sites that the engine has once failed with");
            }
            Err(error) => warn!(%error, "sites that the engine has once failed with stay"),
        }
    }
}

/// A panic counts as a file that cannot be read.
fn with_care<T>(path: &str, read: impl FnOnce() -> io::Result<Option<T>>) -> io::Result<Option<T>> {
    let read = catch_unwind(AssertUnwindSafe(read));
    let read = read.unwrap_or_else(|_| Err(io::Error::other("the engine fails with it")));
    read.inspect_err(|error| error!(file = path, %error, "a file on the disk cannot be used"))
}

#[cfg(test)]
mod tests;
