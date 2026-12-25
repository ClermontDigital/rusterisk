//! Tells whoever looks after the site what nobody sees by themselves: a call engine that is gone, a
//! phone line that does not work, minutes that are used up, a certificate that is wrong or about to
//! end, pages that are shut, and a disk that is nearly full. These mails do not wait in the database, because its disk can be what is wrong.

use std::{
    collections::{HashMap, hash_map::Entry},
    net::IpAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use ::types::TrunkState;
use link::LineStatus;
use tokio::{
    task::spawn_blocking,
    time::{Instant, sleep},
};
use tracing::{debug, warn};

use crate::{
    certificates::{Front, Fronts, Trouble},
    db::{Db, NobodyRings, Spent, from_unix_seconds, unix_seconds},
    engine::{Engine, Link, LinkTrouble, Sign},
    files,
    mail::{Caretaker, Letter, Mailer},
    shut::{Gate, Shut, Trial, Waits},
    time::rfc3339,
    types::DisplayName,
};

/// The words about an engine that this server does not work with. All of them are over at once.
const ENGINE: [&str; 3] = [GONE, UNSURE, APART];
const GONE: &str = "engine";
const UNSURE: &str = "engine_unsure";
const APART: &str = "engine_apart";
/// This one is never in the database.
const BACK: &str = "engine_back";
/// It comes back each time, so nothing ends this one.
const LOST: &str = "engine_lost";

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// After so many mails about the engine within a day, none says that it is back. Only that one
/// makes the words new again on the same day, so whoever controls the engine cannot bring any
/// number of mails, and the office keeps its mail account. A warning always goes out.
const MAILS_BEFORE_BACK_WAITS: usize = 4;

/// Once the server has worked with the engine for so long without a break, it says so all the same.
/// What comes after that on the same day is something new.
const BACK_FOR_GOOD: Duration = Duration::from_secs(6 * 60 * 60);

/// Something new about minutes that are used up waits for so long after the last mail about that.
/// Each mail names all of them.
const SPENT_WAITS: Duration = Duration::from_secs(15 * 60);

/// The same for a line that fails once more on the same day.
const DOWN_WAITS: Duration = Duration::from_secs(60 * 60);

/// Between two tries for the same mail.
const LONGEST_WAIT: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, Clone)]
pub struct WarningRules {
    pub look_every: Duration,
    /// After a mail that could not be sent. Every further try waits for twice as long, up to an
    /// hour.
    pub try_again: Duration,
    /// How often somebody hears about the same thing.
    pub again: Duration,
    /// How many percent of the disk with the data have to be free.
    pub least_free: u8,
    /// For how long the engine has to be gone before somebody hears about it. A new start of it is
    /// over sooner.
    pub gone_after: Duration,
    /// For how long it has to be there before it counts as back, so that one that comes and goes
    /// brings no mail each time.
    pub back_after: Duration,
    /// For how long the provider of a line has to be without an answer before somebody hears of it.
    pub down_after: Duration,
}

impl Default for WarningRules {
    fn default() -> Self {
        Self {
            look_every: Duration::from_secs(15),
            try_again: Duration::from_secs(10 * 60),
            again: Duration::from_secs(24 * 60 * 60),
            least_free: 10,
            gone_after: Duration::from_secs(60),
            back_after: Duration::from_secs(10 * 60),
            down_after: Duration::from_secs(10 * 60),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Warning {
    /// This server does not work with the engine since then. If there is a trouble, it shows that
    /// something is there all the same.
    Engine {
        since: SystemTime,
        trouble: Option<LinkTrouble>,
    },
    /// The engine was lost three times within an hour.
    EngineComesAndGoes,
    /// An update that nobody has ended. The file has this time, and it is on trial since then.
    Trial {
        file: SystemTime,
        since: SystemTime,
    },
    NoFolder,
    Waits(Waits),
    Certificate(Front, Trouble),
    /// Only so many percent are free.
    Disk(u8),
    /// Nobody can read any more what these lines sign in with.
    LinePassword(Vec<DisplayName>),
    /// The extension that is to be rung on these lines when emergency services call back has none.
    CallbackWithoutPhone(Vec<NobodyRings>),
    /// Nobody can call in on these lines, and perhaps nobody can call out.
    LineDown(Vec<Down>),
    /// These do not sign in, because this machine may be a copy.
    LineHeldBack(Vec<DisplayName>),
    /// Somebody else is signed in with the name of these.
    LineElsewhere(Vec<DisplayName>),
    /// The provider uses these addresses, and they are not among its networks.
    LineUnlisted(Vec<(DisplayName, Vec<IpAddr>)>),
    /// Minutes that are used up. The first one is the newest.
    Spent(Vec<Spent>),
}

/// A line that does not work, and since when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Down {
    pub line: DisplayName,
    pub state: TrunkState,
    pub since: SystemTime,
    /// Words of the engine.
    pub why: Option<Box<str>>,
}

impl Warning {
    fn word(&self) -> &'static str {
        match self {
            // Each says something else about calls, so none of them stands for another one.
            Self::Engine { trouble, .. } => match trouble.as_ref().map(LinkTrouble::sign) {
                None | Some(Sign::Nothing) => GONE,
                Some(Sign::Unsure) => UNSURE,
                Some(Sign::Runs) => APART,
            },
            Self::EngineComesAndGoes => LOST,
            Self::Trial { .. } => "trial",
            Self::NoFolder => "no_folder",
            Self::Waits(Waits::NoMachine) => "no_machine",
            Self::Waits(Waits::OtherMachine) => "other_machine",
            Self::Waits(Waits::OlderCopy) => "older_copy",
            Self::Certificate(front, trouble) => match (front, trouble) {
                (Front::Web, Trouble::Missing) => "web_missing",
                (Front::Web, Trouble::Refused) => "web_refused",
                (Front::Web, Trouble::Ends(_)) => "web_ends",
                (Front::Phones, Trouble::Missing) => "phones_missing",
                (Front::Phones, Trouble::Refused) => "phones_refused",
                (Front::Phones, Trouble::Ends(_)) => "phones_ends",
                (_, Trouble::RefusedByPhones { .. }) => "refused_by_phones",
            },
            Self::Disk(_) => "disk",
            Self::LinePassword(_) => "line_password",
            Self::CallbackWithoutPhone(_) => "callback_without_phone",
            Self::LineDown(_) => "line_down",
            Self::LineHeldBack(_) => "line_held_back",
            Self::LineElsewhere(_) => "line_elsewhere",
            Self::LineUnlisted(_) => "line_unlisted",
            Self::Spent(_) => "spent",
        }
    }

    /// For how long something new of the same kind waits after a mail.
    fn waits(&self) -> Duration {
        match self {
            Self::LineDown(_) => DOWN_WAITS,
            Self::Spent(_) => SPENT_WAITS,
            _ => Duration::ZERO,
        }
    }

    /// Whether this is what somebody knows from the mail about `said`. Where there are several, the
    /// newest of them can be over, and then the others are nothing new.
    fn is_known_from(&self, said: i64) -> bool {
        match self {
            Self::LineDown(_) | Self::Spent(_) => self.about() <= said,
            _ => self.about() == said,
        }
    }

    fn is_about_the_engine(&self) -> bool {
        matches!(self, Self::Engine { .. } | Self::EngineComesAndGoes)
    }

    /// The next update is something new, also on the same day. So is the next line that fails.
    fn about(&self) -> i64 {
        match self {
            Self::Engine { since, .. } => unix_seconds(*since),
            Self::Trial { file, .. } => unix_seconds(*file),
            Self::LineDown(lines) => {
                let since = lines.iter().map(|line| unix_seconds(line.since));
                since.max().unwrap_or_default()
            }
            Self::Spent(spent) => {
                let at = spent.iter().map(|spent| unix_seconds(spent.at));
                at.max().unwrap_or_default()
            }
            _ => 0,
        }
    }
}

pub struct Warnings {
    pub engine: Engine,
    pub gate: Gate,
    pub fronts: Fronts,
    pub db: Db,
    pub mailer: Arc<Mailer>,
    pub caretaker: Option<Caretaker>,
    pub data_dir: PathBuf,
    pub rules: WarningRules,
}

/// What is known about one word.
#[derive(Default)]
struct Known {
    /// What was mailed last, and when. This is in the database as well, unless its disk is full.
    said: Option<(i64, SystemTime)>,
    /// Whether there may be something in the database.
    is_saved: bool,
    logged: Option<(i64, Instant)>,
    /// How long the next try waits, and until when, since the last one has failed.
    failing: Option<(Duration, Instant)>,
}

/// What the engine has shown of itself last. One that ends again and again shows something else at
/// each try, so the best of the last minute counts. Nor does it count as gone at once when somebody
/// puts another release in its place. With the time between two tries, the mail that it is gone
/// comes about two minutes after the last sign of it.
#[derive(Default)]
struct Signs {
    unsure: Option<(LinkTrouble, Instant)>,
    runs: Option<(LinkTrouble, Instant)>,
}

impl Signs {
    fn add(&mut self, trouble: LinkTrouble) {
        let sign = match trouble.sign() {
            Sign::Nothing => return,
            Sign::Unsure => &mut self.unsure,
            Sign::Runs => &mut self.runs,
        };
        *sign = Some((trouble, Instant::now()));
    }

