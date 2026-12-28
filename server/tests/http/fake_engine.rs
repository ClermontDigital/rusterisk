//! Stands in for the call engine: it follows the same rules, keeps the last site as if it were on
//! its disk, and can go wrong at every step. It also minds the manners of the server, so a test
//! fails when the server says something that it should not.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
    time::Duration,
};

use ::types::{
    CallId, DeviceId, DeviceKind, ExtensionId, JournalId, KeyHash, OfficeId, PhoneModel, Timestamp,
    TrunkId, TrunkState, Where,
    limits::{BROKEN_ROWS_TOLD, SILENT_AFTER},
};
use link::{
    Allow, Broken, EmergencyState, EngineStatus, Entry, Event, FORMAT, LineStatus, OfficeStatus,
    Order, PROTOCOL, PhoneStatus, Reader, Site, Store, Trunk, check,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    sync::{Semaphore, broadcast},
    task::{JoinHandle, JoinSet},
    time::{Instant, interval, sleep, sleep_until, timeout},
};

/// How the engine goes wrong.
// Not every test program uses all of these.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    None,
    /// Takes the connection and never says anything.
    SaysNothing,
    DiesAtOnce,
    DiesAfterHello,
    /// Says hello, and then neither speaks nor listens.
    Freezes,
    DiesBeforeSaving,
    DiesAfterSaving,
    /// Ends the connection when a site comes, and only once.
    DropsOneSite,
    /// Is alive, but never answers a site, or an order about a message.
    NoAnswer,
    /// Has no time to use a new site.
    IsBusy,
    /// Does not know yet which site is on its disk, so it takes none without phones.
    HasNotRead,
    /// Uses the site, but has no room for it on its disk.
    CannotSave,
    /// Uses the site, and says so only when the test calls `answers`.
    IsSlow,
    TalksNonsense,
    /// Dies whenever it hears that something of its journal was saved, and does not know it later.
    DiesOfSeen,
    /// Sends its whole journal to every server, whatever was saved.
    SendsAllAgain,
}

// The words of the real one, in `crates/engine/src/link.rs`. It has more of them.
const NO_SITE: &str =
    "The engine has no site yet, so there are no phones. It waits for the server.";
pub const DISK_IS_BEHIND: &str = "The engine cannot write to its disk, and tries again every 10 \
     seconds. Until then, a new start would begin with what is older.";
const TOO_EARLY: &str = "The engine does not know yet which site is on its disk, so it takes none \
     without phones. Send it again.";
const SET_ASIDE: &str =
    "The engine has failed with a site of the server, and goes on without it. Its revision:";

pub const CANNOT_CHANGE: &str = "the messages could not be changed";

/// Often enough for a test that does not wait for long.
const ALIVE_EVERY: Duration = Duration::from_millis(20);
/// How long the next connection waits for the last one to end.
const LAST_ENDS: Duration = Duration::from_millis(200);

pub struct FakeEngine {
    socket: PathBuf,
    shared: Arc<Shared>,
    running: Mutex<Option<JoinHandle<()>>>,
}

struct Shared {
    /// Where the messages are.
    volume: PathBuf,
    state: Mutex<State>,
    events: broadcast::Sender<Vec<u8>>,
    /// One for each answer that a slow engine may give.
    answers: Semaphore,
}

/// What the engine has written down. In arrays, each store has its own place.
#[derive(Debug, Clone)]
pub struct Journal {
    pub id: JournalId,
    /// The last number.
    given: [u64; 3],
    seen: [u64; 3],
    /// Everything, with the message that says it.
    entries: Vec<(Store, u64, Vec<u8>)>,
}

#[allow(dead_code)]
impl Journal {
    pub fn new(n: u32) -> Self {
        Self {
            id: JournalId::parse(&format!("{n:032x}")).unwrap(),
            given: [0; 3],
            seen: [0; 3],
            entries: Vec::new(),
        }
    }

    fn next(&mut self, store: Store) -> u64 {
        self.given[store as usize] += 1;
        self.given[store as usize]
    }
}

