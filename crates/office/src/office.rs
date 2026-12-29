use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fmt::Display,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use calls::{Earlier, Exchange, Input, Output};
use link::{
    Device, EmergencyRoute, Entry, Extension, OutsideNumber, Site, Spending, Store, Target,
};
use sealed::Identity;
use sip::{Closing, LineAt, Path, Sip};
use sound::Sound;
use types::{
    Caller, DatabaseId, DeviceId, DeviceKind, DisplayName, ExtensionId, ExtensionNumber, KeyHash,
    Lane, LegId, Maker, Net, Now, NumberKind, OfficeId, Random, Repeatable, Secret, SignalOrder,
    SipDigest, SoundKind, SoundOrder, Timestamp, Where,
    limits::{APP_SOUND_PORT, TRUNK_PORTS},
};

use crate::{
    line::{Line, Provider},
    mailbox::{Keeps, Mailbox},
    message::{Message, Start},
    meter::{Part, work_of},
    network::{Network, Packet, Weather},
    page,
    phone::{Call, GIVE_UP, Login, Phone, State},
    referee::Referee,
    talk,
};

const OFFICE: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 2);
const SIP_PORT: u16 = 5060;
const FIRST_SOUND_PORT: u16 = 10000;
/// Phones, and providers inside. Whatever goes anywhere else passes a router, see `Setup::public`.
const LOCAL: &str = "192.168.0.0/16";
/// More at the same moment means that a part goes round in circles.
const STEPS_AT_ONCE: u32 = 20_000;
/// So long the engine still sends what has to be sent once it has to end.
const GOODBYE: Duration = Duration::from_secs(1);
/// Longer than anything that a call can leave behind. The last message of a call is repeated for
/// 32 seconds at most, and what is left of it stays for another 32.
const EVERYTHING_IS_OVER: Duration = Duration::from_secs(70);
/// In a storm, a phone can miss that its call is over. It stops ringing after a minute. The same can
/// happen on a line: if all that it says gets lost, nobody may take the call back (RFC 3261, 9.1).
const EVERYTHING_IS_OVER_AFTER_RINGING: Duration = Duration::from_secs(140);

/// Where somebody outside is who has no line: a page in a browser at home.
const OUTSIDE: [u8; 3] = [198, 51, 100];
/// What a page hears when the office closes its connection (RFC 6455, 7.4): because another page
/// of the same person is the phone now, or for any other reason.
const REPLACED: u16 = 4001;
const GOING_AWAY: u16 = 1001;
/// Which phone, counted from 0 in the order of `Setup::extensions`. The pages come behind all desk
/// phones, in the order of `Setup::pages`.
pub type PhoneId = usize;

/// Where a page in a browser is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageIs {
    /// On the network of the office, like its desk phones.
    InTheOffice,
    /// Somewhere on the internet.
    Outside,
}

/// Which provider, counted from 0 in the order of `Setup::providers`.
pub type LineId = usize;

/// Somebody who can talk: at a phone of the office, or at the other end of a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    Phone(PhoneId),
    Outside(LineId),
}

impl From<PhoneId> for Who {
    fn from(phone: PhoneId) -> Self {
        Self::Phone(phone)
    }
}

/// Where a message of the signalling goes, seen from the office.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    From(PhoneId),
    To(PhoneId),
    FromLine(LineId),
    ToLine(LineId),
}

/// How much of everything there is right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Open {
    /// As the exchange counts them, and as follows from what the parts say to each other.
    pub legs: [usize; 2],
    /// Each of them has two ports.
    pub with_sound: usize,
    /// During a call, and without a result so far.
    pub rounds: usize,
}

type Loses = Box<dyn FnMut(Way, &Message) -> bool>;
type Changes = Box<dyn FnOnce(Site) -> Site>;

pub struct Setup {
    /// Numbers, and how many phones each of them has.
    pub extensions: Vec<(&'static str, usize)>,
    pub weather: Weather,
    pub seed: u64,
    /// With another one, the same seeds give other storms.
    pub luck: u64,
    /// How many legs can have sound at the same time.
    pub sound_legs: u16,
    /// Who is at the other ends of lines. Each line has its main number, which leads to the first
    /// extension, and a route for calls for help, before `change`.
    pub providers: Vec<Provider>,
    /// Where the engine is seen from outside, as behind the router of a data centre. `None`: it has
    /// its own address there as well.
    pub public: Option<Ipv4Addr>,
    /// What whoever keeps the messages says when somebody would leave one.
    pub keeps: Keeps,
    /// The numbers of the extensions that have a page in a browser as well, and where each is.
    pub pages: Vec<(&'static str, PageIs)>,
    /// The numbers of the extensions that have an app as well, on a mobile phone somewhere on the
    /// internet. A push can wake it.
    pub apps: Vec<&'static str>,
    /// Whatever a test wants otherwise in the site.
    pub change: Changes,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            extensions: vec![("101", 1), ("102", 1)],
            weather: Weather::Fine,
            seed: 1,
            luck: 0,
            sound_legs: 20,
            providers: Vec::new(),
            public: None,
            keeps: Keeps::default(),
            pages: Vec::new(),
            apps: Vec::new(),
            change: Box::new(|site| site),
        }
    }
}

