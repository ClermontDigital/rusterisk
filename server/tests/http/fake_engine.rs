//! Stands in for the call engine: it follows the same rules, keeps the last site as if it were on
//! its disk, and can go wrong at every step.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use ::types::JournalId;
use link::{Allow, Broken, Event, FORMAT, Order, PROTOCOL, Reader, Site, check};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    sync::{Semaphore, broadcast},
    task::{JoinHandle, JoinSet},
    time::{interval, sleep, timeout},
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
    /// Is alive, but never answers a site.
    NoAnswer,
    /// Uses the site, but has no room for it on its disk.
    CannotSave,
    /// Uses the site, and says so only when the test calls `answers`.
    IsSlow,
    TalksNonsense,
}

/// Often enough for a test that does not wait for long.
const ALIVE_EVERY: Duration = Duration::from_millis(20);

pub struct FakeEngine {
    socket: PathBuf,
    shared: Arc<Shared>,
    running: Mutex<Option<JoinHandle<()>>>,
}

struct Shared {
    state: Mutex<State>,
    events: broadcast::Sender<Vec<u8>>,
    /// One for each answer that a slow engine may give.
    answers: Semaphore,
}

struct State {
    fault: Fault,
    formats: Vec<u16>,
    /// Rows that this engine does not take, although they follow the rules of the link.
    dislikes: HashSet<String>,
    site: Option<Site>,
    /// Every order to apply a site, whatever came of it.
    asked: Vec<(Site, Allow)>,
    hellos: usize,
    alives: usize,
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
                state: Mutex::new(State {
                    fault: Fault::None,
                    formats: vec![FORMAT],
                    dislikes: HashSet::new(),
                    site: None,
                    asked: Vec::new(),
                    hellos: 0,
                    alives: 0,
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
        let shared = self.shared.clone();
        *lock(&self.running) = Some(tokio::spawn(async move {
            // They end with this task.
            let mut connections = JoinSet::new();
            while let Ok((stream, _)) = listener.accept().await {
                let shared = shared.clone();
                connections.spawn(async move { shared.talk(stream).await });
            }
        }));
    }

    pub fn goes_wrong(&self, fault: Fault) {
        lock(&self.shared.state).fault = fault;
    }

    /// Lets one that is slow give one answer.
    pub fn answers(&self) {
        self.shared.answers.add_permits(1);
    }

    pub fn reads(&self, formats: &[u16]) {
        lock(&self.shared.state).formats = formats.into();
    }

    pub fn dislikes(&self, rows: &[&str]) {
        lock(&self.shared.state).dislikes = rows.iter().map(|row| row.to_string()).collect();
    }

    /// As if its disk had been replaced.
    pub fn has(&self, site: Option<Site>) {
        lock(&self.shared.state).site = site;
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

/// `None` in all of these: the connection has ended.
impl Shared {
    async fn talk(&self, mut stream: UnixStream) -> Option<()> {
        let fault = lock(&self.state).fault;
        match fault {
            Fault::SaysNothing => std::future::pending().await,
            Fault::DiesAtOnce => return None,
            Fault::TalksNonsense => {
                stream.write_all(&[0xff; 64]).await.ok()?;
                std::future::pending::<()>().await;
            }
            _ => {}
        }
        let mut events = self.events.subscribe();
        let hello = {
            let state = lock(&self.state);
            Event::Hello {
                protocol: PROTOCOL,
                formats: state.formats.clone(),
                database: state.site.as_ref().map(|site| site.database),
                revision: state.site.as_ref().map_or(0, |site| site.revision),
                journal: JournalId::parse(&"5".repeat(32)).unwrap(),
            }
        };
        say(&mut stream, &hello).await?;
        match fault {
            Fault::DiesAfterHello => return None,
            Fault::Freezes => std::future::pending().await,
            _ => {}
        }
        let mut alive = interval(ALIVE_EVERY);
        let mut reader = Reader::<Order>::new();
        let mut buffer = vec![0; 4096];
        let mut held: Option<Event> = None;
        loop {
            tokio::select! {
                _ = alive.tick() => say(&mut stream, &Event::Alive).await?,
                event = events.recv() => stream.write_all(&event.ok()?).await.ok()?,
                answer = self.answers.acquire(), if held.is_some() => {
                    answer.ok()?.forget();
                    say(&mut stream, &held.take()?).await?;
                }
                read = stream.read(&mut buffer) => {
                    let count = read.ok().filter(|count| *count > 0)?;
                    reader.add(&buffer[..count]);
                    while let Some(order) = reader.next().expect("the server speaks clearly") {
                        let order = order.expect("the server makes sense");
                        held = self.obey(order, &mut stream).await?.or(held);
                    }
                }
            }
        }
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
            Order::Status | Order::Seen { .. } => return Some(None),
        };
        let revision = site.revision;
        let (fault, problems) = {
            let mut state = lock(&self.state);
            state.asked.push((site.clone(), allow));
            (state.fault, state.problems(&site, allow))
        };
        if !problems.is_empty() {
            let why = problems;
            say(stream, &Event::Rejected { revision, why }).await?;
            return Some(None);
        }
        if fault == Fault::DiesBeforeSaving {
            return None;
        }
        lock(&self.state).site = Some(site);
        match fault {
            Fault::DiesAfterSaving => None,
            Fault::NoAnswer => Some(None),
            fault => {
                let saved = fault != Fault::CannotSave;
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
        let rows = new.extensions.iter().flat_map(|extension| {
            let devices = extension.devices.iter();
            let devices = devices.map(|device| format!("device {}", device.id));
            devices.chain([format!("extension {}", extension.number)])
        });
        let disliked: Vec<Broken> = rows
            .filter(|row| self.dislikes.contains(row))
            .map(|row| problem(&row, "This engine does not like it."))
            .collect();
        if !disliked.is_empty() {
            return disliked;
        }
        let Some(old) = &self.site else {
            return Vec::new();
        };
        let phones = |site: &Site| {
            site.extensions
                .iter()
                .map(|e| e.devices.len())
                .sum::<usize>()
        };
        let mut problems = Vec::new();
        if old.database != new.database && !allow.other_database {
            problems.push(problem("site", "It is from another database."));
        }
        if phones(old) > 0 && phones(new) == 0 && !allow.remove_all_phones {
            problems.push(problem("site", "It would remove all phones."));
        }
        if old.database == new.database && old.revision > new.revision {
            problems.push(problem("site", "It is older than the one here."));
        }
        problems
    }
}

async fn say(stream: &mut UnixStream, event: &Event) -> Option<()> {
    stream.write_all(&link::write(event).unwrap()).await.ok()
}
