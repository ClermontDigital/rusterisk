//! The connections of apps, and of pages that call from a browser.
//!
//! The front ends their encryption and reads the request. Then it comes to `ws.sock`, and one line
//! says from where they come and what they show of themselves. Here it is decided who comes in. From
//! then on each of them has a WebSocket, and each message in it goes to the thread that speaks SIP.
//!
//! They have a thread of their own. So whatever somebody sends here takes no time from desk phones
//! and lines before it is a whole message of somebody whom we know. And nobody waits for a client
//! that reads slowly: what it does not take is kept up to a limit, and then its connection ends.

use std::{
    collections::BTreeMap,
    convert::Infallible,
    io, mem,
    net::IpAddr,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use link::{Device, Site};
use preface::app::{self, Answer, Visitor, Who};
use sip::Closing;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    runtime::Runtime,
    sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch},
    task::JoinSet,
    time::{self, Instant},
};
use tracing::{debug, error, info, warn};
use types::{
    DeviceId, DeviceKind, KeyHash,
    limits::{
        APP_CONNECTIONS, APP_CONNECTIONS_PER_KEY, KEYLESS_CONNECTIONS, KEYLESS_TIME,
        PAGE_CONNECTIONS, SIP_BYTES_APP,
    },
};
use webs::{Got, Incoming, code};

pub use self::tickets::Tickets;
use crate::{
    complaints::{Complaints, Discreet},
    link::open,
    watchdog::{self, Pulse},
    world::Clock,
};

mod tickets;

const TRY_AGAIN: Duration = Duration::from_secs(1);
const READ_BYTES: usize = 4 * 1024;
/// So much may wait for one of them. A call needs a few messages of 1 or 2 KB, and somebody who has
/// left this many has not read for a long time.
const WAITS_BYTES: usize = 64 * 1024;
/// Their pings are answered only while no more than this waits to go out.
const ANSWERS_BYTES: usize = 4 * 1024;
/// So many pings of ours may stay without a sign of life.
const UNANSWERED: u32 = 2;

/// The times that a connection goes by.
#[derive(Debug, Clone, Copy)]
pub struct Times {
    /// How long somebody may take to show who they are.
    pub comes_within: Duration,
    /// Between two pings of ours.
    pub ping_every: Duration,
    /// How long the last words may take.
    pub leaves_within: Duration,
    /// The same when the engine ends.
    pub ends_within: Duration,
}

pub const TIMES: Times = Times {
    comes_within: KEYLESS_TIME,
    ping_every: Duration::from_secs(30),
    leaves_within: Duration::from_secs(2),
    ends_within: Duration::from_millis(500),
};

/// What the thread that speaks SIP hears of them.
#[derive(Debug)]
pub enum Heard {
    /// It has shown who it is, and waits for a yes. `address`: where the front has seen it.
    Came {
        connection: u64,
        device: DeviceId,
        address: IpAddr,
        way: Way,
        may: oneshot::Sender<bool>,
    },
    /// A whole message. The next one of this connection is not read before `turn` is gone, so
    /// nobody has more than one here.
    Said {
        connection: u64,
        message: Vec<u8>,
        turn: OwnedSemaphorePermit,
    },
    /// Each that came leaves once. `has_left`: the page has said goodbye.
    Left { connection: u64, has_left: bool },
}

/// The way back to one of them. When this is dropped, the engine ends, and they hear of it.
#[derive(Debug)]
pub struct Way {
    words: mpsc::UnboundedSender<Word>,
    /// In bytes. It bounds the queue as well.
    room: Arc<Semaphore>,
    cut: Arc<Notify>,
    /// It is being closed, and has only a moment left to read what was said before.
    closing: Arc<Notify>,
}

#[derive(Debug)]
enum Word {
    /// The room is free again once it has gone out.
    Message(Vec<u8>, OwnedSemaphorePermit),
    Close(u16),
}

impl Way {
    fn new() -> (Self, mpsc::UnboundedReceiver<Word>) {
        let (words, next) = mpsc::unbounded_channel();
        let way = Self {
            words,
            room: Arc::new(Semaphore::new(WAITS_BYTES)),
            cut: Arc::default(),
            closing: Arc::default(),
        };
        (way, next)
    }