struct State {
    fault: Fault,
    protocol: u16,
    formats: Vec<u16>,
    uses_lines: bool,
    takes_messages: bool,
    /// Whether it fails to change them.
    keeps_messages: bool,
    /// Every order about messages, whatever came of it.
    changes: Vec<Order>,
    /// The tickets that it has taken, each with its page in a browser.
    tickets: Vec<(DeviceId, KeyHash)>,
    /// How they are, by their names. One that is not here has no answer from its provider.
    lines: HashMap<String, LineStatus>,
    /// Rows that this engine does not take, although they follow the rules of the link. Tests name
    /// an extension by its number.
    dislikes: HashSet<String>,
    /// How many of those it names at once.
    names: usize,
    /// Phones that it takes, unless it takes all of them.
    only_phones: Option<HashSet<String>>,
    site: Option<Site>,
    /// Whether that is on its disk.
    is_saved: bool,
    /// A site that it does not want again.
    set_aside: Option<u64>,
    legs: u16,
    emergency_legs: u16,
    signed_in: Vec<PhoneStatus>,
    journal: Journal,
    /// Every order to apply a site, whatever came of it.
    asked: Vec<(Site, Allow)>,
    hellos: usize,
    alives: usize,
    /// Connections that were closed because there was one already.
    turned_away: usize,
    /// How long a server can say nothing, and how often one has said nothing for longer.
    silent_after: Duration,
    silences: usize,
    /// What the server should not have said.
    mistakes: Vec<String>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[allow(dead_code)]
impl FakeEngine {
    /// Listens at `engine.sock` in this folder.
    pub fn start(dir: &Path) -> Self {
        let engine = Self::stopped(dir);
        engine.start_again();
        engine
    }