enum Event {
    Arrives(Packet),
    /// What a page says through this connection, and what it hears.
    Says(u64, Vec<u8>),
    Hears(u64, Vec<u8>),
    /// The page hears that the engine has closed this connection, and with which code.
    Closed(u64, u16),
    /// The engine hears that this connection has ended. `true`: the page has said goodbye.
    Ended(u64, bool),
    ToSip(SignalOrder),
    ToSound(SoundOrder),
    ToCalls(Input),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Queue {
    ToSip,
    ToSound,
    SipToCalls,
    SoundToCalls,
    KeeperToCalls,
}

/// What the engine begins with, each time that it starts.
struct Engine {
    sip: sip::Settings,
    sound: sound::Settings,
    site: Arc<Site>,
    seeds: Repeatable,
    /// What a name server says about the lines whose server has a name.
    names: Vec<LineAt>,
    /// Who the engine is for pages. Without any page it needs none.
    identity: Option<Arc<Identity>>,
}

/// Whoever installs the engine sets both, see `calls::Settings`.
const MINUTES: calls::Settings = calls::Settings {
    ring: None,
    longest_call: types::limits::LONGEST_CALL,
    most_minutes: 1000,
    most_overseas_minutes: 0,
};

impl Engine {
    fn start(&mut self) -> (Sip, Exchange, Sound) {
        let mut random = || Box::new(Repeatable::new(next_seed(&mut self.seeds)));
        let site = &self.site;
        let sip = work_of(Part::Sip, || {
            Sip::new(self.sip.clone(), site.clone(), random())
        });
        let exchange = work_of(Part::Exchange, || {
            Exchange::new(MINUTES, site.clone(), random())
                .with_sentence(true)
                .with_messages(true)
        });
        let sound = work_of(Part::Sound, || {
            let sound = Sound::new(self.sound.clone(), random());
            match &self.identity {
                Some(identity) => sound.with_apps(Arc::clone(identity)),
                None => sound,
            }
        });
        (sip, exchange, sound)
    }
}

fn next_seed(seeds: &mut Repeatable) -> u64 {
    let mut bytes = [0; 8];
    seeds.fill(&mut bytes);
    u64::from_le_bytes(bytes)
}

pub struct Office {
    now: Duration,
    engine: Engine,
    /// When the engine has started. Its own clock begins there.
    started: Duration,
    sip: Sip,
    exchange: Exchange,
    sound: Sound,
    network: Network,
    pub phones: Vec<Phone>,
    pub lines: Vec<Line>,
    /// What happens next. The number keeps things in order that happen at the same time.
    due: BTreeMap<(Duration, u64), Event>,
    events: u64,
    steps_now: u32,
    /// When the last message of each queue arrives. The next one cannot overtake it.
    queues: BTreeMap<(Queue, bool), Duration>,
    /// Every connection that there was, as the engine counts them, and whose page each one is.
    connections: BTreeMap<u64, PhoneId>,
    last_connection: u64,
    /// Those that the engine has open. A page can have lost one before the engine notices.
    open: BTreeSet<u64>,
    /// When the last message of each connection arrives, to the engine or from it. The next one
    /// cannot overtake it.
    in_order: BTreeMap<(u64, bool), Duration>,
    /// The page whose leg this is, for what the engine plays to it.
    page_legs: BTreeMap<LegId, PhoneId>,
    sound_ports: Vec<u16>,
    pub mailbox: Mailbox,
    referee: Referee,
    pub journal: Vec<(Store, Entry)>,
    /// What the server was told, if it is there: whose apps a push has to wake, and until when.
    pub told: Vec<link::Event>,
    /// The calls for help in it, and when each was written.
    for_help: Vec<(Timestamp, Entry)>,
    trace: Vec<String>,
    /// Packets that went to nobody.
    astray: Vec<String>,
    /// What goes out for lines that have no provider here, so nobody replies.
    pub to_lines: Vec<(SocketAddr, Vec<u8>)>,
    /// Where a test sends packets of its own from, and what came back there.
    strangers: BTreeMap<SocketAddr, Vec<Vec<u8>>>,
    /// Every message that the phones have sent.
    pub sent: Vec<Vec<u8>>,
    /// A test sets this before two phones want something at the same moment. Only then may the
    /// number of a description jump, see `Phone::jumps`.
    pub offers_may_cross: bool,
    loses: Option<Loses>,
    /// Each `INVITE` and `BYE` of which a storm or a test has lost a copy, a reply or the `ACK`.
    /// See `Phone::unheard`.
    lost: BTreeSet<String>,
    /// Until when each `INVITE` of the engine waits for a first reply, or `None` once the engine has
    /// heard one. A refusal that comes later finds nobody (RFC 3261, 17.1.1.2), so it gets no `ACK`.
    waits: BTreeMap<String, Option<Duration>>,
}

impl Setup {
    pub fn open(self) -> Office {
        let chance = self.seed + self.luck;
        let mut seeds = Repeatable::new(chance);
        let office = SocketAddr::from((OFFICE, SIP_PORT));
        let mut phones = Vec::new();
        let mut pages = Vec::new();
        let mut ids = Repeatable::new(next_seed(&mut seeds));
        let extensions = self.extensions.iter().map(|(number, count)| {
            let extension = ExtensionId::generate(&mut ids);
            let devices = (0..*count).map(|_| {
                let id = DeviceId::generate(&mut ids);
                let password = format!("password-of-{id}");
                let who = u16::try_from(phones.len()).expect("not that many phones");
                let last = u8::try_from(101 + who).expect("not that many phones");
                let address = SocketAddr::from(([192, 168, 1, last], SIP_PORT));
                let login = Login {
                    user: id.as_str().into(),
                    password: password.clone(),
                };
                let seed = next_seed(&mut seeds);
                phones.push(Phone::new(who, login, address, office, seed));
                let password = Secret::parse(&password).expect("a password");
                let digest = SipDigest::new(&id, &password);
                Device {
                    digest: Some(digest),
                    id,
                    kind: DeviceKind::Desk,
                    connection_key: None,
                    can_wake: false,
                    office: None,
                }
            });
            let mut devices: Vec<Device> = devices.collect();
            let has_page = |(at, _): &&(&str, PageIs)| at == number;
            for (_, place) in self.pages.iter().filter(has_page) {
                let id = DeviceId::generate(&mut ids);
                pages.push((id.clone(), *place, String::new()));
                devices.push(Device {
                    digest: None,
                    id,
                    kind: DeviceKind::Browser,
                    connection_key: None,
                    can_wake: false,
                    office: None,
                });
            }
            // For all that happens here an app is a page that has a password: it comes through a
            // connection, and its sound is sealed.
            if self.apps.contains(number) {
                let id = DeviceId::generate(&mut ids);
                let password = format!("password-of-{id}");
                pages.push((id.clone(), PageIs::Outside, password.clone()));
                let password = Secret::parse(&password).expect("a password");
                devices.push(Device {
                    digest: Some(SipDigest::new(&id, &password)),
                    connection_key: Some(KeyHash::of(id.as_str())),
                    id,
                    kind: DeviceKind::App,
                    can_wake: true,
                    office: None,
                });
            }
            Extension {
                id: extension,
                number: ExtensionNumber::parse(number).expect("an extension"),
                name: DisplayName::parse(&format!("Phone {number}")).expect("a name"),
                devices,
                takes_messages: false,
                shows: None,
                minutes_a_day: None,
                seconds: 30,
                then: None,
                away: false,
            }
        });
        let database = DatabaseId::parse(&"5a".repeat(16)).expect("an ID");
        let place = link::Office {
            id: OfficeId(1),
            name: DisplayName::parse("Office").expect("a name"),
            networks: Vec::new(),
            area_code: "07".into(),
        };
        let site = Site {
            extensions: extensions.collect(),
            revision: 1,
            zone: "Australia/Brisbane".into(),
            offices: vec![place],
            ..Site::empty(database)
        };
        let site = (self.change)(with_lines(site, &self.providers));
        link::check(&site).expect("a site that follows the rules");
        let identity = (!pages.is_empty()).then(page::of_the_engine);
        for (id, place, password) in pages {
            let who = u16::try_from(phones.len()).expect("not that many phones");
            let last = u8::try_from(101 + who).expect("not that many phones");
            let [a, b, c] = OUTSIDE;
            let (address, engine) = match (place, self.public) {
                (PageIs::InTheOffice, _) => ([192, 168, 1, last], OFFICE),
                (PageIs::Outside, Some(public)) => ([a, b, c, last], public),
                (PageIs::Outside, None) => ([a, b, c, last], OFFICE),
            };
            // Its signalling has no port: it goes through a connection.
            let address = SocketAddr::from((address, 0));
            // A page has no password: its ticket has let it in. An app signs in with its own.
            let login = Login {
                user: id.as_str().into(),
                password,
            };
            let mut phone = Phone::new(who, login, address, office, next_seed(&mut seeds));
            phone.in_a_browser(engine.into());
            phones.push(phone);
        }
        let names = self.providers.iter().filter_map(whose_name);
        let names = names.collect();
        let lines = self.providers.into_iter().enumerate();
        let lines = lines.map(|(n, provider)| {
            let engine = match (provider.line.inside, self.public) {
                (false, Some(public)) => public,
                _ => OFFICE,
            };
            let numbers = site.numbers.iter();
            let numbers = numbers.filter(|it| it.trunk == provider.line.id);
            let numbers = numbers.map(|it| it.number.as_str().to_owned()).collect();
            // Nobody outside learns who has which device, or how the office is built.
            let devices = site.extensions.iter().flat_map(|it| &it.devices);
            let secrets = devices.map(|it| it.id.as_str().to_owned());
            let network = (engine != OFFICE).then(|| "192.168.".to_owned());
            let secrets = secrets.chain(network).collect();
            let engine = SocketAddr::from((engine, provider.line.our_port));
            let seed = next_seed(&mut seeds);
            Line::new(n, provider, engine, numbers, secrets, seed)
        });
        let lines = lines.collect();
        let site = Arc::new(site);
        let local: Vec<Net> = vec![LOCAL.parse().expect("a network")];
        let public = self.public.map(Into::into);
        let sip = sip::Settings {
            office,
            public,
            local: local.clone(),
            emergency_without_sign_in: true,
            signs_in: true,
        };
        let sound_ports: Vec<u16> = (0..self.sound_legs)
            .map(|n| FIRST_SOUND_PORT + 2 * n)
            .collect();
        let sound = sound::Settings {
            office: OFFICE.into(),
            public,
            local,
            ports: sound_ports.clone(),
            app_port: APP_SOUND_PORT,
        };
        let mut engine = Engine {
            sip,
            sound,
            site,
            seeds,
            names,
            identity,
        };
        let (sip, exchange, sound) = engine.start();
        let mut office = Office {
            now: Duration::ZERO,
            engine,
            started: Duration::ZERO,
            sip,
            exchange,
            sound,
            network: Network::new(self.weather, chance),
            phones,
            lines,
            due: BTreeMap::new(),
            events: 0,
            steps_now: 0,
            queues: BTreeMap::new(),
            connections: BTreeMap::new(),
            last_connection: 0,
            open: BTreeSet::new(),
            in_order: BTreeMap::new(),
            page_legs: BTreeMap::new(),
            sound_ports,
            mailbox: Mailbox::new(self.keeps, chance),
            referee: Referee::default(),
            journal: Vec::new(),
            told: Vec::new(),
            for_help: Vec::new(),
            trace: vec![format!(
                "weather {:?}, seed {}, luck {}",
                self.weather, self.seed, self.luck
            )],
            astray: Vec::new(),
            to_lines: Vec::new(),
            strangers: BTreeMap::new(),
            sent: Vec::new(),
            offers_may_cross: false,
            loses: None,
            lost: BTreeSet::new(),
            waits: BTreeMap::new(),
        };
        office.look_up_names();
        office
    }
}

/// Adds the lines of these providers, and all that a site needs with them.
fn with_lines(mut site: Site, providers: &[Provider]) -> Site {
    let first = site.extensions.first().map(|it| it.id);
    let Some(first) = first.filter(|_| !providers.is_empty()) else {
        return site;
    };
    for Provider { line, .. } in providers {
        // Two machines of one provider have the same line.
        if site.trunks.iter().any(|known| known.id == line.id) {
            continue;
        }
        site.trunks.push(line.clone());
        site.numbers.push(OutsideNumber {
            number: line.main_number.clone(),
            name: None,
            trunk: line.id,
            target: Target::Extension(first),
            if_unreachable: None,
        });
        site.emergency.push(EmergencyRoute {
            trunk: line.id,
            callback: first,
        });
    }
    site.spending = Some(Spending {
        minutes_a_day: 1000,
        extension_minutes_a_day: 1000,
        overseas_minutes_a_day: 0,
        overseas: Vec::new(),
    });
    site.allowed = vec![NumberKind::Landline, NumberKind::Mobile, NumberKind::Free];
    site
}

/// What a name server says about the server of this line. `None`: it has an address already.
fn whose_name(provider: &Provider) -> Option<LineAt> {
    let Provider { line, address, .. } = provider;
    line.server.parse::<Ipv4Addr>().is_err().then(|| LineAt {
        line: line.id,
        server: line.server.clone(),
        port: line.port,
        addresses: vec![*address],
    })
}

impl Office {
    pub fn now(&self) -> Duration {
        self.now
    }