    fn best(&self, within: Duration) -> Option<LinkTrouble> {
        let mut signs = [&self.runs, &self.unsure].into_iter().flatten();
        let recent = signs.find(|(_, at)| at.elapsed() < within);
        recent.map(|(trouble, _)| trouble.clone())
    }
}

/// What the loop remembers.
#[derive(Default)]
struct Past {
    known: HashMap<&'static str, Known>,
    signs: Signs,
    /// When mails about the engine went out.
    sent: Vec<Instant>,
}

fn may_say_back(sent: &mut Vec<Instant>, works_for: Duration, now: Instant) -> bool {
    sent.retain(|at| now.duration_since(*at) < DAY);
    sent.len() < MAILS_BEFORE_BACK_WAITS || works_for >= BACK_FOR_GOOD
}

impl Warnings {
    /// Runs until it is stopped from outside.
    pub async fn run(mut self) {
        let mut past = Past::default();
        // Later the disk can hang, and no mail about the engine waits for it then.
        for word in ENGINE.into_iter().chain([LOST]) {
            self.known(word, &mut past.known).await;
        }
        loop {
            // First, so that a server which ends again and again does not mail each time.
            sleep(self.rules.look_every).await;
            // Without it no phone works, so it does not wait for the others.
            if let Some(trouble) = self.look_at_engine(&mut past.signs) {
                self.tell(trouble, &mut past).await;
            }
            if self.engine.comes_and_goes() {
                self.tell(Warning::EngineComesAndGoes, &mut past).await;
            }
            for warning in self.look(SystemTime::now()).await {
                self.tell(warning, &mut past).await;
            }
            let link = self.engine.link();
            let works = link.is_up && self.engine.link_trouble().is_none();
            if works && link.lasts() >= self.rules.back_after {
                self.engine_is_back(link, &mut past).await;
            }
        }
    }