    /// One that was never started.
    pub fn stopped(dir: &Path) -> Self {
        Self {
            socket: dir.join("engine.sock"),
            shared: Arc::new(Shared {
                volume: dir.join("voicemail"),
                state: Mutex::new(State {
                    fault: Fault::None,
                    protocol: PROTOCOL,
                    formats: vec![FORMAT],
                    uses_lines: false,
                    takes_messages: true,
                    keeps_messages: false,
                    changes: Vec::new(),
                    lines: HashMap::new(),
                    dislikes: HashSet::new(),
                    names: BROKEN_ROWS_TOLD,
                    only_phones: None,
                    site: None,
                    is_saved: true,
                    set_aside: None,
                    legs: 0,
                    emergency_legs: 0,
                    signed_in: Vec::new(),
                    journal: Journal::new(1),
                    asked: Vec::new(),
                    hellos: 0,
                    alives: 0,
                    turned_away: 0,
                    silent_after: SILENT_AFTER,
                    silences: 0,
                    tickets: Vec::new(),
                    mistakes: Vec::new(),
                }),
                events: broadcast::channel(64).0,
                answers: Semaphore::new(0),
            }),
            running: Mutex::default(),
        }
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// Ends every connection, as when the program dies.
    pub fn stop(&self) {
        if let Some(running) = lock(&self.running).take() {
            running.abort();
        }
        let _ = fs::remove_file(&self.socket);
    }

    /// It still has the last site.
    pub fn start_again(&self) {
        self.stop();
        let listener = UnixListener::bind(&self.socket).unwrap();
        *lock(&self.running) = Some(tokio::spawn(self.shared.clone().serve(listener)));
    }

    pub fn goes_wrong(&self, fault: Fault) {
        lock(&self.shared.state).fault = fault;
    }

    /// Lets one that is slow give one answer.
    pub fn answers(&self) {
        self.shared.answers.add_permits(1);
    }

    pub fn speaks(&self, protocol: u16) {
        lock(&self.shared.state).protocol = protocol;
    }

    pub fn reads(&self, formats: &[u16]) {
        lock(&self.shared.state).formats = formats.into();
    }

    /// Whether it says that it makes and takes calls on lines.
    pub fn uses_lines(&self, uses_them: bool) {
        lock(&self.shared.state).uses_lines = uses_them;
    }

    /// Whether it says that callers can leave messages.
    pub fn takes_messages(&self, takes_them: bool) {
        lock(&self.shared.state).takes_messages = takes_them;
    }

    /// Whether it fails to change or delete messages.
    pub fn keeps_messages(&self, keeps_them: bool) {
        lock(&self.shared.state).keeps_messages = keeps_them;
    }

    /// Every order about messages, whatever came of it.
    pub fn changes(&self) -> Vec<Order> {
        lock(&self.shared.state).changes.clone()
    }

    /// The tickets that it has taken, each with its page in a browser, the oldest first.
    pub fn tickets(&self) -> Vec<(DeviceId, KeyHash)> {
        lock(&self.shared.state).tickets.clone()
    }

    /// The line of this name is like this from now on. Its ID is put in later.
    #[allow(dead_code)]
    pub fn has_line(&self, name: &str, status: LineStatus) {
        let mut state = lock(&self.shared.state);
        state.lines.insert(name.into(), status);
    }

    pub fn dislikes(&self, rows: &[&str]) {
        lock(&self.shared.state).dislikes = rows.iter().map(|row| row.to_string()).collect();
    }

    /// From now on it takes no phone that it does not have yet.
    pub fn dislikes_new_phones(&self) {
        let mut state = lock(&self.shared.state);
        let extensions = state.site.iter().flat_map(|site| &site.extensions);
        let phones = extensions.flat_map(|extension| &extension.devices);
        let phones = phones.map(|device| format!("device {}", device.id));
        let phones = phones.collect();
        state.only_phones = Some(phones);
    }

    /// How many of the rows that it does not like it names at once.
    pub fn names(&self, rows: usize) {
        lock(&self.shared.state).names = rows;
    }

    /// As if its disk had been replaced. If it runs, it has changed to this one by itself.
    pub fn has(&self, site: Option<Site>) {
        lock(&self.shared.state).uses(site);
    }

    /// As if it had failed with its site at every start. It is gone, and goes on with this one when
    /// it starts again.
    pub fn sets_its_site_aside(&self, goes_on_with: Site) {
        self.stop();
        let mut state = lock(&self.shared.state);
        state.set_aside = state.site.as_ref().map(|site| site.revision);
        state.site = Some(goes_on_with);
    }

    /// How many phones are in calls.
    pub fn has_legs(&self, legs: u16) {
        lock(&self.shared.state).legs = legs;
    }

    /// The same for calls to emergency services.
    pub fn has_emergency_legs(&self, legs: u16) {
        lock(&self.shared.state).emergency_legs = legs;
    }

    pub fn has_signed_in(&self, phones: &[DeviceId]) {
        self.has_phones(phones.iter().map(phone).collect());
    }

    /// These are signed in, each where it says.
    pub fn has_phones(&self, phones: Vec<PhoneStatus>) {
        lock(&self.shared.state).signed_in = phones;
    }

    pub fn writes(&self, store: Store, entry: Entry) {
        self.writes_at(Timestamp::UNIX_EPOCH, store, entry);
    }

    /// The same if its clock says this.
    pub fn writes_at(&self, at: Timestamp, store: Store, entry: Entry) {
        let journal = &mut lock(&self.shared.state).journal;
        let seq = journal.next(store);
        let message = link::write(&Event::Journal {
            store,
            seq,
            at,
            entry,
        });
        journal.entries.push((store, seq, message.unwrap()));
    }

    /// The same for an entry in JSON that only a newer server can read.
    pub fn writes_something_new(&self, store: Store, entry: &str) {
        let journal = &mut lock(&self.shared.state).journal;
        let seq = journal.next(store);
        let at = "2026-12-24T00:00:00Z";
        let message = format!(
            r#"{{"Journal":{{"store":"{store:?}","seq":{seq},"at":"{at}","entry":{entry}}}}}"#
        );
        let mut bytes = u32::try_from(message.len()).unwrap().to_be_bytes().to_vec();
        bytes.extend(message.into_bytes());
        journal.entries.push((store, seq, bytes));
    }

    /// The next entry in this store has a number that is higher by so many.
    pub fn skips(&self, store: Store, numbers: u64) {
        lock(&self.shared.state).journal.given[store as usize] += numbers;
    }

    pub fn journal(&self) -> Journal {
        lock(&self.shared.state).journal.clone()
    }

    /// As if another disk were there. Stop it first, and wait until its connection is over. That
    /// could go on with this journal under the name of the old one otherwise.
    pub fn has_journal(&self, journal: Journal) {
        lock(&self.shared.state).journal = journal;
    }

    /// How many entries it still has to keep.
    pub fn unconfirmed(&self) -> usize {
        let journal = &lock(&self.shared.state).journal;
        let entries = journal.entries.iter();
        entries
            .filter(|(store, seq, _)| *seq > journal.seen[*store as usize])
            .count()
    }

    pub fn site(&self) -> Option<Site> {
        lock(&self.shared.state).site.clone()
    }

    pub fn asked(&self) -> Vec<(Site, Allow)> {
        lock(&self.shared.state).asked.clone()
    }

    /// How often someone has connected and said hello.
    pub fn hellos(&self) -> usize {
        lock(&self.shared.state).hellos
    }

    pub fn alives(&self) -> usize {
        lock(&self.shared.state).alives
    }

    pub fn turned_away(&self) -> usize {
        lock(&self.shared.state).turned_away
    }

    pub fn has_patience(&self, silent_after: Duration) {
        lock(&self.shared.state).silent_after = silent_after;
    }

    /// How often it has closed the connection because the server was silent.
    pub fn silences(&self) -> usize {
        lock(&self.shared.state).silences
    }

    /// The ID that this extension has in the site.
    pub fn id_of(&self, number: &str) -> ExtensionId {
        let site = self.site().expect("a site");
        let mut extensions = site.extensions.iter();
        let extension = extensions.find(|it| it.number.as_str() == number);
        extension.expect("the engine has it").id
    }

    /// Says that the phones of this extension have to be woken.
    pub fn rings(&self, call: &str, number: &str) {
        let call = CallId::parse(call).unwrap();
        let extension = self.id_of(number);
        self.says(&Event::Ring { call, extension });
    }

    /// Says this to the server that is connected.
    pub fn says(&self, event: &Event) {
        let bytes = link::write(event).unwrap();
        self.shared.events.send(bytes).expect("a server is there");
    }

    /// Waits until the site is like this.
    pub async fn until(&self, is_so: impl Fn(&Site) -> bool) -> Site {
        let wait = async {
            loop {
                if let Some(site) = self.site().filter(&is_so) {
                    return site;
                }
                sleep(Duration::from_millis(5)).await;
            }
        };
        timeout(Duration::from_secs(20), wait)
            .await
            .unwrap_or_else(|_| panic!("it never came: {:?}", self.site()))
    }
}

impl Drop for FakeEngine {
    fn drop(&mut self) {
        let mistakes = lock(&self.shared.state).mistakes.clone();
        // A second panic would end all other tests.
        if !thread::panicking() {
            assert!(mistakes.is_empty(), "the server has said: {mistakes:?}");
        }
    }
}

impl Shared {
    /// One server at a time. What waits here ends with this task.
    async fn serve(self: Arc<Self>, listener: UnixListener) {
        let mut connection = JoinSet::new();
        let mut unheard = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            if self.is_frozen() && !connection.is_empty() {
                unheard.push(stream);
                continue;
            }
            unheard.clear();
            if timeout(LAST_ENDS, connection.join_next()).await.is_err() {
                lock(&self.state).turned_away += 1;
                continue;
            }
            let shared = self.clone();
            connection.spawn(async move { shared.talk(stream).await });
        }
    }