    /// Never waits. Without room for it, the connection ends: whoever is there does not read, and
    /// would miss something from here on.
    fn send(&self, message: Vec<u8>) -> io::Result<()> {
        let length = u32::try_from(message.len()).unwrap_or(u32::MAX);
        let Ok(room) = Arc::clone(&self.room).try_acquire_many_owned(length) else {
            self.cut.notify_one();
            return Err(io::Error::other("an app or a page does not read"));
        };
        let gone = |_| io::Error::other("an app or a page has just gone");
        self.words.send(Word::Message(message, room)).map_err(gone)
    }
}

/// The end of the connections that the thread for SIP has.
pub struct Apps {
    heard: mpsc::UnboundedReceiver<Heard>,
    ways: BTreeMap<u64, Way>,
    /// Who may come in goes by the site that this thread uses.
    site: watch::Sender<Option<Arc<Site>>>,
    /// The other thread ends when this one has.
    _end: oneshot::Sender<()>,
}

impl Apps {
    /// The next thing that is heard. It never ends without one: if the other thread has failed, the
    /// whole engine ends.
    pub async fn next(&mut self) -> Heard {
        match self.heard.recv().await {
            Some(heard) => heard,
            None => std::future::pending().await,
        }
    }

    /// The same without waiting.
    pub fn read(&mut self) -> Option<Heard> {
        self.heard.try_recv().ok()
    }

    /// There is a way to it now.
    pub fn has(&mut self, connection: u64, way: Way) {
        self.ways.insert(connection, way);
    }

    /// Nothing more can be said to it.
    pub fn has_not(&mut self, connection: u64) {
        self.ways.remove(&connection);
    }

    pub fn send(&self, connection: u64, message: Vec<u8>) -> io::Result<()> {
        let way = self.ways.get(&connection);
        way.ok_or_else(|| io::Error::other("there is no such connection"))?
            .send(message)
    }

    /// After all that was said to it before, if it reads that within the time for last words.
    /// One that does not is cut then, so that it keeps no place.
    pub fn close(&mut self, connection: u64, why: Closing) {
        let Some(way) = self.ways.remove(&connection) else {
            return;
        };
        let code = match why {
            Closing::Replaced => code::REPLACED,
            Closing::Over => code::GOING_AWAY,
        };
        // If it has just gone, there is nothing to close.
        let _ = way.words.send(Word::Close(code));
        way.closing.notify_one();
    }

    pub fn uses(&self, site: &Arc<Site>) {
        self.site.send_replace(Some(Arc::clone(site)));
    }
}

/// Where the front connects, and as which user.
#[derive(Debug, Clone)]
pub struct Entrance {
    pub path: PathBuf,
    pub user: u32,
}

/// The other end, for the thread that has the connections.
pub struct AppsThread {
    entrance: Entrance,
    hall: Hall,
    end: oneshot::Receiver<()>,
}

/// Both ends. `site`: the one that the engine begins with.
pub fn begin(
    entrance: Entrance,
    (clock, times): (Clock, Times),
    tickets: Tickets,
    site: Option<Arc<Site>>,
) -> (Apps, AppsThread) {
    let (say, heard) = mpsc::unbounded_channel();
    let (tell_site, site) = watch::channel(site);
    let (keep, end) = oneshot::channel();
    let apps = Apps {
        heard,
        ways: BTreeMap::new(),
        site: tell_site,
        _end: keep,
    };
    let hall = Hall {
        clock,
        tickets,
        times,
        site,
        say,
        places: Mutex::default(),
        turned_away: Mutex::default(),
        strangers: Arc::new(Semaphore::new(KEYLESS_CONNECTIONS)),
    };
    let thread = AppsThread {
        entrance,
        hall,
        end,
    };
    (apps, thread)
}

impl AppsThread {
    /// So that a test can say what this thread would say.
    #[cfg(test)]
    pub fn say(&self) -> mpsc::UnboundedSender<Heard> {
        self.hall.say.clone()
    }