    async fn known<'a>(
        &self,
        word: &'static str,
        known: &'a mut HashMap<&'static str, Known>,
    ) -> &'a mut Known {
        match known.entry(word) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(new) => {
                // If this cannot be read, the mail comes once more, which is better than never.
                let said = self.db.warned(word).await;
                new.insert(Known {
                    is_saved: !matches!(said, Ok(None)),
                    said: said.unwrap_or_default(),
                    ..Known::default()
                })
            }
        }
    }

    fn look_at_engine(&self, signs: &mut Signs) -> Option<Warning> {
        let (link, trouble) = (self.engine.link(), self.engine.link_trouble());
        if link.is_up && trouble.is_none() {
            return None;
        }
        // It can also be connected and take no site.
        if let Some(trouble) = trouble {
            signs.add(trouble);
        }
        let gone_after = self.rules.gone_after;
        (link.lasts() >= gone_after).then(|| Warning::Engine {
            since: link.since,
            trouble: signs.best(gone_after),
        })
    }

    async fn look(&mut self, now: SystemTime) -> Vec<Warning> {
        let signed_in = self.engine.encrypted_phones();
        let certificates = self.fronts.look(now, signed_in, &self.db).await;
        let mut found: Vec<_> = certificates
            .into_iter()
            .map(|(front, trouble)| Warning::Certificate(front, trouble))
            .collect();
        let trial = self.gate.trial().await;
        if self.gate.takes_long(trial)
            && let Some(since) = self.gate.since(trial)
        {
            found.push(match trial {
                Trial::On(file) => Warning::Trial { file, since },
                Trial::Off | Trial::NoFolder => Warning::NoFolder,
            });
        }
        found.extend(self.gate.waits().map(Warning::Waits));
        let free = free_percent(&self.data_dir).await;
        let is_low = |free: &u8| *free < self.rules.least_free;
        found.extend(free.filter(is_low).map(Warning::Disk));
        // If the database cannot be read, others say so.
        let lines = self.db.lines_without_password().await.unwrap_or_default();
        if !lines.is_empty() {
            let names = lines.into_iter().map(|line| line.name);
            found.push(Warning::LinePassword(names.collect()));
        }
        let lines = self.db.callbacks_without_phone().await.unwrap_or_default();
        if !lines.is_empty() {
            found.push(Warning::CallbackWithoutPhone(lines));
        }
        if let Some(now) = self.engine.lines() {
            found.extend(self.look_at_lines(now.lines).await);
            let spent = self.db.spent_lately(SystemTime::now()).await;
            let spent = spent.unwrap_or_default();
            if !spent.is_empty() {
                found.push(Warning::Spent(spent));
            }
        }
        found
    }

    async fn look_at_lines(&self, lines: Vec<LineStatus>) -> Vec<Warning> {
        let known = self.db.lines().await.unwrap_or_default();
        let mut lines: Vec<_> = lines
            .into_iter()
            .filter_map(|status| {
                let line = known.iter().find(|line| line.id == status.trunk)?;
                Some((line.name.clone(), status))
            })
            .collect();
        let names = |is_so: fn(&LineStatus) -> bool| -> Vec<_> {
            let lines = lines.iter().filter(|(_, status)| is_so(status));
            lines.map(|(name, _)| name.clone()).collect()
        };
        let (held_back, elsewhere) = (names(|it| it.held_back), names(|it| it.signed_in_elsewhere));
        let unlisted: Vec<_> = lines
            .iter_mut()
            .filter(|(_, status)| !status.unlisted.is_empty())
            .map(|(name, status)| (name.clone(), std::mem::take(&mut status.unlisted)))
            .collect();
        let down = lines.into_iter().filter_map(|(line, status)| {
            let since = SystemTime::from(status.since);
            let lasts = since.elapsed().unwrap_or_default();
            // One that is held back has a mail of its own.
            let is_down = status.state != TrunkState::Ready && !status.held_back;
            (is_down && lasts >= self.rules.down_after).then_some(Down {
                line,
                state: status.state,
                since,
                why: status.why_failed,
            })
        });
        let down: Vec<_> = down.collect();
        let all = [
            (!down.is_empty()).then_some(Warning::LineDown(down)),
            (!held_back.is_empty()).then_some(Warning::LineHeldBack(held_back)),
            (!elsewhere.is_empty()).then_some(Warning::LineElsewhere(elsewhere)),
            (!unlisted.is_empty()).then_some(Warning::LineUnlisted(unlisted)),
        ];
        all.into_iter().flatten().collect()
    }

    async fn tell(&self, mut warning: Warning, past: &mut Past) {
        let known = self.known(warning.word(), &mut past.known).await;
        if let (Warning::Engine { since, .. }, Some((first, _))) = (&mut warning, known.said) {
            // It has not been back since that mail, but for a moment, or this server was away.
            *since = from_unix_seconds(first);
        }
        let (word, about) = (warning.word(), warning.about());
        let now = SystemTime::now();
        // A clock that was wrong must not keep it quiet for years.
        let is_within = |at: SystemTime, time: Duration| {
            let ago = now.duration_since(at);
            ago.is_ok_and(|ago| ago < time)
        };
        if known.said.is_some_and(|(it, at)| {
            let is_known = warning.is_known_from(it) && is_within(at, self.rules.again);
            is_known || is_within(at, warning.waits())
        }) {
            return;
        }
        let was_logged = known.logged.is_some_and(|(it, at)| {
            // Also when no mail gets through.
            warning.is_known_from(it) && at.elapsed() < self.rules.again
        });
        if !was_logged {
            warn!("{}", self.line(&warning));
            known.logged = Some((about, Instant::now()));
        }
        let Some(caretaker) = &self.caretaker else {
            known.said = Some((about, now));
            return;
        };
        let letter = caretaker.warning(&warning);
        if !self.send(caretaker, letter, known).await {
            return;
        }
        if warning.is_about_the_engine() {
            past.sent.push(Instant::now());
        }
        known.said = Some((about, now));
        known.is_saved = true;
        if let Err(error) = self.db.set_warned(word, about, now).await {
            debug!(%error, "after a new start, the same mail comes again");
        }
    }

    /// Whoever knows that the engine was gone hears that it is back. The next time is something new
    /// then, also on the same day.
    async fn engine_is_back(&self, link: Link, past: &mut Past) {
        let mut said = Vec::new();
        for word in ENGINE {
            said.extend(self.known(word, &mut past.known).await.said);
        }
        let began = said.into_iter().map(|(began, _)| began).min();
        if let (Some(began), Some(caretaker)) = (began, &self.caretaker) {
            let letter = caretaker.engine_is_back(from_unix_seconds(began), link.since);
            let known = past.known.entry(BACK).or_default();
            // Until it goes out the outage is not over, so the last mail is never this one while
            // the engine is gone.
            if !may_say_back(&mut past.sent, link.lasts(), Instant::now())
                || !self.send(caretaker, letter, known).await
            {
                return;
            }
            past.sent.push(Instant::now());
        }
        for word in ENGINE {
            let known = self.known(word, &mut past.known).await;
            *known = Known {
                is_saved: known.is_saved,
                ..Known::default()
            };
            if known.is_saved {
                // If this fails, it is tried again at the next look.
                known.is_saved = self.db.forget_warned(word).await.is_err();
            }
        }
    }

    /// Whether it has gone out. After one that has not, the next try waits.
    async fn send(&self, caretaker: &Caretaker, letter: Letter, known: &mut Known) -> bool {
        let last = known.failing;
        if last.is_some_and(|(_, until)| until > Instant::now()) {
            return false;
        }
        let sent = self.mailer.send_letter(&caretaker.address, letter).await;
        let wait = next_wait(last.map(|(wait, _)| wait), self.rules.try_again);
        known.failing = sent.is_err().then(|| (wait, Instant::now() + wait));
        sent.is_ok()
    }

    fn line(&self, warning: &Warning) -> String {
        match warning {
            Warning::Engine { trouble: None, .. } => {
                "the call engine has not been reached for longer than a minute, so phones may not \
                 work"
                    .into()
            }
            Warning::Engine {
                trouble: Some(trouble),
                ..
            } => format!(
                "this server has not worked with the call engine for longer than a minute: {}",
                trouble.reason
            ),
            Warning::EngineComesAndGoes => {
                "the call engine was lost three times within an hour".into()
            }
            Warning::Trial { file, .. } => self.gate.why(Shut::Trial(Trial::On(*file))),
            Warning::LinePassword(lines) => format!(
                "the file \"totp-key\" is not the one that the passwords of phone lines were saved \
                 with, so {} of them cannot be read",
                lines.len()
            ),
            Warning::CallbackWithoutPhone(lines) => format!(
                "the extension that is to be rung when emergency services call back has no phone, \
                 on so many phone lines: {}",
                lines.len()
            ),
            Warning::LineDown(lines) => format!(
                "the provider does not answer as it should, on so many phone lines: {}",
                lines.len()
            ),
            Warning::LineHeldBack(lines) => format!(
                "this machine may be a copy, so {} phone lines do not sign in and get no calls",
                lines.len()
            ),
            Warning::LineElsewhere(lines) => format!(
                "somebody else is signed in at the provider with the names of {} phone lines",
                lines.len()
            ),
            Warning::LineUnlisted(lines) => format!(
                "providers use addresses that are not in the networks of their lines, on so many \
                 phone lines: {}",
                lines.len()
            ),
            Warning::Spent(spent) => {
                let most = spent.iter().map(|spent| spent.percent).max();
                format!(
                    "minutes for calls to the outside are used up: {} percent of one of the limits",
                    most.unwrap_or_default()
                )
            }
            Warning::NoFolder => self.gate.why(Shut::Trial(Trial::NoFolder)),
            Warning::Waits(waits) => self.gate.why(Shut::Data(*waits)),
            Warning::Certificate(front, trouble) => {
                let front = front.name();
                match trouble {
                    Trouble::Missing => {
                        format!("the front \"{front}\" has no certificate that it can use")
                    }
                    Trouble::Refused => {
                        format!("the front \"{front}\" refuses its newest certificate")
                    }
                    Trouble::Ends(at) => {
                        let at = rfc3339(*at);
                        format!("the end of the certificate of the front \"{front}\" is {at}")
                    }
                    Trouble::RefusedByPhones { .. } => {
                        format!("desk phones may refuse the certificate of the front \"{front}\"")
                    }
                }
            }
            Warning::Disk(free) => format!("only {free} % of the disk with the data is free"),
        }
    }
}