    fn is_frozen(&self) -> bool {
        matches!(lock(&self.state).fault, Fault::SaysNothing | Fault::Freezes)
    }

    /// Waits until the test has something else in mind.
    async fn while_it_is(&self, fault: Fault) {
        while lock(&self.state).fault == fault {
            sleep(Duration::from_millis(5)).await;
        }
    }

    fn mistake(&self, what: String) {
        lock(&self.state).mistakes.push(what);
    }
}

/// `None` in all of these: the connection has ended.
impl Shared {
    async fn talk(&self, mut stream: UnixStream) -> Option<()> {
        let fault = lock(&self.state).fault;
        match fault {
            Fault::SaysNothing => {
                self.while_it_is(fault).await;
                return None;
            }
            Fault::DiesAtOnce => return None,
            Fault::TalksNonsense => {
                stream.write_all(&[0xff; 64]).await.ok()?;
                self.while_it_is(fault).await;
                return None;
            }
            _ => {}
        }
        let mut events = self.events.subscribe();
        let hello = {
            let state = lock(&self.state);
            Event::Hello {
                protocol: state.protocol,
                formats: state.formats.clone(),
                database: state.site.as_ref().map(|site| site.database),
                revision: state.site.as_ref().map_or(0, |site| site.revision),
                set_aside: state.set_aside,
                journal: state.journal.id,
                uses_lines: state.uses_lines,
            }
        };
        say(&mut stream, &hello).await?;
        match fault {
            Fault::DiesAfterHello => return None,
            Fault::Freezes => {
                self.while_it_is(fault).await;
                return None;
            }
            _ => {}
        }
        let mut alive = interval(ALIVE_EVERY);
        let mut reader = Reader::<Order>::new();
        let mut buffer = vec![0; 4096];
        let mut held: Option<Event> = None;
        let mut has_greeted = false;
        let mut heard = Instant::now();
        let silent_after = lock(&self.state).silent_after;
        // The last number in each store that was sent.
        let mut told = [0; 3];
        loop {
            if has_greeted {
                self.tell_journal(&mut stream, &mut told).await?;
            }
            tokio::select! {
                // A server is not silent if something of it is waiting here to be read.
                biased;
                _ = alive.tick() => say(&mut stream, &Event::Alive).await?,
                event = events.recv() => stream.write_all(&event.ok()?).await.ok()?,
                answer = self.answers.acquire(), if held.is_some() => {
                    answer.ok()?.forget();
                    say(&mut stream, &held.take()?).await?;
                }
                read = stream.read(&mut buffer) => {
                    let count = read.ok().filter(|count| *count > 0)?;
                    heard = Instant::now();
                    reader.add(&buffer[..count]);
                    while let Some(order) = self.read(&mut reader)? {
                        // The same words can mean something else in another version.
                        match &order {
                            Order::Hello { protocol, .. } => {
                                if *protocol != lock(&self.state).protocol {
                                    return None;
                                }
                                told = lock(&self.state).greeted(&order)?;
                                has_greeted = true;
                            }
                            Order::Alive => {}
                            early if !has_greeted => {
                                self.mistake(format!("before its Hello: {early:?}"));
                                return None;
                            }
                            _ => {}
                        }
                        held = self.obey(order, &mut stream).await?.or(held);
                    }
                }
                () = sleep_until(heard + silent_after) => {
                    lock(&self.state).silences += 1;
                    return None;
                }
            }
        }
    }

