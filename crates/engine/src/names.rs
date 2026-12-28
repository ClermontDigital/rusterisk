//! Finds out which addresses the name of a provider has. Nothing else in the engine asks for a name,
//! and nobody who carries a call waits for this.
//!
//! Whoever is on the way to the name server can forge an answer. So an address from here is only one
//! to try, and the networks of the line say what it may get.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, Read as _},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use ::names::{Answer, Kind, LONGEST, MOST, NoAnswer, Question, WholeName};
use socket2::SockRef;
use thiserror::Error;
use tokio::{net::UdpSocket, task::JoinSet, time::timeout};
use types::{Net, Private, Random as _, may_be_named};

use crate::{settings, world::SystemRandom};

/// Those of name servers and of phone systems, if nobody says another one.
const PORT: u16 = 53;
const SIP_PORT: u16 = 5060;
/// As many as other programs take from the file.
const MOST_SERVERS: usize = 3;
/// How often each name server is asked the same.
const ROUNDS: u32 = 2;
/// For one question, with all its repeats. A look-up has one question and then some side by side, so
/// it takes twice as long at most.
const PATIENCE: Duration = Duration::from_secs(10);
/// After so many packets that are no answer, somebody is guessing the number of the question.
const WRONG_PACKETS: usize = 20;
/// Of the file that names the servers.
const LONGEST_FILE: u64 = 64 * 1024;

/// Why there is nothing new. Whatever it is, the addresses from before still count.
#[derive(Debug, Error)]
pub enum NotFound {
    #[error("nobody on the internet can have this name")]
    NoName,
    #[error("this machine has no name server")]
    NoServer,
    #[error("no name server has replied")]
    Silent,
    #[error("{0}")]
    Said(NoAnswer),
    #[error("too many packets came that are no answer to the question")]
    Guesses,
    #[error("the name says that nobody takes calls for it over UDP")]
    NoService,
    #[error("the name has no address")]
    NoAddress,
    #[error("the name leads only to addresses that no provider can have")]
    NotAllowed,
    #[error("the system does not let the engine ask: {0}")]
    System(#[from] io::Error),
}

/// Nobody may lead us to one of these, also if a provider could have it.
#[derive(Debug, Clone, Copy)]
pub struct Own<'a> {
    pub addresses: &'a [IpAddr],
    /// Those of the phones.
    pub networks: &'a [Net],
}

/// Who is asked for names.
#[derive(Debug, Clone)]
pub struct NameServers {
    /// Read anew each time, because a machine can get other ones while the engine runs.
    file: PathBuf,
    port: u16,
    patience: Duration,
}

impl NameServers {
    /// Those that this machine is set up with. Its file with names of its own, `/etc/hosts`, does not
    /// count.
    pub fn of_this_machine() -> Self {
        Self {
            file: "/etc/resolv.conf".into(),
            port: PORT,
            patience: PATIENCE,
        }
    }

    /// Where this server takes calls, the best address first: at least one and at most `MOST`.
    /// Without a `port`, the name says that as well (RFC 3263, 4.2).
    pub async fn look_up(
        &self,
        server: &str,
        port: Option<u16>,
        own: Own<'_>,
    ) -> Result<Vec<SocketAddr>, NotFound> {
        let name = WholeName::parse(server).ok_or(NotFound::NoName)?;
        let asking = Asking {
            servers: self.read()?.into(),
            patience: self.patience,
        };
        let found = match port {
            Some(port) => asking.addresses(&name, port).await?,
            None => asking.anywhere(&name).await?,
        };
        let mut known = BTreeSet::new();
        let is_good = |address: &SocketAddr| {
            known.insert(*address)
                && may_be_named(address.ip(), own.addresses, own.networks, Private::Refused)
        };
        let good: Vec<_> = found.into_iter().filter(is_good).take(MOST).collect();
        if good.is_empty() {
            return Err(NotFound::NotAllowed);
        }
        Ok(good)
    }

    /// It can be in this machine or in its own network. None is no reason to try one that nobody has
    /// named.
    fn read(&self) -> Result<Vec<SocketAddr>, NotFound> {
        let mut text = String::new();
        let file = match File::open(&self.file) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(NotFound::NoServer);
            }
            file => file?,
        };
        file.take(LONGEST_FILE).read_to_string(&mut text)?;
        let servers = named_in(&text).map(|address| SocketAddr::new(address, self.port));
        let servers: Vec<_> = servers.take(MOST_SERVERS).collect();
        if servers.is_empty() {
            return Err(NotFound::NoServer);
        }
        Ok(servers)
    }
}

fn named_in(text: &str) -> impl Iterator<Item = IpAddr> {
    text.lines().filter_map(|line| {
        let mut words = line.split_whitespace();
        let is_server = words.next() == Some("nameserver");
        words.next().filter(|_| is_server)?.parse().ok()
    })
}

/// One look-up.
#[derive(Clone)]
struct Asking {
    servers: Arc<[SocketAddr]>,
    patience: Duration,
}