    #[cfg(test)]
    pub fn site(&self) -> Option<Arc<Site>> {
        self.hall.site.borrow().clone()
    }

    pub fn run(self, runtime: &Runtime, pulse: &Pulse) {
        let Self {
            entrance,
            hall,
            end,
        } = self;
        let hall = Arc::new(hall);
        runtime.block_on(async {
            let mut visits = JoinSet::new();
            tokio::select! {
                _ = end => {}
                never = serve(&entrance, &hall, &mut visits) => match never {},
                never = beat(pulse) => match never {},
            }
            // By now nobody has their other ends any more, so each of them says goodbye.
            let all = async { while visits.join_next().await.is_some() {} };
            let _ = time::timeout(hall.times.ends_within, all).await;
        });
    }
}

async fn beat(pulse: &Pulse) -> Infallible {
    loop {
        pulse.beat();
        time::sleep(watchdog::wait(None)).await;
    }
}

/// Desk phones and lines do not need this, so nothing that goes wrong here ends the engine.
async fn serve(entrance: &Entrance, hall: &Arc<Hall>, visits: &mut JoinSet<()>) -> Infallible {
    let mut has_trouble = false;
    let mut connection = 0;
    loop {
        let error = match open(&entrance.path) {
            Ok(listener) => {
                if mem::take(&mut has_trouble) {
                    info!("apps and pages can connect again");
                }
                accept(&listener, entrance.user, hall, &mut connection, visits).await
            }
            Err(error) => error,
        };
        if !mem::replace(&mut has_trouble, true) {
            let path = entrance.path.display();
            error!(%path, %error, "apps and pages cannot connect. Desk phones and lines work");
        }
        time::sleep(TRY_AGAIN).await;
    }
}

async fn accept(
    listener: &UnixListener,
    user: u32,
    hall: &Arc<Hall>,
    connection: &mut u64,
    visits: &mut JoinSet<()>,
) -> io::Error {
    loop {
        let stream = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => stream,
                Err(error) => return error,
            },
            // Or those that have ended would stay in memory.
            Some(_) = visits.join_next() => continue,
        };
        if !stream.peer_cred().is_ok_and(|peer| peer.uid() == user) {
            hall.turns_away("only the front may connect here");
            continue;
        }
        let Ok(stranger) = Arc::clone(&hall.strangers).try_acquire_owned() else {
            hall.turns_away("too many have not said yet who they are");
            continue;
        };
        // A later one has a higher number, and none is ever used twice.
        *connection += 1;
        visits.spawn(Arc::clone(hall).visit(*connection, stream, stranger));
    }
}

/// What all of them share.
struct Hall {
    clock: Clock,
    tickets: Tickets,
    times: Times,
    site: watch::Receiver<Option<Arc<Site>>>,
    say: mpsc::UnboundedSender<Heard>,
    places: Mutex<Places>,
    turned_away: Mutex<Complaints>,
    strangers: Arc<Semaphore>,
}