    /// Every phone signs in. It has to work. A page comes in first.
    pub fn sign_in(&mut self) {
        for phone in 0..self.phones.len() {
            if self.phone(phone).page.is_some() {
                self.comes_in(phone);
            }
            self.do_with(phone, |phone, now| phone.register(now));
        }
        self.wait(
            "every phone to sign in",
            Duration::from_secs(32),
            |office| {
                let mut phones = office.phones.iter();
                phones.all(|phone| phone.registered_until.is_some())
            },
        );
    }

    /// The engine ends as it should and starts again, as `crates/engine` does it: it knows the site,
    /// where the phones are and at home, and which calls for help there were.
    pub fn restart(&mut self) {
        self.say("the engine ends");
        self.with_calls(Input::Stop);
        self.run(GOODBYE);
        let wrong = [self.wrong(), self.referee.left()].concat();
        assert!(wrong.is_empty(), "at the end:\n{}", wrong.join("\n"));
        self.due
            .retain(|_, event| matches!(event, Event::Arrives(_)));
        // Every connection ends with the engine, and each page comes back by itself.
        let open = std::mem::take(&mut self.open);
        let pages: Vec<PhoneId> = open.iter().filter_map(|it| self.page_of(*it)).collect();
        for connection in open {
            self.is_closed(connection, GOING_AWAY);
        }
        (self.in_order, self.page_legs) = Default::default();
        let now = self.moment();
        let (homes, phones) = (self.sip.homes(now), self.sip.registrations(now));
        let lines = self.sip.lines_at();

        self.say("the engine starts again");
        (self.sip, self.exchange, self.sound) = self.engine.start();
        self.started = self.now;
        self.referee.begin_anew();
        self.mailbox.begins_anew();
        for line in &mut self.lines {
            line.engine_begins_anew();
        }
        self.with_sip(|sip, now, out| {
            sip.restore_homes(now, homes);
            sip.restore(now, phones, out);
            sip.restore_lines(now, &lines);
        });
        let entries = self.for_help.iter().map(|(at, entry)| Earlier {
            at: *at,
            entry: entry.clone(),
            is_at_home: self.was_at_home(entry),
        });
        let entries = Input::Attempts(entries.collect());
        self.pass_on(Queue::SipToCalls, Lane::Emergency, Event::ToCalls(entries));
        let site = self.engine.site.clone();
        self.with_sip(|sip, now, out| sip.site_from_server(now, site, out));
        for page in pages {
            self.comes_in(page);
            self.do_with(page, |page, now| page.register(now));
        }
    }

    /// The server is there, so it can send a push to an app, or it is gone.
    pub fn server_is_here(&mut self, is_here: bool) {
        self.say(format_args!("the server is here: {is_here}"));
        self.with_calls(Input::ServerHere(is_here));
    }

    // --- Pages in a browser ---

    /// A page opens a connection, and the front lets it in. It has not signed in yet. If it had a
    /// connection before, it does not use that any more, and the engine does not know.
    pub fn comes_in(&mut self, page: PhoneId) {
        self.last_connection += 1;
        let connection = self.last_connection;
        self.say(format_args!(
            "page {page} comes in through connection {connection}"
        ));
        let it = self.phones.get_mut(page).expect("a phone");
        let device = DeviceId::parse(&it.user).expect("the name of a device");
        let address = it.address.ip();
        it.page.as_mut().expect("a page").connection = Some(connection);
        self.connections.insert(connection, page);
        self.open.insert(connection);
        let mut is_let_in = false;
        self.with_sip(|sip, now, out| {
            is_let_in = sip.opened(now, connection, &device, address, out);
        });
        if !is_let_in {
            self.open.remove(&connection);
            self.is_closed(connection, GOING_AWAY);
        }
    }