    async fn tell_journal(&self, stream: &mut UnixStream, told: &mut [u64; 3]) -> Option<()> {
        let mut new = lock(&self.state).journal.entries.clone();
        new.retain(|(store, seq, _)| *seq > told[*store as usize]);
        for (store, seq, message) in new {
            stream.write_all(&message).await.ok()?;
            told[store as usize] = seq;
        }
        Some(())
    }

    /// `Some(None)`: there is nothing more yet.
    fn read(&self, reader: &mut Reader<Order>) -> Option<Option<Order>> {
        match reader.next() {
            Ok(Some(Ok(order))) => Some(Some(order)),
            Ok(None) => Some(None),
            Ok(Some(Err(problem))) => {
                self.mistake(format!("{problem:?}"));
                None
            }
            Err(problem) => {
                self.mistake(format!("{problem:?}"));
                None
            }
        }
    }

    /// Does what somebody wants done with messages. What is gone already is no failure.
    fn change(&self, order: Order) -> Result<(), &'static str> {
        {
            let mut state = lock(&self.state);
            state.changes.push(order.clone());
            if state.keeps_messages {
                return Err(CANNOT_CHANGE);
            }
        }
        let folder = |extension: ExtensionId| self.volume.join(extension.to_string());
        match order {
            Order::MarkHeard {
                extension, message, ..
            } => {
                let sheet = folder(extension).join(format!("{message}.json"));
                if let Ok(text) = fs::read_to_string(&sheet) {
                    let new = sheet.with_extension("json.new");
                    let text = text.replace("\"heard\":false", "\"heard\":true");
                    let written = fs::write(&new, text).and_then(|()| fs::rename(new, sheet));
                    return written.map_err(|_| CANNOT_CHANGE);
                }
            }
            Order::DeleteMessage {
                extension, message, ..
            } => {
                for kind in ["json", "wav"] {
                    let _ = fs::remove_file(folder(extension).join(format!("{message}.{kind}")));
                }
            }
            Order::EraseMessages { extension, .. } => {
                let _ = fs::remove_dir_all(folder(extension));
            }
            _ => {}
        }
        Ok(())
    }