/// Why somebody may not come in: what the front hears, and what the log says.
type No = (Answer, &'static str);

impl Hall {
    fn turns_away(&self, why: &'static str) {
        let now = self.clock.now().since_start;
        let mut count = lock(&self.turned_away);
        if let Some(unsaid) = count.add(now) {
            warn!(unsaid, why, "closed a connection for apps");
        }
    }

    /// For the whole time that somebody is here, also if it is short.
    async fn visit(
        self: Arc<Self>,
        connection: u64,
        mut stream: UnixStream,
        stranger: OwnedSemaphorePermit,
    ) {
        let comes_in = async {
            tokio::select! {
                biased;
                guest = self.comes_in(connection, &mut stream) => guest,
                // The engine ends.
                () = self.say.closed() => {
                    let _ = stream.write_all(Answer::NotNow.line().as_bytes()).await;
                    None
                }
            }
        };
        let Ok(comes_in) = time::timeout(self.times.comes_within, comes_in).await else {
            self.turns_away("nobody has said in time who they are");
            return;
        };
        // From here on it has a place that is its own.
        drop(stranger);
        if let Some(guest) = comes_in {
            guest.stays(stream).await;
        }
    }

    /// `None`: it does not. The front knows by then, if it is still there.
    async fn comes_in(self: &Arc<Self>, connection: u64, stream: &mut UnixStream) -> Option<Guest> {
        let visitor = match read_line(stream).await {
            Ok(visitor) => visitor,
            Err(why) => {
                self.turns_away(why);
                return None;
            }
        };
        let (answer, guest) = match self.asks(connection, &visitor).await {
            Ok(guest) => (Answer::ComeIn, Some(guest)),
            Err((answer, why)) => {
                let (now, address) = (self.clock.now().since_start, visitor.preface.client.ip());
                if let Some(unsaid) = lock(&self.turned_away).add(now) {
                    info!(unsaid, %address, why, "an app or a page may not come in");
                }
                (answer, None)
            }
        };
        let told = stream.write_all(answer.line().as_bytes()).await;
        guest.filter(|_| told.is_ok())
    }

    async fn asks(self: &Arc<Self>, connection: u64, visitor: &Visitor) -> Result<Guest, No> {
        let device = self.who_is(&visitor.who)?;
        let is_page = matches!(visitor.who, Who::Browser { .. });
        let (way, words) = Way::new();
        let (cut, closing) = (Arc::clone(&way.cut), Arc::clone(&way.closing));
        if !lock(&self.places).take(connection, (&device, is_page), &cut) {
            return Err((Answer::TooMany, "there are too many connections already"));
        }
        // From here on it leaves in any case, whatever happens.
        let stay = Stay {
            hall: Arc::clone(self),
            connection,
            has_left: false,
        };
        let not_now = (Answer::NotNow, "the engine is ending");
        let (may, says) = oneshot::channel();
        let came = Heard::Came {
            connection,
            device: device.clone(),
            address: IpAddr::V4(*visitor.preface.client.ip()),
            way,
            may,
        };
        self.say.send(came).map_err(|_| not_now)?;
        if !says.await.map_err(|_| not_now)? {
            // The site has changed in this moment.
            return Err((Answer::Unknown, "it has just been removed"));
        }
        debug!(connection, device = ?Discreet(&device), "an app or a page has come in");
        Ok(Guest {
            stay,
            words,
            cut,
            closing,
        })
    }

    /// Whom the site knows by this key, or who has got this ticket.
    fn who_is(&self, who: &Who) -> Result<DeviceId, No> {
        let site = self.site.borrow().clone();
        // Before the first site nobody is known, and that is not the fault of whoever comes.
        let site = site.filter(|site| site.revision > 0);
        let site = site.ok_or((Answer::NotNow, "the engine has no site yet"))?;
        match who {
            Who::App { key } => {
                let hash = KeyHash::of(key);
                let device = find(&site, |device| device.connection_key == Some(hash));
                let device = device.ok_or((Answer::Unknown, "nobody has this key"))?;
                Ok(device.id.clone())
            }
            Who::Browser { origin, ticket } => {
                if !site.origins.iter().any(|it| it.as_str() == origin) {
                    let why = "no page of this address may call here";
                    return Err((Answer::Forbidden, why));
                }
                let now = self.clock.now().since_start;
                let unknown = (Answer::Unknown, "nobody has this ticket, or not any more");
                let device = self.tickets.take(now, KeyHash::of(ticket));
                device.ok_or(unknown)
            }
        }
    }
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

fn find(site: &Site, is_it: impl Fn(&Device) -> bool) -> Option<&Device> {
    let mut devices = site.extensions.iter().flat_map(|it| &it.devices);
    devices.find(|device| is_it(device))
}

/// Whether the site has this page now. Nobody else gets a ticket.
pub fn is_page(site: &Site, device: &DeviceId) -> bool {
    let page = |it: &Device| it.id == *device && it.kind == DeviceKind::Browser;
    find(site, page).is_some()
}

/// The front sends the line at once, and nothing else before the answer.
async fn read_line(stream: &mut UnixStream) -> Result<Visitor, &'static str> {
    let mut line = Vec::new();
    loop {
        let mut bytes = [0; app::LONGEST];
        match stream.read(&mut bytes).await {
            Ok(0) | Err(_) => return Err("it has ended before it said anything"),
            Ok(length) => line.extend(bytes.iter().take(length)),
        }
        match app::read(&line) {
            Ok(None) => {}
            Ok(Some(visitor)) => return Ok(visitor),
            Err(_) => return Err("the front says something that nobody understands"),
        }
    }
}

/// Who is here. The oldest one has the lowest number.
#[derive(Debug, Default)]
struct Places(BTreeMap<u64, Place>);

#[derive(Debug)]
struct Place {
    device: DeviceId,
    /// In a browser. Those have fewer places together than there are.
    is_page: bool,
    cut: Arc<Notify>,
}

impl Places {
    /// When it has too many, the oldest one of the same device gives way: whoever comes anew has
    /// given it up. When all are taken, that is so for whoever has the most, and when only those
    /// of pages are, for the page that has the most. `false`: none of them has more than one.
    fn take(
        &mut self,
        connection: u64,
        (device, is_page): (&DeviceId, bool),
        cut: &Arc<Notify>,
    ) -> bool {
        let mut of: BTreeMap<&DeviceId, Vec<u64>> = BTreeMap::new();
        for (connection, place) in &self.0 {
            of.entry(&place.device).or_default().push(*connection);
        }
        let own = of.get(device).map_or(&[][..], Vec::as_slice);
        let pages = self.0.values().filter(|it| it.is_page).count();
        let only_pages_are_full = self.0.len() < APP_CONNECTIONS;
        let pages_are_full = is_page && pages >= PAGE_CONNECTIONS;
        let is_full = !only_pages_are_full || pages_are_full;
        let gives_way = if own.len() >= APP_CONNECTIONS_PER_KEY || is_full && !own.is_empty() {
            own.first()
        } else if is_full {
            // An app that gave way would make no room among the pages, and a page that took
            // its place would be one page more than there may be.
            let may_go = |it: &&Vec<u64>| {
                let first = it.first().and_then(|first| self.0.get(first));
                let is_page = first.is_some_and(|place| place.is_page);
                it.len() > 1 && (is_page || !pages_are_full)
            };
            let most = of.values().filter(may_go);
            let Some(first) = most.max_by_key(|it| it.len()).and_then(|it| it.first()) else {
                return false;
            };
            Some(first)
        } else {
            None
        };
        let gives_way = gives_way.copied();
        if let Some(place) = gives_way.and_then(|it| self.0.remove(&it)) {
            place.cut.notify_one();
        }
        let (device, cut) = (device.clone(), Arc::clone(cut));
        let place = Place {
            device,
            is_page,
            cut,
        };
        self.0.insert(connection, place);
        true
    }
}

/// Has a place. When this is dropped, also by a panic, the place is free again and the thread for SIP
/// hears that the connection has ended.
struct Stay {
    hall: Arc<Hall>,
    connection: u64,
    has_left: bool,
}

impl Drop for Stay {
    fn drop(&mut self) {
        let (connection, has_left) = (self.connection, self.has_left);
        lock(&self.hall.places).0.remove(&connection);
        // Nobody listens any more if the engine is ending.
        let _ = self.hall.say.send(Heard::Left {
            connection,
            has_left,
        });
    }
}

/// Somebody who has come in.
struct Guest {
    stay: Stay,
    /// What to say to them.
    words: mpsc::UnboundedReceiver<Word>,
    /// Their connection has to end at once.
    cut: Arc<Notify>,
    /// It is being closed.
    closing: Arc<Notify>,
}

/// How a connection ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    /// Nothing can be said to them any more.
    Gone,
    /// They have said that it is over, and why.
    Theirs(Option<u16>),
    /// We say it.
    Ours(u16),
}