fn next_wait(last: Option<Duration>, first: Duration) -> Duration {
    let wait = last.map_or(first, |last| last.saturating_mul(2));
    wait.min(LONGEST_WAIT)
}

/// How much of the disk with this folder is free. `None` if nobody can say.
pub async fn free_percent(folder: &Path) -> Option<u8> {
    let folder = folder.to_owned();
    let free = spawn_blocking(move || files::free_percent(&folder)).await;
    free.ok()?.ok()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use jiff::tz::TimeZone;
    use sqlx::{ConnectOptions, sqlite::SqliteConnectOptions};
    use tempfile::TempDir;

    use ::types::{Dialled, JournalId, Timestamp, TrunkId};
    use link::{Budget, Store};

    use super::*;
    use crate::{
        certificates::Refusal,
        db::{
            Caller, JournalEntry, NewDevice, Whose,
            test_lines::{add_new, another, called, first, two_in},
        },
        fake_engine::phone,
        mail::{
            MailTiming,
            fake::{FakeServer, Mood},
        },
        test_log::capture,
        time::local_minute,
        types::{
            DisplayName, ExtensionNumber, MailAddress, SipDigest, new_device_id, new_password,
        },
        voicemail::{Voicemail, VoicemailRules, office::until},
    };

    const MINUTE: Duration = Duration::from_secs(60);

    const QUICK: WarningRules = WarningRules {
        look_every: Duration::from_millis(5),
        try_again: Duration::from_millis(5),
        again: Duration::from_secs(24 * 60 * 60),
        least_free: 0,
        gone_after: MINUTE,
        back_after: Duration::from_secs(10 * 60),
        down_after: Duration::from_secs(10 * 60),
    };

    struct Site {
        dir: TempDir,
        db: Db,
        mails: FakeServer,
        engine: Engine,
    }

    impl Site {
        async fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let db = Db::open(&dir.path().join("test.db")).await.unwrap();
            for folder in ["trial", "problem/web", "problem/phones"] {
                fs::create_dir_all(dir.path().join(folder)).unwrap();
            }
            let mails = FakeServer::start().await;
            let engine = Engine::for_tests();
            engine.has_link(true, Duration::ZERO);
            Self {
                dir,
                db,
                mails,
                engine,
            }
        }

        fn warnings(&self, waits: Option<Waits>, rules: WarningRules) -> Warnings {
            let mailer = Mailer::new(
                &self.mails.settings(),
                Some(&"https://pbx.example".parse().unwrap()),
                TimeZone::UTC,
                self.db.clone(),
                Arc::new(Voicemail::new(VoicemailRules::default())),
                Arc::default(),
                MailTiming::default(),
            );
            Warnings {
                engine: self.engine.clone(),
                gate: Gate::for_tests(self.dir.path(), waits),
                fronts: Fronts::new(self.dir.path().join("problem")),
                db: self.db.clone(),
                mailer: Arc::new(mailer),
                caretaker: Some(Caretaker {
                    address: MailAddress::parse("casey@office.example").unwrap(),
                    url: None,
                    zone: TimeZone::UTC,
                }),
                data_dir: self.dir.path().into(),
                rules,
            }
        }

        async fn until_mails(&self, count: usize) {
            until(|| async { (self.mails.received().len() >= count).then_some(()) }).await;
        }

        async fn sql(&self, statement: &str) {
            let options = SqliteConnectOptions::new().filename(self.dir.path().join("test.db"));
            let mut database = options.connect().await.unwrap();
            let done = sqlx::raw_sql(statement).execute(&mut database);
            done.await.unwrap();
        }

        /// Runs until there are so many mails and the database knows of these, and then for long
        /// enough to look many times.
        async fn after(&self, warnings: Warnings, mails: usize, known: &[&str]) -> Vec<String> {
            let running = tokio::spawn(warnings.run());
            self.until_mails(mails).await;
            for word in known {
                let is_known = || async {
                    let (_, at) = self.db.warned(word).await.unwrap()?;
                    let minute = Duration::from_secs(60);
                    at.elapsed().is_ok_and(|ago| ago < minute).then_some(())
                };
                until(is_known).await;
            }
            a_while().await;
            running.abort();
            self.mails.subjects()
        }

        /// What a front has written.
        fn says(&self, front: Front, text: &str) {
            let folder = self.dir.path().join("problem").join(front.name());
            fs::write(folder.join("problem"), text).unwrap();
        }

        fn is_on_trial_since(&self, since: SystemTime) {
            let file = fs::File::create(self.dir.path().join("trial/trial")).unwrap();
            file.set_modified(since).unwrap();
        }
    }

    const OLDER: &str = "The server waits, because its data may be an older copy";
    const TRIAL: &str = "An update is still on trial";
    const DISK: &str = "The disk with the server's data is nearly full";
    const NO_ENGINE: &str = "Phones may not work, because the call engine is gone";
    const NO_ENTRY: &str = "Phones may work or not. Try a call";
    const NO_CHANGES: &str = "The call engine and the server do not work together";
    const IS_BACK: &str = "The call engine is back";
    const IS_LOST: &str = "The call engine keeps going away, and calls may be cut off";
    const ENDS: &str = "The certificate for the web pages ends soon";

    /// Long enough to look many times.
    async fn a_while() {
        sleep(QUICK.look_every * 40).await;
    }

    #[test]
    fn the_rules_of_the_contract() {
        let rules = WarningRules::default();
        assert_eq!(rules.again, Duration::from_secs(86_400));
        assert_eq!(rules.least_free, 10);
        assert_eq!(rules.gone_after, Duration::from_secs(60));
        assert_eq!(rules.back_after, Duration::from_secs(600));
        assert_eq!(rules.down_after, Duration::from_secs(600));
        // So the mail goes out well within the second minute.
        assert!(rules.look_every <= Duration::from_secs(20));
    }

    #[test]
    fn a_mail_server_that_is_back_is_found_within_an_hour() {
        let mut last = None;
        let waits = [10, 20, 40, 60, 60].map(|minutes| {
            let wait = next_wait(last, WarningRules::default().try_again);
            last = Some(wait);
            (wait, minutes * MINUTE)
        });
        assert!(waits.iter().all(|(wait, right)| wait == right), "{waits:?}");
    }

    #[tokio::test]
    async fn each_word_is_mailed_once_a_day() {
        let site = Site::new().await;
        assert_eq!(
            site.after(site.warnings(None, QUICK), 0, &[]).await,
            [""; 0]
        );
        let waits = Some(Waits::OlderCopy);
        let full = WarningRules {
            least_free: 101,
            ..QUICK
        };
        let both = ["older_copy", "disk"];
        let warnings = site.warnings(waits, full.clone());
        let mut subjects = site.after(warnings, 2, &both).await;
        subjects.sort();
        assert_eq!(subjects, [DISK, OLDER]);
        // Also after a new start.
        let warnings = site.warnings(waits, full.clone());
        let subjects = site.after(warnings, 2, &both).await;
        assert_eq!(subjects.len(), 2);

        // It is another word, so it comes at once.
        let warnings = site.warnings(Some(Waits::NoMachine), full);
        let subjects = site.after(warnings, 3, &["no_machine"]).await;
        assert_eq!(subjects[2..], ["The ID of this machine could not be read"]);
        for wrong in ["at - 86401", "at + 86401"] {
            // A day has gone by, or the clock was wrong.
            let before = site.mails.received().len();
            site.sql(&format!(
                "UPDATE warned SET at = {wrong} WHERE word = 'older_copy'"
            ))
            .await;
            let warnings = site.warnings(waits, QUICK);
            let subjects = site.after(warnings, before + 1, &["older_copy"]).await;
            assert_eq!(subjects[before..], [OLDER], "{wrong}");
        }
    }

    #[tokio::test]
    async fn an_update_that_nobody_ends_is_mailed() {
        let site = Site::new().await;
        let day = Duration::from_secs(24 * 60 * 60);
        site.is_on_trial_since(SystemTime::now());
        assert_eq!(
            site.after(site.warnings(None, QUICK), 0, &[]).await,
            [""; 0]
        );
        let first = SystemTime::UNIX_EPOCH + 20_000 * day;
        site.is_on_trial_since(first);
        let warnings = site.warnings(None, QUICK);
        assert_eq!(site.after(warnings, 1, &[]).await, [TRIAL]);
        let mail = site.mails.received().remove(0);
        assert_eq!(mail.to, ["casey@office.example"]);
        let text = mail.text.replace("=\r\n", "");
        assert!(text.contains("since 4 Oct 2024, 00:00."), "{text}");
        assert!(text.contains("The way back goes on 11 Oct 2024"), "{text}");
        // The next one.
        site.is_on_trial_since(first + day);
        let warnings = site.warnings(None, QUICK);
        assert_eq!(site.after(warnings, 2, &[]).await, [TRIAL; 2]);
    }

    #[tokio::test]
    async fn a_certificate_that_ends_soon_is_mailed_each_day() {
        let site = Site::new().await;
        let in_a_week = SystemTime::now() + Duration::from_secs(7 * 24 * 60 * 60);
        site.says(Front::Web, &format!("ends 1 {}\n", unix_seconds(in_a_week)));
        let running = tokio::spawn(site.warnings(None, QUICK).run());
        site.until_mails(1).await;
        a_while().await;
        assert_eq!(site.mails.subjects(), [ENDS]);
        // Another one in between changes nothing about that.
        site.says(Front::Web, "");
        a_while().await;
        site.says(Front::Web, &format!("ends 1 {}\n", unix_seconds(in_a_week)));
        a_while().await;
        running.abort();
        assert_eq!(site.mails.subjects(), [ENDS]);
        site.sql("UPDATE warned SET at = at - 86401").await;
        let warnings = site.warnings(None, QUICK);
        assert_eq!(site.after(warnings, 2, &["web_ends"]).await, [ENDS; 2]);
    }

    /// Each is another thing to do.
    #[tokio::test]
    async fn every_trouble_of_every_front_has_its_own_mail() {
        let site = Site::new().await;
        let ends = unix_seconds(SystemTime::now());
        site.says(Front::Web, &format!("current_refused 1 1\nends 1 {ends}\n"));
        site.says(
            Front::Phones,
            &format!("current_refused 1 1\nends 1 {ends}\n"),
        );
        let words = ["web_refused", "web_ends", "phones_refused", "phones_ends"];
        site.after(site.warnings(None, QUICK), 4, &words).await;
        site.says(Front::Web, "no_certificate 1 1\n");
        site.says(Front::Phones, "no_certificate 1 1\n");
        let words = ["web_missing", "phones_missing"];
        let subjects = site.after(site.warnings(None, QUICK), 6, &words).await;
        assert_eq!(
            subjects,
            [
                "The newest certificate for the web pages is refused",
                "The certificate for the web pages has ended",
                "The newest certificate for desk phones over the internet is refused",
                "The certificate for desk phones over the internet has ended",
                "There is no certificate for the web pages",
                "There is no certificate for desk phones over the internet",
            ]
        );
    }

    #[tokio::test]
    async fn only_phones_that_were_connected_with_encryption_count_as_gone() {
        let site = Site::new().await;
        let [encrypted, open] = ["101", "102"].map(|number| (number, new_device_id()));
        for (number, username) in [&encrypted, &open] {
            let digest = SipDigest::new(username, &new_password());
            let number = ExtensionNumber::parse(number).unwrap();
            let name = DisplayName::parse("Reception").unwrap();
            let desk = NewDevice {
                username,
                digest: &digest,
            };
            let by = Caller::admin();
            let added = site.db.create_extension(&by, &number, &name, desk);
            added.await.unwrap();
        }
        let mut warnings = site.warnings(None, QUICK);
        let now = SystemTime::now();
        let mut both = [&encrypted.1, &open.1].map(phone);
        both[0].address = ::types::Where::Front(both[0].address.ip());
        site.engine.has_phones(both.into());
        assert_eq!(warnings.look(now).await, []);
        site.engine.has_phones(Vec::new());
        assert_eq!(warnings.look(now).await, []);
        let later = now + 5 * MINUTE;
        let text = format!("phone_expired 1 {}\n", unix_seconds(later));
        site.says(Front::Phones, &text);
        let gone = Trouble::RefusedByPhones {
            why: vec![Refusal::Ended],
            gone: vec![ExtensionNumber::parse(encrypted.0).unwrap()],
        };
        let expected = Warning::Certificate(Front::Phones, gone);
        assert_eq!(expected.word(), "refused_by_phones");
        assert_eq!(warnings.look(later).await, [expected]);
    }

    /// Also over a new start of the server, and when the engine is there for a moment.
    #[tokio::test]
    async fn an_engine_that_is_gone_brings_one_mail_and_one_when_it_is_back() {
        let site = Site::new().await;
        let after = async |mails, known: &[&str]| {
            site.after(site.warnings(None, QUICK), mails, known).await
        };
        site.engine.has_link(false, MINUTE / 2);
        assert_eq!(after(0, &[]).await, [""; 0], "it may only start anew");
        site.engine.has_link(false, MINUTE);
        assert_eq!(after(1, &["engine"]).await, [NO_ENGINE]);
        assert_eq!(after(1, &[]).await, [NO_ENGINE], "after a new start");
        site.engine.has_link(true, 5 * MINUTE);
        assert_eq!(
            after(1, &[]).await,
            [NO_ENGINE],
            "it may soon be gone again"
        );
        site.engine.has_link(false, 2 * MINUTE);
        assert_eq!(after(1, &[]).await, [NO_ENGINE], "this is still the same");

        site.engine.has_link(true, 10 * MINUTE);
        assert_eq!(after(2, &[]).await, [NO_ENGINE, IS_BACK]);
        assert_eq!(site.db.warned("engine").await.unwrap(), None);
        // The next time is something new, on the same day.
        site.engine.has_link(false, MINUTE);
        assert_eq!(after(3, &["engine"]).await, [NO_ENGINE, IS_BACK, NO_ENGINE]);
    }

    /// Whoever has read that calls go on has to hear when they do not, and not only the next day.
    #[tokio::test]
    async fn whatever_an_engine_can_be_has_its_own_mail_within_one_outage() {
        let site = Site::new().await;
        let rules = WarningRules {
            gone_after: Duration::from_millis(300),
            ..QUICK
        };
        site.engine.has_link(false, MINUTE);
        site.engine.has_trouble("other_version");
        let running = tokio::spawn(site.warnings(None, rules).run());
        let mut expected = Vec::new();
        for (kind, subject) in [
            ("other_version", NO_CHANGES),
            ("another_server", NO_ENTRY),
            ("unreachable", NO_ENGINE),
        ] {
            site.engine.has_trouble(kind);
            expected.push(subject);
            site.until_mails(expected.len()).await;
            a_while().await;
            assert_eq!(site.mails.subjects(), expected);
        }
        for kind in ["other_version", "silent", "wrong_user", "unreachable"] {
            site.engine.has_trouble(kind);
            sleep(Duration::from_millis(400)).await;
        }
        assert_eq!(site.mails.subjects(), expected, "each of them once");

        // One mail ends them all, and the next outage is something new.
        site.engine.has_trouble(None);
        site.engine.has_link(true, 10 * MINUTE);
        site.until_mails(4).await;
        a_while().await;
        assert_eq!(site.mails.subjects()[3..], [IS_BACK]);
        for word in ENGINE {
            assert_eq!(site.db.warned(word).await.unwrap(), None, "{word}");
        }
        site.engine.has_link(false, MINUTE);
        site.until_mails(5).await;
        running.abort();
        assert_eq!(site.mails.subjects()[4..], [NO_ENGINE]);
    }

    /// The office cannot change anything then, and a phone that was removed goes on working.
    #[tokio::test]
    async fn an_engine_that_is_connected_and_takes_no_site_is_not_back() {
        let site = Site::new().await;
        site.engine.has_trouble("other_database");
        site.engine.has_link(true, MINUTE / 2);
        assert_eq!(
            site.after(site.warnings(None, QUICK), 0, &[]).await,
            [""; 0]
        );
        for lasts in [MINUTE, 10 * MINUTE] {
            site.engine.has_link(true, lasts);
            let warnings = site.warnings(None, QUICK);
            let subjects = site.after(warnings, 1, &["engine_apart"]).await;
            assert_eq!(subjects, [NO_CHANGES]);
        }
    }

    /// It is never away for a minute.
    #[tokio::test]
    async fn an_engine_that_was_lost_three_times_within_an_hour_is_mailed_once_a_day() {
        let site = Site::new().await;
        site.engine.was_lost(60 * MINUTE);
        assert_eq!(
            site.after(site.warnings(None, QUICK), 0, &[]).await,
            [""; 0]
        );
        site.engine.was_lost(59 * MINUTE);
        let warnings = site.warnings(None, QUICK);
        let subjects = site.after(warnings, 1, &["engine_lost"]).await;
        assert_eq!(subjects, [IS_LOST]);
        // Ten minutes without a break change nothing about that.
        site.engine.has_link(true, 10 * MINUTE);
        let subjects = site.after(site.warnings(None, QUICK), 1, &[]).await;
        assert_eq!(subjects, [IS_LOST]);
    }

    #[test]
    fn after_four_mails_within_a_day_none_says_that_the_engine_is_back() {
        let start = Instant::now();
        let hour = 60 * MINUTE;
        let mut sent = vec![start, start + hour, start + 2 * hour];
        assert!(may_say_back(&mut sent, 5 * hour, start + 3 * hour));
        sent.push(start + 3 * hour);
        assert!(!may_say_back(&mut sent, 5 * hour, start + 3 * hour));
        assert!(!may_say_back(&mut sent, 5 * hour, start + 23 * hour));
        assert!(may_say_back(&mut sent, 6 * hour, start + 23 * hour));
        assert!(may_say_back(&mut sent, 5 * hour, start + 24 * hour));
    }

    /// Whoever sees that all is well would hear nothing of the next outage before the next day.
    #[tokio::test]
    async fn after_six_hours_without_a_break_the_next_outage_is_something_new() {
        let site = Site::new().await;
        let running = tokio::spawn(site.warnings(None, QUICK).run());
        let mut expected = Vec::new();
        for _ in 0..2 {
            for (is_up, lasts, subject) in
                [(false, MINUTE, NO_ENGINE), (true, 10 * MINUTE, IS_BACK)]
            {
                site.engine.has_link(is_up, lasts);
                expected.push(subject);
                site.until_mails(expected.len()).await;
            }
        }
        site.engine.has_link(false, MINUTE);
        expected.push(NO_ENGINE);
        site.until_mails(5).await;
        site.engine.has_link(true, 359 * MINUTE);
        a_while().await;
        assert_eq!(site.mails.subjects(), expected);

        site.engine.has_link(true, 360 * MINUTE);
        expected.push(IS_BACK);
        site.until_mails(6).await;
        site.engine.has_link(false, MINUTE);
        expected.push(NO_ENGINE);
        site.until_mails(7).await;
        a_while().await;
        running.abort();
        assert_eq!(site.mails.subjects(), expected);
    }

    #[test]
    fn the_best_sign_of_the_last_minute_counts() {
        let trouble = |kind| LinkTrouble {
            kind,
            reason: "Something is wrong.".into(),
        };
        let mut signs = Signs::default();
        signs.add(trouble("unreachable"));
        assert_eq!(signs.best(MINUTE), None);
        signs.add(trouble("another_server"));
        signs.add(trouble("silent"));
        assert_eq!(signs.best(MINUTE), Some(trouble("another_server")));
        signs.add(trouble("other_version"));
        signs.add(trouble("wrong_user"));
        signs.add(trouble("unreachable"));
        assert_eq!(signs.best(MINUTE), Some(trouble("other_version")));
        assert_eq!(signs.best(Duration::ZERO), None);
    }

    #[tokio::test]
    async fn a_server_that_goes_on_tells_each_time_as_well() {
        let site = Site::new().await;
        let running = tokio::spawn(site.warnings(None, QUICK).run());
        let mut expected = Vec::new();
        for (is_up, lasts, subject) in [
            (false, MINUTE, NO_ENGINE),
            (true, 10 * MINUTE, IS_BACK),
            (false, MINUTE, NO_ENGINE),
            (true, 10 * MINUTE, IS_BACK),
        ] {
            site.engine.has_link(is_up, lasts);
            expected.push(subject);
            site.until_mails(expected.len()).await;
            a_while().await;
            assert_eq!(site.mails.subjects(), expected);
        }
        // After that many, only the mail that it is back waits.
        site.engine.was_lost(59 * MINUTE);
        site.until_mails(5).await;
        site.engine.has_link(false, MINUTE);
        site.until_mails(6).await;
        expected.extend([IS_LOST, NO_ENGINE]);
        for (is_up, lasts) in [(true, 10 * MINUTE), (false, MINUTE)] {
            site.engine.has_link(is_up, lasts);
            a_while().await;
        }
        running.abort();
        assert_eq!(site.mails.subjects(), expected);
    }

    #[tokio::test]
    async fn both_mails_say_when_the_engine_was_there_last() {
        let site = Site::new().await;
        let text = |n: usize| site.mails.received()[n].text.replace("=\r\n", "");
        let first = SystemTime::now() - 90 * MINUTE;
        let known = site.db.set_warned("engine", unix_seconds(first), first);
        known.await.unwrap();
        site.sql("UPDATE warned SET at = at - 86401").await;
        // This server has started a minute ago.
        site.engine.has_link(false, MINUTE);
        site.after(site.warnings(None, QUICK), 1, &["engine"]).await;
        let first = local_minute(first, &TimeZone::UTC);
        let mail = text(0);
        assert!(mail.contains(&format!("began on {first}.")), "{mail}");

        site.engine.has_link(true, 10 * MINUTE);
        let back = local_minute(site.engine.link().since, &TimeZone::UTC);
        site.after(site.warnings(None, QUICK), 2, &[]).await;
        let mail = text(1);
        assert!(mail.contains(&format!("again since {back}.")), "{mail}");
        assert!(mail.contains(&format!("began on {first}.")), "{mail}");
    }

    #[tokio::test]
    async fn an_engine_that_is_back_before_a_mail_got_through_brings_none() {
        let site = Site::new().await;
        site.mails.is(Mood::HangsUp);
        site.engine.has_link(false, MINUTE);
        let running = tokio::spawn(site.warnings(None, QUICK).run());
        until(|| async { (site.mails.connections() >= 2).then_some(()) }).await;
        site.engine.has_link(true, 10 * MINUTE);
        // One can still be on its way.
        a_while().await;
        site.mails.is(Mood::Good);
        a_while().await;
        running.abort();
        assert_eq!(site.mails.subjects(), [""; 0]);
    }

    /// Whoever knows that it was gone would otherwise go to the office for nothing.
    #[tokio::test]
    async fn the_mail_that_it_is_back_is_tried_again() {
        let site = Site::new().await;
        site.engine.has_link(false, MINUTE);
        let running = tokio::spawn(site.warnings(None, QUICK).run());
        site.until_mails(1).await;
        site.mails.is(Mood::HangsUp);
        let before = site.mails.connections();
        site.engine.has_link(true, 10 * MINUTE);
        until(|| async { (site.mails.connections() >= before + 2).then_some(()) }).await;
        site.mails.is(Mood::Good);
        site.until_mails(2).await;
        a_while().await;
        running.abort();
        assert_eq!(site.mails.subjects(), [NO_ENGINE, IS_BACK]);
    }

    /// Or the next time would bring no mail after a new start of the server.
    #[tokio::test]
    async fn what_could_not_be_forgotten_is_forgotten_later() {
        let site = Site::new().await;
        site.engine.has_link(false, MINUTE);
        let warnings = site.warnings(None, QUICK);
        assert_eq!(site.after(warnings, 1, &["engine"]).await, [NO_ENGINE]);
        site.sql(
            "CREATE TRIGGER full BEFORE DELETE ON warned \
             BEGIN SELECT RAISE(ABORT, 'no room'); END",
        )
        .await;
        site.engine.has_link(true, 10 * MINUTE);
        let running = tokio::spawn(site.warnings(None, QUICK).run());
        site.until_mails(2).await;
        a_while().await;
        assert!(site.db.warned("engine").await.unwrap().is_some());
        site.sql("DROP TRIGGER full").await;
        let forgotten = || async {
            let known = site.db.warned("engine").await.unwrap();
            known.is_none().then_some(())
        };
        until(forgotten).await;
        running.abort();
        assert_eq!(site.mails.subjects(), [NO_ENGINE, IS_BACK]);
    }

    #[tokio::test]
    async fn the_database_is_not_asked_before_a_mail_about_the_engine() {
        let site = Site::new().await;
        let now = SystemTime::now();
        let known = site.db.set_warned("engine", unix_seconds(now), now);
        known.await.unwrap();
        let running = tokio::spawn(site.warnings(None, QUICK).run());
        a_while().await;
        site.sql("ALTER TABLE warned RENAME TO away").await;
        site.engine.has_link(false, MINUTE);
        a_while().await;
        running.abort();
        assert_eq!(site.mails.subjects(), [""; 0], "it knows this one");
    }

    impl Site {
        /// With the lines "Reception" and "Sales".
        async fn with_lines() -> (Self, [TrunkId; 2]) {
            let mut site = Self::new().await;
            site.db = two_in(site.db).await;
            let reception = add_new(&site.db, first()).await.unwrap().id;
            let sales = add_new(&site.db, another("Sales", "07 5550 0002")).await;
            let sales = sales.unwrap().id;
            (site, [reception, sales])
        }

        /// As if the last mail about this had gone out so much earlier.
        async fn time_goes_on(&self, word: &str, by: Duration) {
            let by = by.as_secs();
            let sql = format!("UPDATE warned SET at = at - {by} WHERE word = '{word}'");
            self.sql(&sql).await;
        }

        async fn has_spent(&self, seq: u64, ago: Duration, what: Budget, percent: u8) {
            let entry = JournalEntry {
                store: Store::Lines,
                seq,
                at: Timestamp::try_from(SystemTime::now() - ago).unwrap(),
                entry: Ok(link::Entry::Spent { what, percent }),
            };
            let journal = JournalId::parse(&"a".repeat(32)).unwrap();
            self.db.save_journal(journal, &[entry]).await.unwrap();
        }
    }

    /// It has been like this for so long.
    fn line_is(trunk: TrunkId, state: TrunkState, lasts: Duration) -> LineStatus {
        LineStatus {
            trunk,
            state,
            since: Timestamp::try_from(SystemTime::now() - lasts).unwrap(),
            calls: 0,
            minutes: 0,
            seen_at: None,
            seen_port: None,
            unlisted: Vec::new(),
            unknown: Vec::new(),
            lacks_password: false,
            signed_in_elsewhere: false,
            held_back: false,
            why_failed: None,
        }
    }

    const DOWN: &str = "A phone line does not work";
    const SOME: &str = "Most of the minutes for calls to the outside are used up";
    const ALL: &str = "Minutes for calls to the outside are used up";

    #[tokio::test]
    async fn each_trouble_of_a_line_is_told_with_its_name() {
        let (site, [reception, sales]) = Site::with_lines().await;
        let mut warnings = site.warnings(None, QUICK);
        let mut look = async |lines: Vec<LineStatus>| {
            site.engine.has_lines(lines);
            warnings.look(SystemTime::now()).await
        };
        let ready = |line| line_is(line, TrunkState::Ready, 60 * MINUTE);
        assert_eq!(look(vec![ready(reception), ready(sales)]).await, []);
        // What was changed a moment ago has some time to sign in.
        let fresh = line_is(sales, TrunkState::NoReply, 9 * MINUTE);
        assert_eq!(look(vec![ready(reception), fresh]).await, []);
        // The engine can still have one that is gone here.
        let gone = line_is(TrunkId(7), TrunkState::NoReply, 60 * MINUTE);
        assert_eq!(look(vec![gone]).await, []);

        let failed = LineStatus {
            why_failed: Some("The provider answers with 403.".into()),
            ..line_is(sales, TrunkState::SignInFailed, 10 * MINUTE)
        };
        let down = Down {
            line: called("Sales"),
            state: TrunkState::SignInFailed,
            since: failed.since.into(),
            why: failed.why_failed.clone(),
        };
        let found = look(vec![ready(reception), failed]).await;
        assert_eq!(found, [Warning::LineDown(vec![down])]);

        let held_back = LineStatus {
            held_back: true,
            ..line_is(reception, TrunkState::NoReply, 60 * MINUTE)
        };
        let provider = "198.51.100.7".parse().unwrap();
        let odd = LineStatus {
            signed_in_elsewhere: true,
            unlisted: vec![provider],
            // Strangers can call any number.
            unknown: vec![Dialled::parse("0755509999").unwrap()],
            ..ready(sales)
        };
        let expected = [
            Warning::LineHeldBack(vec![called("Reception")]),
            Warning::LineElsewhere(vec![called("Sales")]),
            Warning::LineUnlisted(vec![(called("Sales"), vec![provider])]),
        ];
        assert_eq!(look(vec![held_back, odd]).await, expected);
    }

    #[tokio::test]
    async fn the_next_line_that_fails_waits_for_an_hour_after_a_mail() {
        let (site, [reception, sales]) = Site::with_lines().await;
        let after = async |mails, known: &[&str]| {
            let mails = site.after(site.warnings(None, QUICK), mails, known).await;
            assert!(mails.iter().all(|subject| subject == DOWN), "{mails:?}");
            mails.len()
        };
        let fails = |line, lasts| line_is(line, TrunkState::NoReply, lasts);
        let older = fails(reception, 90 * MINUTE);
        site.engine.has_lines(vec![older.clone()]);
        assert_eq!(after(1, &["line_down"]).await, 1);
        let both = vec![older.clone(), fails(sales, 11 * MINUTE)];
        site.engine.has_lines(both.clone());
        assert_eq!(after(1, &[]).await, 1);
        site.time_goes_on("line_down", 59 * MINUTE).await;
        assert_eq!(after(1, &[]).await, 1);
        site.time_goes_on("line_down", MINUTE).await;
        assert_eq!(after(2, &["line_down"]).await, 2);
        let text = site.mails.received()[1].text.replace("=\r\n", "");
        assert!(text.contains("Reception: ") && text.contains("Sales: "));

        // That one of them works again is nothing new, but the day after the other one is told
        // again.
        site.engine.has_lines(vec![older]);
        site.time_goes_on("line_down", 23 * 60 * MINUTE).await;
        assert_eq!(after(2, &[]).await, 2);
        site.time_goes_on("line_down", 60 * MINUTE).await;
        assert_eq!(after(3, &["line_down"]).await, 3);
    }

    #[tokio::test]
    async fn minutes_that_are_used_up_bring_a_mail_each_time_but_not_at_once() {
        let (site, [reception, _]) = Site::with_lines().await;
        site.engine.has_lines(Vec::new());
        let after = async |mails, known: &[&str]| {
            site.after(site.warnings(None, QUICK), mails, known).await
        };
        assert_eq!(after(0, &[]).await, [""; 0]);
        let line = Budget::Line(reception);
        site.has_spent(1, 9 * MINUTE, line.clone(), 80).await;
        assert_eq!(after(1, &["spent"]).await, [SOME]);
        site.has_spent(2, 5 * MINUTE, line, 100).await;
        assert_eq!(after(1, &[]).await, [SOME]);
        site.time_goes_on("spent", 14 * MINUTE).await;
        assert_eq!(after(1, &[]).await, [SOME]);
        site.time_goes_on("spent", MINUTE).await;
        assert_eq!(after(2, &["spent"]).await, [SOME, ALL]);
        // Nothing has happened since then.
        site.time_goes_on("spent", 60 * MINUTE).await;
        assert_eq!(after(2, &[]).await, [SOME, ALL]);
        // An engine without lines spends nothing, so what is there is from before.
        site.has_spent(3, Duration::ZERO, Budget::Site, 100).await;
        site.engine.has_phones(Vec::new());
        assert_eq!(after(2, &[]).await, [SOME, ALL]);
    }

    #[test]
    fn only_the_mails_about_what_can_happen_again_and_again_wait() {
        let down = Warning::LineDown(Vec::new());
        assert_eq!(down.waits(), Duration::from_secs(3_600));
        let spent = Warning::Spent(vec![Spent {
            whose: Whose::Site,
            percent: 80,
            at: from_unix_seconds(7),
        }]);
        assert_eq!(spent.waits(), Duration::from_secs(900));
        let known: Vec<_> = (6..9).map(|said| spent.is_known_from(said)).collect();
        assert_eq!(known, [false, true, true]);
        let trial = Warning::Trial {
            file: from_unix_seconds(7),
            since: from_unix_seconds(7),
        };
        assert_eq!(trial.waits(), Duration::ZERO);
        let known: Vec<_> = (6..9).map(|said| trial.is_known_from(said)).collect();
        assert_eq!(known, [false, true, false]);
    }

    /// Then this mail is what somebody needs most.
    #[tokio::test]
    async fn a_full_disk_keeps_no_mail_back_and_repeats_none() {
        let site = Site::new().await;
        site.sql(
            "CREATE TRIGGER full BEFORE INSERT ON warned \
             BEGIN SELECT RAISE(ABORT, 'no room'); END",
        )
        .await;
        let low = WarningRules {
            least_free: 101,
            ..QUICK
        };
        assert_eq!(site.after(site.warnings(None, low), 1, &[]).await, [DISK]);
    }

    #[tokio::test]
    async fn a_mail_that_fails_is_tried_again() {
        let (logged, _guard) = capture(tracing::Level::WARN);
        let site = Site::new().await;
        site.mails.is(Mood::HangsUp);
        let warnings = site.warnings(Some(Waits::OtherMachine), QUICK);
        let running = tokio::spawn(warnings.run());
        until(|| async { (site.mails.connections() >= 3).then_some(()) }).await;
        site.mails.is(Mood::Good);
        until(|| async { (!site.mails.received().is_empty()).then_some(()) }).await;
        running.abort();
        assert_eq!(site.mails.subjects(), [OLDER]);
        let says = "last used on another machine";
        assert_eq!(logged.text().matches(says).count(), 1);
    }

    #[tokio::test]
    async fn without_a_caretaker_the_log_says_it() {
        let (logged, _guard) = capture(tracing::Level::WARN);
        let site = Site::new().await;
        let low = WarningRules {
            least_free: 101,
            ..QUICK
        };
        let warnings = Warnings {
            caretaker: None,
            ..site.warnings(None, low)
        };
        site.engine.has_link(false, MINUTE);
        site.says(Front::Phones, "no_certificate 1 1\n");
        assert_eq!(site.after(warnings, 0, &[]).await, [""; 0]);
        for line in [
            "of the disk with the data is free",
            "has not been reached",
            "has no certificate that it can use",
        ] {
            assert_eq!(logged.text().matches(line).count(), 1, "{line}");
        }
    }
}