    /// The connection of a page breaks, and both ends notice at once.
    pub fn cut(&mut self, page: PhoneId) {
        if let Some(connection) = self.goes_dark(page) {
            self.is_found_dead(connection);
        }
    }

    /// The connection of a page is dead, and the engine has not noticed yet. Gives which one.
    pub fn goes_dark(&mut self, page: PhoneId) -> Option<u64> {
        self.say(format_args!("page {page} has no connection any more"));
        let its = self.phones.get_mut(page)?.page.as_mut()?;
        its.connection.take()
    }

    /// The engine notices that nobody is at the other end of this connection.
    pub fn is_found_dead(&mut self, connection: u64) {
        self.say(format_args!("connection {connection} is found dead"));
        if self.open.remove(&connection) {
            self.with_sip(|sip, now, out| sip.closed(now, connection, false, out));
        }
    }

    /// Somebody closes the page. Its calls end with it, and it says goodbye, which the engine hears
    /// behind all that the page has said before.
    pub fn leaves(&mut self, page: PhoneId) {
        self.say(format_args!("page {page} is closed"));
        let now = self.now;
        let it = self.phones.get_mut(page).expect("a phone");
        it.is_closed(now);
        let its = it.page.as_mut().expect("a page");
        its.says.clear();
        if let Some(connection) = its.connection.take() {
            let at = self.in_order(connection, true);
            self.at(at, Event::Ended(connection, true));
        }
    }

    /// The network of a page changes, so its sound comes from another address from now on. Gives
    /// the connection that it had, which is dead now. The engine does not know.
    pub fn moves(&mut self, page: PhoneId) -> Option<u64> {
        self.say(format_args!("page {page} is on another network"));
        let it = self.phones.get_mut(page)?;
        let before = it.address;
        let IpAddr::V4(old) = before.ip() else {
            return None;
        };
        let [a, b, c, last] = old.octets();
        it.moves_to(Ipv4Addr::new(a, b, c, last ^ 0x80).into());
        // What is still on its way to the old one finds nobody, and that is nobody's fault.
        self.strangers.entry(before).or_default();
        self.goes_dark(page)
    }

    /// Whether the sound of the last call of this phone is sealed with keys that both ends have.
    /// A desk phone needs none.
    pub fn is_ready(&self, phone: PhoneId) -> bool {
        self.phone(phone).is_ready()
    }

    fn page_of(&self, connection: u64) -> Option<PhoneId> {
        self.connections.get(&connection).copied()
    }

    /// When the next message of this connection arrives, to the engine or from it. A connection
    /// keeps the order.
    fn in_order(&mut self, connection: u64, to_engine: bool) -> Duration {
        let wait = self.network.in_order();
        let last = self.in_order.entry((connection, to_engine)).or_default();
        *last = (*last).max(self.now + wait);
        *last
    }

    /// The page hears that its connection is closed, if it still has that one.
    fn is_closed(&mut self, connection: u64, code: u16) {
        let page = self.page_of(connection);
        let page = page.and_then(|page| self.phones.get_mut(page)?.page.as_mut());
        if let Some(page) = page.filter(|page| page.connection == Some(connection)) {
            page.connection = None;
            page.closed.push(code);
        }
    }

    /// Nobody will ever get this message, and whoever waits for it or for its reply is not wrong.
    fn is_never_heard(&mut self, bytes: &[u8]) {
        let message = Message::read_any(bytes);
        self.lost
            .extend(message.iter().filter_map(Message::handshake));
    }

    /// The engine says this through a connection.
    fn page_gets(&mut self, connection: u64, bytes: Vec<u8>) {
        let message = Message::read_any(&bytes);
        if let Ok(message) = &message {
            self.referee.engine_sends(message);
        }
        let what = message.map_or_else(|e| e, |m| m.summary());
        self.say(format_args!(".2 > connection {connection}  {what}"));
        if !self.open.contains(&connection) {
            let wrong = format!("sip sends to connection {connection}, which is not open");
            return self.astray.push(wrong);
        }
        let at = self.in_order(connection, false);
        self.at(at, Event::Hears(connection, bytes));
    }

    /// The engine closes a connection. The page hears of it behind all that was said before.
    fn closes(&mut self, connection: u64, why: Closing) {
        self.say(format_args!(
            "the engine closes connection {connection}: {why:?}"
        ));
        if !self.open.remove(&connection) {
            let wrong = format!("sip closes connection {connection}, which is not open");
            return self.astray.push(wrong);
        }
        let code = match why {
            Closing::Replaced => REPLACED,
            Closing::Over => GOING_AWAY,
        };
        let at = self.in_order(connection, false);
        self.at(at, Event::Closed(connection, code));
        // The thread that has the connections says so a moment later.
        let at = self.now + Duration::from_micros(self.network.below(3000));
        self.at(at, Event::Ended(connection, false));
    }

    /// What a page has said arrives at the engine, if the engine still listens there.
    fn page_says(&mut self, connection: u64, bytes: &[u8]) {
        if !self.open.contains(&connection) {
            return self.is_never_heard(bytes);
        }
        if let Ok(message) = Message::read_any(bytes) {
            self.referee.engine_gets(&message);
        }
        let path = Path::App { connection };
        self.with_sip(|sip, now, out| sip.received(now, path, bytes, out));
    }

    /// What the engine has said arrives at the page, if that still has this connection.
    fn page_hears(&mut self, connection: u64, bytes: &[u8]) {
        let page = self.page_of(connection);
        let has_it = |page: &PhoneId| {
            let its = self.phone(*page).page.as_ref();
            its.is_some_and(|its| its.connection == Some(connection))
        };
        match page.filter(has_it) {
            Some(page) => self.do_with(page, |page, now| page.hears(now, bytes)),
            None => self.is_never_heard(bytes),
        }
    }

    /// The engine plays something to this leg. If that is a page, nobody on the way can see it.
    fn plays_to(&mut self, leg: LegId) {
        let page = self.page_legs.get(&leg);
        if let Some(page) = page.and_then(|page| self.phones.get_mut(*page)) {
            page.is_played_to_all();
        }
    }

    /// Remembers which legs are those of pages.
    fn looks_at(&mut self, order: &SoundOrder) {
        match order {
            SoundOrder::Open {
                leg,
                kind: SoundKind::App {
                    browser_at: Some(at),
                },
                ..
            } => {
                let mut phones = self.phones.iter();
                let page = phones.position(|it| it.page.is_some() && it.address.ip() == *at);
                self.page_legs.extend(page.map(|page| (*leg, page)));
            }
            SoundOrder::Close { leg } => {
                self.page_legs.remove(leg);
            }
            SoundOrder::Play { leg, .. } | SoundOrder::TakeMessage { leg } => self.plays_to(*leg),
            _ => {}
        }
    }

    fn was_at_home(&self, entry: &Entry) -> bool {
        match entry {
            Entry::Emergency {
                by: Caller::Device(device),
                address,
                ..
            } => self.sip.is_at_home(device, *address),
            _ => false,
        }
    }

    /// What signalling says: whether whoever signs in here is at home at the address of this phone.
    pub fn is_at_home(&self, phone: PhoneId) -> bool {
        let phone = self.phone(phone);
        let device = DeviceId::parse(&phone.user).expect("the name of a device");
        self.sip
            .is_at_home(&device, Where::Direct(phone.address.ip()))
    }

    /// Returns which call of this phone it is.
    pub fn dial(&mut self, phone: PhoneId, number: &str) -> usize {
        self.say(format_args!("phone {phone} dials {number}"));
        self.do_with(phone, |phone, now| phone.dial(now, number))
    }