impl Guest {
    async fn stays(mut self, mut stream: UnixStream) {
        let mut out = Vec::new();
        let end = self.talks(&mut stream, &mut out).await;
        let Self { mut stay, .. } = self;
        let (connection, times) = (stay.connection, stay.hall.times);
        debug!(connection, ?end, "an app or a page has gone");
        stay.has_left = matches!(end, End::Theirs(Some(code::LEFT)));
        // Now, because its calls should not wait for the last words.
        drop(stay);
        let last = match end {
            End::Gone => return,
            End::Theirs(why) => why.unwrap_or(code::DONE),
            End::Ours(why) => why,
        };
        out.extend(webs::close(last));
        let _ = time::timeout(times.leaves_within, say_goodbye(&mut stream, &out)).await;
    }

    /// `out`: what still has to go out when it ends.
    async fn talks(&mut self, stream: &mut UnixStream, out: &mut Vec<u8>) -> End {
        let (mut from, mut to) = stream.split();
        let mut incoming = Incoming::new(SIP_BYTES_APP);
        let mut bytes = vec![0; READ_BYTES];
        // What of them is still to be looked at.
        let mut unread = 0..0;
        // Of the message that is going out.
        let mut room = None;
        let turns = Arc::new(Semaphore::new(1));
        let (connection, times) = (self.stay.connection, self.stay.hall.times);
        let every = times.ping_every;
        let mut unanswered = 0;
        let mut ping_at = Instant::now() + every;
        // Once it is being closed: when it is cut, if it has not read by then what was said
        // before. The word that closes it waits behind that.
        let mut cut_at = None;
        loop {
            tokio::select! {
                () = self.cut.notified() => return End::Gone,
                () = self.closing.notified(), if cut_at.is_none() => {
                    cut_at = Some(Instant::now() + times.leaves_within);
                }
                () = time::sleep_until(cut_at.unwrap_or(ping_at)), if cut_at.is_some() => {
                    return End::Gone;
                }
                () = time::sleep_until(ping_at) => {
                    if unanswered >= UNANSWERED {
                        return End::Gone;
                    }
                    unanswered += 1;
                    out.extend(webs::ping(b""));
                    // Counted from now, so that after a pause of the engine there are not several.
                    ping_at = Instant::now() + every;
                }
                written = to.write(out), if !out.is_empty() => match written {
                    Ok(0) | Err(_) => return End::Gone,
                    Ok(length) => {
                        out.drain(..length);
                        room = room.filter(|_| !out.is_empty());
                    }
                },
                word = self.words.recv(), if out.is_empty() => match word {
                    Some(Word::Message(message, its_room)) => {
                        *out = webs::bytes(&message);
                        room = Some(its_room);
                    }
                    Some(Word::Close(why)) => return End::Ours(why),
                    // The engine ends.
                    None => return End::Ours(code::GOING_AWAY),
                },
                turn = Arc::clone(&turns).acquire_owned(),
                    if !unread.is_empty() && out.len() <= ANSWERS_BYTES =>
                {
                    let mut rest = bytes.get(unread.clone()).unwrap_or_default();
                    let got = incoming.next(&mut rest);
                    unread.start = unread.end - rest.len();
                    match (got, turn) {
                        (Ok(Some(Got::Message(message))), Ok(turn)) => {
                            let said = Heard::Said { connection, message, turn };
                            if self.stay.hall.say.send(said).is_err() {
                                return End::Ours(code::GOING_AWAY);
                            }
                        }
                        (Ok(Some(Got::Ping(content))), _) => out.extend(webs::pong(&content)),
                        (Ok(Some(Got::Close(why))), _) => return End::Theirs(why),
                        (Ok(_), _) => {}
                        (Err(wrong), _) => return End::Ours(wrong.code()),
                    }
                }
                came = from.read(&mut bytes), if unread.is_empty() => match came {
                    Ok(0) | Err(_) => return End::Gone,
                    Ok(length) => {
                        unread = 0..length;
                        // Whatever it is, somebody is there.
                        unanswered = 0;
                    }
                },
            }
        }
    }
}

/// What is said last arrives only if they close their end first, or if there is time enough.
async fn say_goodbye(stream: &mut UnixStream, last: &[u8]) -> io::Result<()> {
    stream.write_all(last).await?;
    stream.shutdown().await?;
    let mut rest = [0; 512];
    while stream.read(&mut rest).await? > 0 {}
    Ok(())
}

#[cfg(test)]
mod tests;