impl Asking {
    /// At the port that the name gives.
    async fn anywhere(&self, name: &WholeName) -> Result<Vec<SocketAddr>, NotFound> {
        let services = match name.for_calls() {
            Some(name) => self.ask(Kind::Service, &name).await?,
            None => Answer::Nothing,
        };
        let Answer::Services(services) = services else {
            // Only a good answer leads here, never a name server that fails: somewhere else there can
            // be another provider.
            return self.addresses(name, SIP_PORT).await;
        };
        let mut all = JoinSet::new();
        for (place, service) in services.into_iter().enumerate() {
            let asking = self.clone();
            all.spawn(async move {
                let found = asking.addresses(&service.target, service.port).await;
                (place, found)
            });
        }
        let (mut found, mut why) = (BTreeMap::new(), NotFound::NoService);
        while let Some(done) = all.join_next().await {
            match done.map_err(io::Error::other)? {
                (place, Ok(addresses)) => {
                    found.insert(place, addresses);
                }
                (_, Err(error)) => why = error,
            }
        }
        if found.is_empty() {
            return Err(why);
        }
        Ok(found.into_values().flatten().collect())
    }

    async fn addresses(&self, name: &WholeName, port: u16) -> Result<Vec<SocketAddr>, NotFound> {
        match self.ask(Kind::Address, name).await? {
            Answer::Addresses(found) => {
                let found = found.into_iter().map(|address| (address, port).into());
                Ok(found.collect())
            }
            Answer::Services(_) | Answer::Nothing => Err(NotFound::NoAddress),
        }
    }

    /// One name server after the other, and then all of them once more.
    async fn ask(&self, kind: Kind, name: &WholeName) -> Result<Answer, NotFound> {
        let tries = self.servers.iter().cycle();
        let tries = tries.take(self.servers.len() * ROUNDS as usize);
        let servers = u32::try_from(self.servers.len()).unwrap_or(u32::MAX);
        let each = self.patience / servers.max(1).saturating_mul(ROUNDS);
        let mut why = NotFound::Silent;
        // One that has said nothing at all may drop a question that tells how much room there
        // is. From the second time on, such a one is asked the plain way.
        let mut silent = vec![true; self.servers.len()];
        for (n, server) in tries.enumerate() {
            let place = n.checked_rem(self.servers.len()).unwrap_or_default();
            let was_silent = silent.get(place).copied().unwrap_or_default();
            let plainly = n >= self.servers.len() && was_silent;
            why = match timeout(each, ask_one(*server, kind, name, plainly)).await {
                Ok(Ok(answer)) => return Ok(answer),
                Ok(Err(error)) => {
                    if let Some(silent) = silent.get_mut(place) {
                        *silent = false;
                    }
                    error
                }
                Err(_) => NotFound::Silent,
            };
        }
        Err(why)
    }
}

/// With a socket and a number of its own, so that nobody who does not see the question can guess what
/// an answer has to look like. The system lets in only what comes from this server.
async fn ask_one(
    server: SocketAddr,
    kind: Kind,
    name: &WholeName,
    plainly: bool,
) -> Result<Answer, NotFound> {
    let mut number = [0; 2];
    SystemRandom::new()?.fill(&mut number);
    let question = Question::new(kind, name, number);
    let question = match question.without_room(number).filter(|_| plainly) {
        Some(plain) => plain,
        None => question,
    };
    let here: IpAddr = match server {
        SocketAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        SocketAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    let socket = settings::bind((here, 0).into())?;
    socket.set_nonblocking(true)?;
    SockRef::from(&socket).connect(&server.into())?;
    let socket = UdpSocket::from_std(socket)?;
    match ask_with(&socket, &question).await {
        Err(NotFound::Said(why)) => {
            SystemRandom::new()?.fill(&mut number);
            let again = if plainly && why == NoAnswer::CutOff {
                // It was only late, and its answer is a long one: that needs the room.
                Some(Question::new(kind, name, number))
            } else {
                // A name server from before there was a word for how much room there is.
                question.plain(&why, number)
            };
            match again {
                Some(again) => ask_with(&socket, &again).await,
                None => Err(NotFound::Said(why)),
            }
        }
        other => other,
    }
}

async fn ask_with(socket: &UdpSocket, question: &Question) -> Result<Answer, NotFound> {
    socket.send(question.bytes()).await?;
    // Room for one more, or a longer answer would look as if it was whole.
    let mut packet = [0; LONGEST + 1];
    for _ in 0..WRONG_PACKETS {
        let length = socket.recv(&mut packet).await?;
        match question.read(packet.get(..length).unwrap_or_default()) {
            Ok(answer) => return Ok(answer),
            Err(NoAnswer::NotThis) => {}
            Err(why) => return Err(NotFound::Said(why)),
        }
    }
    Err(NotFound::Guesses)
}

#[cfg(test)]
mod tests;