    /// Calls emergency services with this SIP address, however a phone may write it. No line can take
    /// that, so all that the phone hears comes from the engine.
    pub fn call_for_help(&mut self, phone: PhoneId, uri: &str) {
        self.say(format_args!("phone {phone} calls {uri} for help"));
        self.do_with(phone, |phone, now| {
            let call = phone.dial_address(now, uri.into());
            let call = phone.calls.get_mut(call).expect("the call that it makes");
            call.is_for_help = true;
        });
    }

    /// The same where a line can take the call. Until somebody answers there, all that the phone
    /// hears comes from the engine.
    pub fn call_for_help_on_line(&mut self, phone: PhoneId, number: &str) {
        self.say(format_args!("phone {phone} dials {number} for help"));
        self.do_with(phone, |phone, now| {
            let call = phone.dial(now, number);
            let call = phone.calls.get_mut(call).expect("the call that it makes");
            (call.is_for_help, call.can_reach_line) = (true, true);
        });
    }

    /// Somebody outside calls a number of the office, see `Line::call_in`.
    pub fn call_in(&mut self, line: LineId, from: Option<&str>, number: &str) {
        self.say(format_args!("{from:?} calls {number} on line {line}"));
        let now = self.now;
        let it = self.lines.get_mut(line).expect("a line");
        it.call_in(now, from, number);
        self.send_from_line(line);
    }

    /// A name server answers for each line whose server has a name.
    pub fn look_up_names(&mut self) {
        for found in self.engine.names.clone() {
            self.with_sip(|sip, now, _| sip.line_is_at(now, &found));
        }
    }

    /// The extension with this number.
    pub fn id_of(&self, number: &str) -> ExtensionId {
        let mut extensions = self.engine.site.extensions.iter();
        let it = extensions.find(|it| it.number.as_str() == number);
        it.expect("an extension with this number").id
    }

    pub fn line(&self, line: LineId) -> &Line {
        self.lines.get(line).expect("a line")
    }

    /// Whether the provider of this line has signed it in.
    pub fn is_signed_in(&self, line: LineId) -> bool {
        self.line(line).is_signed_in(self.now)
    }

    /// What signalling says about each line.
    pub fn looks(&self) -> Vec<sip::LineLook> {
        self.sip.lines()
    }

    pub fn answer(&mut self, phone: impl Into<Who>) {
        let phone = phone.into();
        self.say(format_args!("{phone:?} answers"));
        self.do_with(phone, |phone, now| {
            let last = phone.calls.len().saturating_sub(1);
            phone.answer(now, last);
        });
    }

    pub fn hang_up(&mut self, phone: impl Into<Who>) {
        let phone = phone.into();
        self.say(format_args!("{phone:?} hangs up"));
        self.do_with(phone, |phone, now| {
            let last = phone.calls.len().saturating_sub(1);
            phone.hang_up(now, last);
        });
    }

    pub fn do_with<T>(
        &mut self,
        phone: impl Into<Who>,
        work: impl FnOnce(&mut Phone, Duration) -> T,
    ) -> T {
        let now = self.now;
        match phone.into() {
            Who::Phone(phone) => {
                let done = work(self.phones.get_mut(phone).expect("a phone"), now);
                self.send_from(phone);
                done
            }
            Who::Outside(line) => {
                let line_there = self.lines.get_mut(line).expect("a line");
                let done = work(&mut line_there.people, now);
                self.send_from_line(line);
                done
            }
        }
    }

    /// A packet that no phone would send, or not from there. Never lost.
    pub fn send_as(&mut self, from: SocketAddr, port: u16, bytes: Vec<u8>) {
        self.say(format_args!(
            "a stranger at {from} sends {} bytes to {port}",
            bytes.len()
        ));
        self.strangers.entry(from).or_default();
        let to = SocketAddr::from((OFFICE, port));
        let packet = Packet { from, to, bytes };
        self.at(self.now + Duration::from_millis(1), Event::Arrives(packet));
    }

    /// What has come back to where `send_as` sent from.
    pub fn came_back(&self, to: SocketAddr) -> &[Vec<u8>] {
        self.strangers.get(&to).map_or(&[], Vec::as_slice)
    }

    /// Longer than anything that has to happen can take, unless it goes wrong.
    pub fn patience(&self) -> Duration {
        match self.network.weather() {
            Weather::Fine => Duration::from_secs(1),
            Weather::EveryThird => Duration::from_secs(20),
            // Two requests that are repeated until nobody waits any longer, and what follows them.
            Weather::Storm => Duration::from_secs(130),
        }
    }

    pub fn is_storm(&self) -> bool {
        self.network.weather() == Weather::Storm
    }

    pub fn weather(&mut self, weather: Weather) {
        self.say(format_args!("the weather is {weather:?}"));
        self.network.change(weather);
    }

    /// From now on, each message of the signalling gets lost of which this says so. Nothing else
    /// about the weather changes.
    pub fn lose(&mut self, which: impl FnMut(Way, &Message) -> bool + 'static) {
        self.loses = Some(Box::new(which));
    }

    pub fn phone(&self, phone: impl Into<Who>) -> &Phone {
        match phone.into() {
            Who::Phone(phone) => self.phones.get(phone).expect("a phone"),
            Who::Outside(line) => &self.line(line).people,
        }
    }

    /// The last call of a phone.
    pub fn call(&self, phone: impl Into<Who>) -> Option<&Call> {
        self.phone(phone).calls.last()
    }

    pub fn state(&self, phone: impl Into<Who>) -> Option<State> {
        self.call(phone).map(|call| call.state)
    }

    /// How many packets one phone has heard of another one in its last call.
    pub fn heard(&self, listener: impl Into<Who>, speaker: impl Into<Who>) -> u32 {
        let who = self.phone(speaker).who;
        let heard = self
            .call(listener)
            .and_then(|call| call.ear.heard.get(&who));
        heard.map_or(0, |heard| heard.packets)
    }

    /// How many packets it has heard from the engine itself in its last call.
    pub fn heard_recording(&self, listener: impl Into<Who>) -> u32 {
        let call = self.call(listener);
        let heard = call.and_then(|call| call.ear.recording.as_ref());
        heard.map_or(0, |heard| heard.packets)
    }

    /// Lets time pass.
    pub fn run(&mut self, time: Duration) {
        let end = self.now + time;
        while self.step(end) {}
    }

    /// Lets time pass until it is so. If that takes longer than `limit`, the test fails, except in
    /// a storm: that can take every copy of a message. Then this returns `false`.
    pub fn wait(
        &mut self,
        what: impl Display,
        limit: Duration,
        is_so: impl Fn(&Self) -> bool,
    ) -> bool {
        let end = self.now + limit;
        while !is_so(self) {
            if !self.step(end) {
                let is_storm = self.network.weather() == Weather::Storm;
                assert!(
                    is_storm,
                    "waited {limit:?} for {what}, until {:?}",
                    self.now
                );
                return false;
            }
        }
        true
    }