    /// Gives back an answer that has to wait.
    async fn obey(&self, order: Order, stream: &mut UnixStream) -> Option<Option<Event>> {
        let (site, allow) = match order {
            Order::Hello { .. } => {
                lock(&self.state).hellos += 1;
                return Some(None);
            }
            Order::Alive => {
                lock(&self.state).alives += 1;
                return Some(None);
            }
            Order::Apply { site, allow } => (*site, allow),
            Order::Status => {
                let status = lock(&self.state).status();
                say(stream, &Event::Status(Box::new(status))).await?;
                return Some(None);
            }
            Order::Seen { store, seq } => {
                return lock(&self.state).seen(store, seq).map(|()| None);
            }
            Order::Ticket {
                request,
                device,
                hash,
            } => {
                // Like the engine: only for a page in a browser that its site has.
                let (has_answer, failed) = {
                    let mut state = lock(&self.state);
                    let extensions = state.site.iter().flat_map(|site| &site.extensions);
                    let mut devices = extensions.flat_map(|extension| &extension.devices);
                    let is_page =
                        devices.any(|it| it.kind == DeviceKind::Browser && it.id == device);
                    if is_page {
                        state.tickets.push((device, hash));
                    }
                    let failed = (!is_page).then(|| "no such page".into());
                    (state.fault != Fault::NoAnswer, failed)
                };
                if has_answer {
                    say(stream, &Event::Done { request, failed }).await?;
                }
                return Some(None);
            }
            Order::MarkHeard { request, .. }
            | Order::DeleteMessage { request, .. }
            | Order::EraseMessages { request, .. } => {
                let has_answer = lock(&self.state).fault != Fault::NoAnswer;
                let failed = self.change(order).err().map(Into::into);
                if has_answer {
                    say(stream, &Event::Done { request, failed }).await?;
                }
                return Some(None);
            }
        };
        let revision = site.revision;
        let (fault, problems) = {
            let mut state = lock(&self.state);
            state.asked.push((site.clone(), allow));
            if state.set_aside == Some(revision) {
                state
                    .mistakes
                    .push("a site again that was set aside".into());
            }
            (state.fault, state.problems(&site, allow))
        };
        if !problems.is_empty() {
            let why = problems;
            say(stream, &Event::Rejected { revision, why }).await?;
            return Some(None);
        }
        if fault == Fault::DropsOneSite {
            lock(&self.state).fault = Fault::None;
            return None;
        }
        if fault == Fault::DiesBeforeSaving {
            return None;
        }
        let saved = {
            let mut state = lock(&self.state);
            state.uses(Some(site));
            state.is_saved
        };
        match fault {
            Fault::DiesAfterSaving => None,
            Fault::NoAnswer => Some(None),
            fault => {
                let answer = Event::Applied { revision, saved };
                if fault == Fault::IsSlow {
                    return Some(Some(answer));
                }
                say(stream, &answer).await?;
                Some(None)
            }
        }
    }
}

impl State {
    fn uses(&mut self, site: Option<Site>) {
        self.site = site;
        self.is_saved = self.fault != Fault::CannotSave;
    }

    /// Up to where this server has saved each store. `None`: the engine closes the connection.
    fn greeted(&mut self, hello: &Order) -> Option<[u64; 3]> {
        let Order::Hello {
            journal,
            calls_seen,
            emergency_seen,
            lines_seen,
            ..
        } = hello
        else {
            return None;
        };
        if *journal != Some(self.journal.id) {
            self.mistakes
                .push(format!("about another journal: {journal:?}"));
            return Some([0; 3]);
        }
        let seen = [*calls_seen, *emergency_seen, *lines_seen];
        let mut stores = seen.iter().zip(self.journal.given);
        if stores.any(|(seen, given)| *seen > given) {
            // This disk is an old copy, so the engine begins another journal.
            self.journal = Journal::new(77);
            return None;
        }
        self.journal.seen = seen;
        Some(match self.fault {
            Fault::SendsAllAgain => [0; 3],
            _ => seen,
        })
    }

    fn seen(&mut self, store: Store, seq: u64) -> Option<()> {
        if self.fault == Fault::DiesOfSeen {
            return None;
        }
        let place = store as usize;
        if seq > self.journal.given[place] {
            self.mistakes.push(format!("{seq} of {store:?} is saved"));
        }
        self.journal.seen[place] = self.journal.seen[place].max(seq);
        Some(())
    }

    fn status(&mut self) -> EngineStatus {
        // It tries again whenever somebody asks.
        self.is_saved |= self.fault != Fault::CannotSave;
        let site = self.site.as_ref();
        let offices = site.into_iter().flat_map(|site| &site.offices);
        let lines = self.lines();
        let answers = |office| self.answers(&lines, office);
        EngineStatus {
            version: "0.1.0".into(),
            revision: site.map_or(0, |site| site.revision),
            saved: self.is_saved,
            takes_apps: false,
            takes_messages: self.takes_messages,
            legs: self.legs,
            emergency_legs: self.emergency_legs,
            memory_kb: 40_000,
            processor_ms: 1_500,
            phones: self.signed_in.clone(),
            offices: offices
                .map(|office| OfficeStatus {
                    office: office.id,
                    emergency: if answers(office.id) {
                        EmergencyState::LineAnswers
                    } else {
                        EmergencyState::NoRoute
                    },
                })
                .collect(),
            minutes: lines.iter().map(|line| line.minutes).sum(),
            lines,
            overseas_minutes: 0,
            dropped: vec![([198, 51, 100, 7].into(), 12)],
            warnings: self.warnings(),
        }
    }

    fn lines(&self) -> Vec<LineStatus> {
        let site = self.site.iter().filter(|_| self.uses_lines);
        let lines = site.flat_map(|site| &site.trunks);
        let status = |line: &Trunk| LineStatus {
            trunk: line.id,
            ..self
                .lines
                .get(line.name.as_str())
                .cloned()
                .unwrap_or_else(|| line_that_is(TrunkState::NoReply))
        };
        lines.map(status).collect()
    }

    /// The real one says more than this about the others.
    fn answers(&self, lines: &[LineStatus], office: OfficeId) -> bool {
        let site = self.site.iter();
        let mut its = site
            .flat_map(|site| &site.trunks)
            .filter(|it| it.office == office);
        its.any(|line| {
            let mut lines = lines.iter();
            lines.any(|it| it.trunk == line.id && it.state == TrunkState::Ready)
        })
    }

    /// Everything that somebody should look at.
    fn warnings(&self) -> Vec<Box<str>> {
        let texts = [
            self.site.is_none().then_some(NO_SITE),
            (!self.is_saved).then_some(DISK_IS_BEHIND),
        ];
        let texts = texts.into_iter().flatten().map(Into::into);
        let aside = self.set_aside.map(|it| format!("{SET_ASIDE} {it}").into());
        texts.chain(aside).collect()
    }