    /// Everyone has hung up. Fails if something is left of a call, or if anyone complains.
    pub fn close(mut self) {
        self.run(match self.network.weather() {
            Weather::Storm => EVERYTHING_IS_OVER_AFTER_RINGING,
            Weather::EveryThird if !self.lines.is_empty() => EVERYTHING_IS_OVER_AFTER_RINGING,
            _ => EVERYTHING_IS_OVER,
        });
        self.look_for_leftovers();
        let mut wrong = self.wrong();
        wrong.extend(self.referee.left());
        for phone in self.all_phones().filter(|phone| !phone.is_idle()) {
            wrong.push(format!("{} is still busy", phone.user));
        }
        assert!(
            wrong.is_empty(),
            "{} faults:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }

    /// The referee knows only what the parts say. This is what they have, as far as it shows from
    /// outside.
    fn look_for_leftovers(&mut self) {
        for lane in [Lane::Ordinary, Lane::Emergency] {
            let counts = [
                ("calls", self.exchange.legs(lane)),
                ("sip", self.sip.legs(lane)),
            ];
            for (who, count) in counts.into_iter().filter(|(_, count)| *count > 0) {
                self.astray.push(format!("{who} still count {count} legs"));
            }
        }
        let unended = self.mailbox.unended();
        if unended > 0 {
            self.astray.push(format!("{unended} messages have no end"));
        }
        // Each leg with sound has a report to send some time.
        let [_, _, sound] = self.parts_due();
        if let Some(at) = sound {
            self.astray.push(format!("sound still waits for {at:?}"));
        }
        let mut out = sound::Out::default();
        for n in 0..self.sound_ports.len() as u64 {
            let order = SoundOrder::Open {
                leg: LegId {
                    maker: Maker::Exchange,
                    lane: Lane::Ordinary,
                    n: u64::MAX - n,
                },
                kind: SoundKind::Desk {
                    signed_in_from: OFFICE.into(),
                },
                wait: false,
            };
            let now = self.moment();
            work_of(Part::Sound, || self.sound.order(now, order, &mut out));
        }
        if !out.events.is_empty() {
            let count = out.events.len();
            self.astray
                .push(format!("{count} ports are not free again"));
        }
    }

    /// Those of the office, and whoever is outside.
    fn all_phones(&self) -> impl Iterator<Item = &Phone> {
        let outside = self.lines.iter().map(|line| &line.people);
        self.phones.iter().chain(outside)
    }

    /// Everything that anyone has complained about so far.
    pub fn wrong(&self) -> Vec<String> {
        let phones = self.all_phones().flat_map(|phone| &phone.complaints);
        let lines = self.lines.iter().flat_map(|line| &line.complaints);
        let phones = phones.chain(lines);
        let jumps = self.all_phones().flat_map(|phone| &phone.jumps);
        let jumps = jumps.filter(|_| !self.offers_may_cross);
        let unheard = self.all_phones().flat_map(|phone| &phone.unheard);
        let is_too_late = |which: &String| matches!(self.waits.get(which), Some(Some(_)));
        let unheard =
            unheard.filter(|(which, _)| !self.lost.contains(which) && !is_too_late(which));
        // No test here asks for that, and to a phone it can look like an ordinary refusal.
        let caught = match self.exchange.caught() {
            0 => None,
            caught => Some(format!("calls caught {caught} faults of its own")),
        };
        let all = phones.chain(&self.referee.fouls).chain(&self.astray);
        let all = all.chain(&self.mailbox.complaints);
        let all = all.chain(&caught);
        let all = all.chain(jumps).chain(unheard.map(|(_, what)| what));
        all.cloned().collect()
    }

    /// Nothing is left open, although not everything is over yet.
    pub fn is_free(&self) -> bool {
        self.referee.left().is_empty()
    }

    pub fn open_now(&self) -> Open {
        let [legs, with_sound, rounds] = self.referee.open();
        let counted = [Lane::Ordinary, Lane::Emergency].map(|lane| self.exchange.legs(lane));
        Open {
            legs: [counted.iter().sum(), legs],
            with_sound,
            rounds,
        }
    }

    // --- What happens ---

    /// When signalling, calls and sound want to be woken.
    fn parts_due(&self) -> [Option<Duration>; 3] {
        let parts = [
            self.sip.next_due(),
            self.exchange.next_due(),
            self.sound.next_due(),
        ];
        parts.map(|due| Some(self.started + due?))
    }

    /// The next thing that happens before `end`.
    fn step(&mut self, end: Duration) -> bool {
        let next = self.due.first_key_value().map(|((at, _), _)| *at);
        let [sip, calls, sound] = self.parts_due();
        let parts = [next, sip, calls, sound];
        let phones = self.phones.iter().map(Phone::next_due);
        let lines = self.lines.iter().map(Line::next_due);
        let others = phones.chain(lines);
        let at = parts.into_iter().chain(others).flatten().min();
        let Some(at) = at.filter(|at| *at <= end) else {
            self.now = end;
            self.referee.now = end;
            self.referee.look();
            return false;
        };
        if at > self.now {
            (self.now, self.steps_now) = (at, 0);
            self.referee.now = at;
        }
        self.steps_now += 1;
        assert!(
            self.steps_now < STEPS_AT_ONCE,
            "goes round in circles: sip wants to be woken at {sip:?}, calls at {calls:?}, sound at \
             {sound:?}"
        );
        let is_due = |at: Option<Duration>| at.is_some_and(|at| at <= self.now);
        if is_due(next) {
            if let Some((_, event)) = self.due.pop_first() {
                self.happens(event);
            }
        } else if is_due(sip) {
            self.with_sip(|sip, now, out| sip.due(now, out));
        } else if is_due(calls) {
            self.with_calls(Input::Due);
        } else if is_due(sound) {
            self.with_sound(|sound, now, out| sound.due(now, out));
        } else {
            let mut phones = self.phones.iter();
            let mut lines = self.lines.iter();
            if let Some(phone) = phones.position(|it| is_due(it.next_due())) {
                self.do_with(phone, Phone::due);
            } else if let Some(line) = lines.position(|it| is_due(it.next_due())) {
                self.do_with_line(line, Line::due);
            }
        }
        self.referee.look();
        true
    }

    fn happens(&mut self, event: Event) {
        match event {
            Event::Arrives(packet) => self.arrives(packet),
            Event::Says(connection, bytes) => self.page_says(connection, &bytes),
            Event::Hears(connection, bytes) => self.page_hears(connection, &bytes),
            Event::Closed(connection, code) => self.is_closed(connection, code),
            Event::Ended(connection, has_left) => {
                // Whoever has ended it, the engine hears of it. Twice does no harm.
                let was_open = self.open.remove(&connection);
                if was_open || !has_left {
                    self.with_sip(|sip, now, out| sip.closed(now, connection, has_left, out));
                }
            }
            Event::ToSip(order) => {
                self.referee.sip_hears(&order);
                self.with_sip(|sip, now, out| sip.order(now, order, out));
            }
            Event::ToSound(order) => {
                self.referee.sound_hears(&order);
                self.with_sound(|sound, now, out| sound.order(now, order, out));
            }
            Event::ToCalls(input) => {
                match &input {
                    Input::Signal(event) => self.referee.calls_hear(event),
                    Input::Sound(event) => self.referee.calls_hear_sound(event),
                    _ => {}
                }
                self.with_calls(input);
            }
        }
    }

    fn arrives(&mut self, mut packet: Packet) {
        let Packet { from, to, .. } = packet;
        let port = to.port();
        if let Some(socket) = socket_of(port).filter(|_| to.ip() == OFFICE) {
            let path = Path::Udp {
                socket,
                remote: from,
            };
            if let Ok(message) = Message::read_any(&packet.bytes) {
                self.referee.engine_gets(&message);
            }
            return self.with_sip(|sip, now, out| sip.received(now, path, &packet.bytes, out));
        }
        let is_for_sound = self.sound_ports.contains(&(port & !1));
        // Where all pages send their sound, sealed.
        let is_of_page = port == APP_SOUND_PORT && self.engine.identity.is_some();
        if to.ip() == OFFICE && (is_for_sound || is_of_page) {
            return self.with_sound(|sound, now, out| {
                sound.received(now, port, from, &mut packet.bytes, out);
            });
        }
        if let Some(came_back) = self.strangers.get_mut(&to) {
            came_back.push(packet.bytes);
            return;
        }
        let is_there = |line: &Line| line.address.ip() == to.ip();
        if let Some(line) = self.lines.iter().position(is_there) {
            let it = self.line(line);
            return if port == it.address.port() {
                self.do_with_line(line, |it, now| it.received(now, from, &packet.bytes));
            } else if it.people.listens_on(port) {
                let line = Who::Outside(line);
                self.do_with(line, |it, now| it.heard(now, from, port, &packet.bytes));
            } else {
                self.lost_its_way(&packet);
            };
        }
        let is_there = |phone: &Phone| phone.address.ip() == to.ip();
        let Some(phone) = self.phones.iter().position(is_there) else {
            // A reply goes to the port that someone has named, whatever that is.
            let mut strangers = self.strangers.iter_mut();
            return match strangers.find(|(at, _)| at.ip() == to.ip()) {
                Some((_, came_back)) => came_back.push(packet.bytes),
                None => self.lost_its_way(&packet),
            };
        };
        let it = self.phone(phone);
        if port == it.address.port() {
            self.do_with(phone, |it, now| it.received(now, from, &packet.bytes));
        } else if it.listens_on(port) {
            self.do_with(phone, |it, now| it.heard(now, from, port, &packet.bytes));
        } else {
            self.lost_its_way(&packet);
        }
    }

    fn lost_its_way(&mut self, packet: &Packet) {
        let Packet { from, to, bytes } = packet;
        let start: String = String::from_utf8_lossy(bytes).chars().take(60).collect();
        self.astray.push(format!(
            "{:?}: a packet from {from} to {to}, where nobody is: {start:?}",
            self.now
        ));
    }

    // --- The parts ---

    fn moment(&self) -> Now {
        // The start of 2027 in Brisbane, so that a mistake with UTC shows.
        let start = Timestamp::from_second(1_798_725_600).expect("a time");
        Now {
            since_start: self.now - self.started,
            wall: start + self.now,
        }
    }

    fn with_sip(&mut self, work: impl FnOnce(&mut Sip, Now, &mut sip::Out)) {
        let (now, mut out) = (self.moment(), sip::Out::default());
        work_of(Part::Sip, || work(&mut self.sip, now, &mut out));
        for (path, bytes) in out.packets {
            match path {
                Path::Udp { socket, remote } => {
                    let is_there = |line: &Line| line.address == remote;
                    if socket == 0 || self.lines.iter().any(is_there) {
                        let port = port_of(socket).expect("one of our sockets");
                        self.send(SocketAddr::from((OFFICE, port)), remote, bytes);
                    } else {
                        self.to_lines.push((remote, bytes));
                    }
                }
                Path::App { connection } => self.page_gets(connection, bytes),
            }
        }
        for event in out.events {
            self.say(format_args!("sip   > calls  {event:?}"));
            self.referee.sip_says(&event);
            let lane = event.lane();
            self.pass_on(
                Queue::SipToCalls,
                lane,
                Event::ToCalls(Input::Signal(event)),
            );
        }
        for (connection, why) in out.close {
            self.closes(connection, why);
        }
    }

    fn with_calls(&mut self, input: Input) {
        let (now, mut out) = (self.moment(), Vec::new());
        if matches!(input, Input::Stop) {
            self.referee.calls_stop();
        }
        work_of(Part::Exchange, || {
            self.exchange.handle(now, input, &mut out)
        });
        for output in out {
            match output {
                Output::Signal(order) => {
                    self.say(format_args!("calls > sip    {order:?}"));
                    self.referee.calls_order(&order);
                    let lane = order.lane();
                    self.pass_on(Queue::ToSip, lane, Event::ToSip(order));
                }
                Output::Sound(order) => {
                    self.say(format_args!("calls > sound  {order:?}"));
                    self.referee.calls_order_sound(&order);
                    if let SoundOrder::TakeMessage { leg } = order {
                        self.mailbox.begins(leg);
                    }
                    self.looks_at(&order);
                    let lane = order.lane();
                    self.pass_on(Queue::ToSound, lane, Event::ToSound(order));
                }
                Output::Journal(store, entry) => {
                    self.say(format_args!("journal        {entry:?}"));
                    self.referee.written(&entry);
                    if store == Store::Emergency {
                        self.for_help.push((now.wall, entry.clone()));
                    }
                    self.journal.push((store, entry));
                }
                Output::Message(order) => {
                    self.say(format_args!("calls > keeper {order:?}"));
                    if let Some(event) = self.mailbox.order(order) {
                        self.say(format_args!("keeper > calls {event:?}"));
                        let event = Event::ToCalls(Input::Message(event));
                        self.pass_on(Queue::KeeperToCalls, Lane::Ordinary, event);
                    }
                }
                Output::Tell(event) => {
                    self.say(format_args!("calls > server {event:?}"));
                    self.told.push(event);
                }
            }
        }
    }

    fn with_sound(&mut self, work: impl FnOnce(&mut Sound, Now, &mut sound::Out)) {
        let (now, mut out) = (self.moment(), sound::Out::default());
        work_of(Part::Sound, || work(&mut self.sound, now, &mut out));
        for (port, to, bytes) in out.packets {
            let is_sealed = port == APP_SOUND_PORT && self.engine.identity.is_some();
            if !self.sound_ports.contains(&(port & !1)) && !is_sealed {
                self.astray.push(format!("sound sends from port {port}"));
            }
            // What is sealed looks like nothing at all from outside, see `plays_to`.
            if !is_sealed && port.is_multiple_of(2) && talk::is_played(&bytes) {
                let mut phones = self.phones.iter_mut();
                if let Some(phone) = phones.find(|phone| phone.address.ip() == to.ip()) {
                    phone.is_played_to(port);
                }
            }
            self.send(SocketAddr::from((OFFICE, port)), to, bytes);
        }
        for recorded in &out.recorded {
            self.mailbox.hears(recorded);
        }
        for event in out.events {
            self.say(format_args!("sound > calls  {event:?}"));
            self.referee.sound_says(&event);
            let lane = event.lane();
            self.pass_on(
                Queue::SoundToCalls,
                lane,
                Event::ToCalls(Input::Sound(event)),
            );
        }
    }

    /// In the engine, the parts run in threads of their own. So this takes up to 3 ms, and what
    /// they say can cross. Each queue keeps its order, and there are two of each.
    fn pass_on(&mut self, queue: Queue, lane: Lane, event: Event) {
        let wait = Duration::from_micros(self.network.below(3000));
        let last = self
            .queues
            .entry((queue, lane == Lane::Emergency))
            .or_default();
        *last = (*last).max(self.now + wait);
        let at = *last;
        self.at(at, event);
    }

    // --- The network ---

    fn do_with_line(&mut self, line: LineId, work: impl FnOnce(&mut Line, Duration)) {
        let now = self.now;
        work(self.lines.get_mut(line).expect("a line"), now);
        self.send_from_line(line);
    }

    /// What the provider says by itself, and then what people say there.
    fn send_from_line(&mut self, line: LineId) {
        let Some(it) = self.lines.get_mut(line) else {
            return;
        };
        let host = it.address.ip();
        let mut out = std::mem::take(&mut it.out);
        out.append(&mut it.people.out);
        for (port, to, bytes) in out {
            self.send(SocketAddr::new(host, port), to, bytes);
        }
    }

    /// The router in front of the engine. Everybody outside sees and uses the public address, and
    /// nothing else of the way changes.
    fn through_router(&self, mut from: SocketAddr, mut to: SocketAddr) -> (SocketAddr, SocketAddr) {
        let local: Net = LOCAL.parse().expect("a network");
        let Some(public) = self.engine.sip.public else {
            return (from, to);
        };
        if from.ip() == OFFICE && !local.contains(to.ip()) {
            from.set_ip(public);
        }
        if to.ip() == public && !local.contains(from.ip()) {
            to.set_ip(OFFICE.into());
        }
        (from, to)
    }

    fn send_from(&mut self, phone: PhoneId) {
        let Some(it) = self.phones.get_mut(phone) else {
            return;
        };
        let host = it.address.ip();
        let page = it.page.as_mut();
        let said = page.map(|page| (page.connection, std::mem::take(&mut page.says)));
        for (port, to, bytes) in std::mem::take(&mut it.out) {
            self.send(SocketAddr::new(host, port), to, bytes);
        }
        let Some((connection, said)) = said else {
            return;
        };
        for bytes in said {
            let message = Message::read_any(&bytes);
            let what = message.map_or_else(|e| e, |m| m.summary());
            let Some(connection) = connection else {
                self.say(format_args!("page {phone} has no connection for  {what}"));
                self.is_never_heard(&bytes);
                continue;
            };
            self.say(format_args!("connection {connection} > .2  {what}"));
            let at = self.in_order(connection, true);
            self.at(at, Event::Says(connection, bytes));
        }
    }

    fn send(&mut self, from: SocketAddr, to: SocketAddr, bytes: Vec<u8>) {
        let is_from_us = from.ip() == OFFICE;
        let (from, to) = self.through_router(from, to);
        let is_for_us = to.ip() == OFFICE;
        let ours = [(is_from_us, from), (is_for_us, to)];
        let mut ours = ours.into_iter().filter(|(is_ours, _)| *is_ours);
        let is_signal = ours.any(|(_, at)| socket_of(at.port()).is_some());
        let packet = Packet { from, to, bytes };
        if to == SocketAddr::from((OFFICE, SIP_PORT)) {
            self.sent.push(packet.bytes.clone());
        }
        let mut arrivals = self.network.carry(&packet);
        let is_chosen = self.is_lost(&packet);
        if is_chosen {
            arrivals.clear();
        }
        let fate = match arrivals.len() {
            0 => " (lost)",
            1 => "",
            _ => " (twice)",
        };
        // A phone may send from any port. A provider gets empty packets as well, see `keeps_open`.
        if is_signal && packet.bytes != b"\r\n\r\n" {
            let message = Message::read_any(&packet.bytes);
            let is_storm = self.network.weather() == Weather::Storm;
            if arrivals.is_empty() && (is_chosen || is_storm) {
                self.lost
                    .extend(message.iter().filter_map(Message::handshake));
            }
            if let Ok(message) = &message {
                self.look_for_replies(message, is_from_us, arrivals.iter().min());
                if is_from_us {
                    self.referee.engine_sends(message);
                }
            }
            let what = message.map_or_else(|e| e, |m| m.summary());
            self.say(format_args!(
                "{} > {}  {what}{fate}",
                place(from),
                place(to)
            ));
        } else if let Some(what) = before_sealed_sound(&packet.bytes) {
            // Sound itself would fill everything. This is little, and without it nobody sees why
            // a call has no sound.
            let bytes = packet.bytes.len();
            self.say(format_args!(
                "{} > {}  {what}, {bytes} bytes{fate}",
                place(from),
                place(to)
            ));
        }
        for delay in arrivals {
            self.at(self.now + delay, Event::Arrives(packet.clone()));
        }
    }

    /// See `waits`.
    fn look_for_replies(&mut self, message: &Message, is_from_us: bool, delay: Option<&Duration>) {
        let Some(which) = message.handshake().filter(|_| message.method() == "INVITE") else {
            return;
        };
        let is_reply = matches!(message.start, Start::Reply { .. });
        if is_from_us && !is_reply {
            self.waits.entry(which).or_insert(Some(self.now + GIVE_UP));
        } else if !is_from_us
            && is_reply
            && let Some(delay) = delay
            && let Some(until) = self.waits.get_mut(&which)
        {
            *until = until.filter(|until| self.now + *delay >= *until);
        }
    }

    fn is_lost(&mut self, packet: &Packet) -> bool {
        let Some(loses) = &mut self.loses else {
            return false;
        };
        let phone = |at: SocketAddr| {
            let mut phones = self.phones.iter();
            phones.position(|phone| phone.address.ip() == at.ip())
        };
        let line = |at: SocketAddr| self.lines.iter().position(|line| line.address == at);
        let way = match (phone(packet.from), phone(packet.to)) {
            (Some(phone), _) => Way::From(phone),
            (_, Some(phone)) => Way::To(phone),
            _ => match (line(packet.from), line(packet.to)) {
                (Some(line), _) => Way::FromLine(line),
                (_, Some(line)) => Way::ToLine(line),
                _ => return false,
            },
        };
        Message::read_any(&packet.bytes).is_ok_and(|message| loses(way, &message))
    }

    fn at(&mut self, at: Duration, event: Event) {
        self.events += 1;
        self.due.insert((at, self.events), event);
    }

    fn say(&mut self, what: impl Display) {
        self.trace
            .push(format!("{:>10.4} {what}", self.now.as_secs_f64()));
    }
}

thread_local! {
    /// What happened in the office that this thread has closed last.
    static LAST: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// What happened in the office that this thread has closed last. For a test that did not go well
/// and has not ended with a panic, which would have said it.
pub fn last_story() -> String {
    LAST.with_borrow(|trace| trace.join("\n"))
}

impl Drop for Office {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("\nWhat happened:\n{}\n", self.trace.join("\n"));
            for wrong in self.wrong() {
                eprintln!("{wrong}");
            }
        }
        let trace = std::mem::take(&mut self.trace);
        // At the very end of a thread there is no place for it any more.
        let _ = LAST.try_with(|last| last.replace(trace));
    }
}

/// `.2` for the office, `.101` for the first phone, `.2:5062` for the first line.
fn place(address: SocketAddr) -> String {
    let text = address.ip().to_string();
    let last = text.rsplit('.').next().unwrap_or_default();
    match address.port() {
        SIP_PORT => format!(".{last}"),
        port => format!(".{last}:{port}"),
    }
}

/// What a packet is about that comes before sealed sound and beside it (RFC 7983), if it is one.
fn before_sealed_sound(bytes: &[u8]) -> Option<&'static str> {
    match bytes.first()? {
        0..=3 => Some("about the way"),
        20..=63 => Some("about the keys"),
        _ => None,
    }
}

/// Socket 0 is for phones, and each line has one behind it. See `sip::Path`.
fn socket_of(port: u16) -> Option<u16> {
    let mut ports = std::iter::once(SIP_PORT).chain(TRUNK_PORTS).zip(0..);
    ports.find_map(|(known, socket)| (known == port).then_some(socket))
}

fn port_of(socket: u16) -> Option<u16> {
    let mut ports = std::iter::once(SIP_PORT).chain(TRUNK_PORTS);
    ports.nth(socket.into())
}