    fn problems(&self, new: &Site, allow: Allow) -> Vec<Broken> {
        let problem = |row: &str, rule: &str| Broken {
            row: row.into(),
            rule: rule.into(),
        };
        if !self.formats.contains(&new.format) {
            return vec![problem("site", "This format is not known here.")];
        }
        if let Err(broken) = check(new) {
            return broken;
        }
        if self.fault == Fault::IsBusy {
            let rule = "The engine has too much to do to take it now. Send it again.";
            return vec![problem("site", rule)];
        }
        let phones = |site: &Site| {
            site.extensions
                .iter()
                .map(|e| e.devices.len())
                .sum::<usize>()
        };
        let is_too_early = self.fault == Fault::HasNotRead && self.site.is_none();
        if is_too_early && phones(new) == 0 && !allow.other_database {
            return vec![problem("site", TOO_EARLY)];
        }
        let rows = new.extensions.iter().flat_map(|extension| {
            let devices = extension.devices.iter();
            let devices = devices.map(|device| format!("device {}", device.id));
            let then = extension.then.as_ref();
            let then = then.map(|_| format!("then of extension {}", extension.number));
            devices
                .chain(then)
                .chain([format!("extension {}", extension.number)])
        });
        let groups = new.groups.iter();
        let groups = groups.flat_map(|group| {
            let then = group
                .then
                .as_ref()
                .map(|_| format!("then of group {}", group.id));
            then.into_iter().chain([format!("group {}", group.id)])
        });
        let rows = rows.chain(groups);
        let is_new_phone = |row: &String| {
            let known = self.only_phones.as_ref();
            known.is_some_and(|known| row.starts_with("device ") && !known.contains(row))
        };
        let as_in_site = |row: String| {
            let named = new.extensions.iter().find_map(|it| {
                let mut kinds = ["extension", "then of extension"].into_iter();
                let kind = kinds.find(|kind| row == format!("{kind} {}", it.number))?;
                Some(format!("{kind} {}", it.id))
            });
            named.unwrap_or(row)
        };
        let disliked: Vec<Broken> = rows
            .filter(|row| self.dislikes.contains(row) || is_new_phone(row))
            .take(self.names)
            .map(|row| problem(&as_in_site(row), "This engine does not like it."))
            .collect();
        if !disliked.is_empty() {
            return disliked;
        }
        let Some(old) = &self.site else {
            return Vec::new();
        };
        let mut problems = Vec::new();
        if old.database != new.database && !allow.other_database {
            let rule = "This is the site of another database.";
            problems.push(problem("site", rule));
        }
        if phones(old) > 0 && phones(new) == 0 && !allow.remove_all_phones {
            problems.push(problem("site", "This would remove every phone."));
        }
        if !allow.remove_emergency {
            for office in with_route(old).difference(&with_route(new)) {
                let what = "the last route to emergency services of office";
                let rule = format!("This would remove {what} {office}.");
                problems.push(problem("site", &rule));
            }
        }
        problems
    }
}

fn with_route(site: &Site) -> BTreeSet<OfficeId> {
    let has_one = |line: &&Trunk| site.emergency.iter().any(|it| it.trunk == line.id);
    let lines = site.trunks.iter().filter(has_one);
    lines.map(|line| line.office).collect()
}

/// One without a call.
pub fn line_that_is(state: TrunkState) -> LineStatus {
    LineStatus {
        trunk: TrunkId(0),
        state,
        since: Timestamp::UNIX_EPOCH,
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

/// Where a phone is that is signed in.
#[allow(dead_code)]
pub fn phone(device: &DeviceId) -> PhoneStatus {
    PhoneStatus {
        device: device.clone(),
        address: Where::Direct([203, 0, 113, 9].into()),
        also_at: None,
        since: Timestamp::UNIX_EPOCH,
        model: PhoneModel::of("Desk phone 5"),
        replies: Some(true),
    }
}

async fn say(stream: &mut UnixStream, event: &Event) -> Option<()> {
    stream.write_all(&link::write(event).unwrap()).await.ok()
}
