//! Keeps finding out where the servers of lines are that the site gives by name.
//!
//! A provider can move its server, and says so only in the name. So each name is looked up when it
//! is new and then once a minute. That is done beside the main thread, and no call waits for it:
//! the network goes by what it has heard last, and only a good answer reaches it.

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    mem,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::Duration,
};

use link::Site;
use sip::LineAt;
use tokio::{
    sync::{mpsc, watch},
    task::JoinSet,
    time::{self, Instant},
};
use tracing::{info, warn};
use types::{Net, TrunkId};

use crate::{
    addresses::Addresses,
    names::{NameServers, NotFound, Own},
};

const EVERY: Duration = Duration::from_secs(60);

/// A line whose server the site gives by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub line: TrunkId,
    pub server: Box<str>,
    pub port: Option<u16>,
}

pub fn named_in(site: &Site) -> Vec<Named> {
    let lines = site.trunks.iter();
    let named = lines.filter(|line| line.server.parse::<Ipv4Addr>().is_err());
    named
        .map(|line| Named {
            line: line.id,
            server: line.server.clone(),
            port: line.port,
        })
        .collect()
}

/// What no name may lead to.
#[derive(Debug, Clone)]
pub struct Ours {
    /// Those of the settings.
    pub addresses: Vec<IpAddr>,
    /// All that the machine has.
    pub machine: watch::Receiver<Addresses>,
    /// Where phones are.
    pub networks: Vec<Net>,
}

/// `NameServers`, or what stands in for them in tests.
pub trait Asks: Clone + Send + Sync + 'static {
    fn ask(
        &self,
        server: &str,
        port: Option<u16>,
        own: Own<'_>,
    ) -> impl Future<Output = Result<Vec<SocketAddr>, NotFound>> + Send;
}

impl Asks for NameServers {
    async fn ask(
        &self,
        server: &str,
        port: Option<u16>,
        own: Own<'_>,
    ) -> Result<Vec<SocketAddr>, NotFound> {
        self.look_up(server, port, own).await
    }
}

/// Two lines can have the same server. Then it is asked for once.
type Name = (Box<str>, Option<u16>);

struct Asked {
    lines: Vec<TrunkId>,
    next: Instant,
    fails: bool,
}

pub struct Lookups<A> {
    pub asks: A,
    pub ours: Ours,
    pub names: watch::Receiver<Vec<Named>>,
    pub found: mpsc::Sender<LineAt>,
    /// `Lookups::new` says once a minute.
    every: Duration,
}

impl<A: Asks> Lookups<A> {
    pub fn new(
        asks: A,
        ours: Ours,
        names: watch::Receiver<Vec<Named>>,
        found: mpsc::Sender<LineAt>,
    ) -> Self {
        Self {
            asks,
            ours,
            names,
            found,
            every: EVERY,
        }
    }

    /// Ends when the network has ended.
    pub async fn run(mut self) {
        let mut known = BTreeMap::new();
        self.take_over(&mut known);
        let mut going = JoinSet::new();
        loop {
            let now = Instant::now();
            for ((server, port), asked) in &mut known {
                if asked.next <= now {
                    asked.next = now + self.every;
                    going.spawn(self.ask(server.clone(), *port));
                }
            }
            let next = known.values().map(|asked: &Asked| asked.next).min();
            tokio::select! {
                changed = self.names.changed() => match changed {
                    Ok(()) => self.take_over(&mut known),
                    Err(_) => return,
                },
                // If it broke, the next one comes in a minute.
                Some(done) = going.join_next() => {
                    if let Ok((name, found)) = done
                        && let Some(asked) = known.get_mut(&name)
                    {
                        self.tell(&name, asked, found);
                    }
                }
                () = time::sleep_until(next.unwrap_or(now)), if next.is_some() => {}
            }
        }
    }

    /// What was known of a name stays.
    fn take_over(&mut self, known: &mut BTreeMap<Name, Asked>) {
        let mut before = mem::take(known);
        for Named { line, server, port } in self.names.borrow_and_update().iter() {
            // No name goes by whether its letters are small.
            let name = (server.to_ascii_lowercase().into(), *port);
            let asked = known.entry(name).or_insert_with_key(|name| Asked {
                lines: Vec::new(),
                ..before.remove(name).unwrap_or(Asked {
                    lines: Vec::new(),
                    next: Instant::now(),
                    fails: false,
                })
            });
            asked.lines.push(*line);
        }
    }

    /// It has its time, so that no two of the same name go on side by side.
    fn ask(
        &self,
        server: Box<str>,
        port: Option<u16>,
    ) -> impl Future<Output = (Name, Result<Vec<SocketAddr>, NotFound>)> + Send + use<A> {
        let (asks, ours, most) = (self.asks.clone(), self.ours.clone(), self.every);
        async move {
            let machine = ours.machine.borrow().iter().copied().collect::<Vec<_>>();
            let addresses = [&ours.addresses[..], &machine].concat();
            let own = Own {
                addresses: &addresses,
                networks: &ours.networks,
            };
            let found = time::timeout(most, asks.ask(&server, port, own)).await;
            ((server, port), found.unwrap_or(Err(NotFound::Silent)))
        }
    }

    fn tell(
        &self,
        (server, port): &Name,
        asked: &mut Asked,
        found: Result<Vec<SocketAddr>, NotFound>,
    ) {
        let failed_before = asked.fails;
        asked.fails = found.is_err();
        match found {
            Ok(addresses) => {
                if failed_before {
                    let lines = in_words(&asked.lines);
                    info!(%lines, "the name of the server of a phone line leads somewhere again");
                }
                for line in &asked.lines {
                    // If the network has no time for it, the next one comes in a minute.
                    let _ = self.found.try_send(LineAt {
                        line: *line,
                        server: server.clone(),
                        port: *port,
                        addresses: addresses.clone(),
                    });
                }
            }
            Err(error) if !failed_before => {
                let lines = in_words(&asked.lines);
                warn!(
                    %lines,
                    %error,
                    "nobody says where the server of a phone line is. What was known before still \
                     counts, and the engine asks again every minute"
                );
            }
            Err(_) => {}
        }
    }
}

fn in_words(lines: &[TrunkId]) -> String {
    let mut words = String::new();
    for line in lines {
        let comma = if words.is_empty() { "" } else { ", " };
        let _ = write!(words, "{comma}{line}");
    }
    words
}

#[cfg(test)]
mod tests {
    use std::{
        future::pending,
        sync::{Arc, Mutex},
    };

    use super::*;
    use crate::test_support::{HERE, LONG, log_of, site};

    /// What a name leads to.
    #[derive(Debug, Clone)]
    enum Answer {
        To([u8; 4]),
        /// Nobody replies, and it says so.
        Silence,
        /// It never even says that.
        Never,
    }

    #[derive(Clone, Default)]
    struct StandIn {
        answers: Arc<Mutex<BTreeMap<&'static str, Answer>>>,
        /// Each question, with what may not be the answer.
        asked: Arc<Mutex<Vec<Question>>>,
    }

    type Question = (String, Option<u16>, Vec<IpAddr>, Vec<Net>);

    impl Asks for StandIn {
        async fn ask(
            &self,
            server: &str,
            port: Option<u16>,
            own: Own<'_>,
        ) -> Result<Vec<SocketAddr>, NotFound> {
            let question = (
                server.into(),
                port,
                own.addresses.into(),
                own.networks.into(),
            );
            self.asked.lock().unwrap().push(question);
            let answer = self.answers.lock().unwrap().get(server).cloned();
            match answer.unwrap() {
                Answer::To(address) => Ok(vec![(address, port.unwrap_or(5060)).into()]),
                Answer::Silence => Err(NotFound::Silent),
                Answer::Never => pending().await,
            }
        }
    }

    impl StandIn {
        fn leads(&self, server: &'static str, answer: Answer) {
            self.answers.lock().unwrap().insert(server, answer);
        }

        /// The names that were asked for since the last time.
        fn asked(&self) -> Vec<(String, Option<u16>)> {
            let asked = mem::take(&mut *self.asked.lock().unwrap());
            asked.into_iter().map(|it| (it.0, it.1)).collect()
        }
    }

    fn named(line: u32, server: &str, port: Option<u16>) -> Named {
        Named {
            line: TrunkId(line),
            server: server.into(),
            port,
        }
    }

    fn at(line: u32, server: &str, port: Option<u16>, address: [u8; 4]) -> LineAt {
        LineAt {
            line: TrunkId(line),
            server: server.into(),
            port,
            addresses: vec![(address, port.unwrap_or(5060)).into()],
        }
    }

    struct Bench {
        asks: StandIn,
        names: watch::Sender<Vec<Named>>,
        machine: watch::Sender<Addresses>,
        found: mpsc::Receiver<LineAt>,
    }

    /// With so much time between two questions about the same name.
    fn bench(every: Duration, names: Vec<Named>) -> (Bench, Lookups<StandIn>) {
        let asks = StandIn::default();
        let (names, wanted) = watch::channel(names);
        let (machine, addresses) = watch::channel(Addresses::from([HERE.into()]));
        let (say, found) = mpsc::channel(4);
        let ours = Ours {
            addresses: vec![[203, 0, 113, 7].into()],
            machine: addresses,
            networks: vec!["192.168.1.0/24".parse().unwrap()],
        };
        let mut lookups = Lookups::new(asks.clone(), ours, wanted, say);
        assert_eq!(lookups.every, EVERY);
        lookups.every = every;
        let bench = Bench {
            asks,
            names,
            machine,
            found,
        };
        (bench, lookups)
    }

    impl Bench {
        async fn next(&mut self) -> LineAt {
            let next = time::timeout(LONG, self.found.recv());
            next.await.unwrap().unwrap()
        }

        /// The next ones, in the order of the lines.
        async fn next_ones(&mut self, count: usize) -> Vec<LineAt> {
            let mut found = Vec::new();
            for _ in 0..count {
                found.push(self.next().await);
            }
            found.sort_by_key(|it| it.line);
            found
        }
    }

    const SHORT: Duration = Duration::from_millis(20);

    #[test]
    fn only_a_line_whose_server_has_a_name_is_looked_up() {
        let mut site = site();
        assert_eq!(named_in(&site), []);
        let mut second = site.trunks[0].clone();
        second.id = TrunkId(2);
        second.server = "sip.example".into();
        second.port = Some(5070);
        site.trunks.push(second);
        assert_eq!(named_in(&site), [named(2, "sip.example", Some(5070))]);
    }

    #[tokio::test]
    async fn two_lines_with_the_same_server_make_one_question() {
        let names = vec![
            named(1, "sip.example", None),
            named(2, "SIP.Example", None),
            named(3, "sip.example", Some(5070)),
        ];
        let (mut bench, lookups) = bench(LONG, names);
        bench
            .asks
            .leads("sip.example", Answer::To([198, 51, 100, 5]));
        let run = tokio::spawn(lookups.run());
        let expected = [
            at(1, "sip.example", None, [198, 51, 100, 5]),
            at(2, "sip.example", None, [198, 51, 100, 5]),
            at(3, "sip.example", Some(5070), [198, 51, 100, 5]),
        ];
        assert_eq!(bench.next_ones(3).await, expected);
        let asked = bench.asks.asked();
        let name = |port| (String::from("sip.example"), port);
        assert_eq!(asked, [name(None), name(Some(5070))]);
        // It ends with the network.
        drop(bench.names);
        time::timeout(LONG, run).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn no_name_may_lead_to_what_is_ours_now() {
        let (mut bench, lookups) = bench(SHORT, vec![named(1, "sip.example", None)]);
        bench
            .asks
            .leads("sip.example", Answer::To([198, 51, 100, 5]));
        let _run = tokio::spawn(lookups.run());
        bench.next().await;
        let vpn = IpAddr::from([10, 8, 0, 1]);
        bench.machine.send([HERE.into(), vpn].into()).unwrap();
        bench.asks.asked();
        bench.next_ones(3).await;
        let asked = bench.asks.asked.lock().unwrap().pop().unwrap();
        let (_, _, addresses, networks) = asked;
        assert_eq!(addresses, [[203, 0, 113, 7].into(), vpn, HERE.into()]);
        assert_eq!(networks, ["192.168.1.0/24".parse::<Net>().unwrap()]);
    }

    /// Whoever changes something else in the site does not make it ask again.
    #[tokio::test]
    async fn a_new_name_is_looked_up_at_once_and_the_others_when_it_is_their_time() {
        let (mut bench, lookups) = bench(LONG, Vec::new());
        for server in ["one.example", "two.example"] {
            bench.asks.leads(server, Answer::To([198, 51, 100, 5]));
        }
        let _run = tokio::spawn(lookups.run());
        let one = named(1, "one.example", None);
        bench.names.send(vec![one.clone()]).unwrap();
        assert_eq!(bench.next().await.line, TrunkId(1));
        let two = named(2, "two.example", None);
        bench.names.send(vec![one, two.clone()]).unwrap();
        assert_eq!(bench.next().await.line, TrunkId(2));
        let name = |name: &str| (String::from(name), None::<u16>);
        assert_eq!(bench.asks.asked(), ["one.example", "two.example"].map(name));
        // One that has left and comes back is a new one.
        bench.names.send(vec![two.clone()]).unwrap();
        time::sleep(SHORT).await;
        bench
            .names
            .send(vec![two, named(1, "one.example", None)])
            .unwrap();
        assert_eq!(bench.next().await.line, TrunkId(1));
        assert_eq!(bench.asks.asked(), [name("one.example")]);
    }

    /// Nothing reaches the network, so what it knew before still counts.
    #[tokio::test]
    async fn a_name_that_leads_nowhere_changes_nothing_and_is_asked_again() {
        let (mut bench, lookups) = bench(SHORT, vec![named(1, "sip.example", None)]);
        bench.asks.leads("sip.example", Answer::Never);
        let _run = tokio::spawn(lookups.run());
        let start = Instant::now();
        while bench.asks.asked.lock().unwrap().len() < 3 {
            assert!(start.elapsed() < LONG, "it does not ask again");
            time::sleep(Duration::from_millis(1)).await;
        }
        bench.asks.leads("sip.example", Answer::Silence);
        time::sleep(SHORT * 3).await;
        assert!(bench.found.try_recv().is_err());
        bench
            .asks
            .leads("sip.example", Answer::To([198, 51, 100, 5]));
        let expected = at(1, "sip.example", None, [198, 51, 100, 5]);
        assert_eq!(bench.next().await, expected);
    }

    /// The network does not read while it has too much to do. The names go on, and the last answer
    /// comes in the next minute.
    #[tokio::test]
    async fn nobody_waits_for_a_network_that_has_no_time() {
        let (mut bench, lookups) = bench(SHORT, vec![named(1, "sip.example", None)]);
        bench
            .asks
            .leads("sip.example", Answer::To([198, 51, 100, 5]));
        let _run = tokio::spawn(lookups.run());
        let start = Instant::now();
        while bench.asks.asked.lock().unwrap().len() < 10 {
            assert!(start.elapsed() < LONG, "it waits");
            time::sleep(Duration::from_millis(1)).await;
        }
        bench
            .asks
            .leads("sip.example", Answer::To([198, 51, 100, 6]));
        let expected = at(1, "sip.example", None, [198, 51, 100, 6]);
        while bench.next().await != expected {
            assert!(start.elapsed() < LONG, "it never comes");
        }
    }

    #[test]
    fn the_log_says_once_that_a_name_leads_nowhere_and_once_that_it_does_again() {
        let names = vec![
            named(1, "sip.example", None),
            named(2, "sip.example", None),
            named(3, "other.example", None),
        ];
        let (_bench, mut lookups) = bench(EVERY, names);
        let mut known = BTreeMap::new();
        lookups.take_over(&mut known);
        let name = ("sip.example".into(), None);
        let asked = known.get_mut(&name).unwrap();
        let address = SocketAddr::from(([198, 51, 100, 5], 5060));
        let said = log_of(|| {
            for is_there in [true, false, false, true, true] {
                let found = match is_there {
                    true => Ok(vec![address]),
                    false => Err(NotFound::Silent),
                };
                lookups.tell(&name, asked, found);
            }
        });
        let lines: Vec<_> = said.lines().collect();
        assert_eq!(lines.len(), 2, "{said}");
        assert!(lines[0].contains(" WARN ") && lines[1].contains(" INFO "));
        for line in lines {
            assert!(line.contains("lines=1, 2"), "{line}");
            // Whose server it is stays between the office and its provider.
            assert!(
                !line.contains("example") && !line.contains("198."),
                "{line}"
            );
        }
    }

    /// Otherwise the log would say it again each time when somebody changes a phone.
    #[test]
    fn with_a_new_site_a_name_that_fails_has_failed_before() {
        let names = || vec![named(1, "sip.example", None)];
        let (bench, mut lookups) = bench(EVERY, names());
        let mut known = BTreeMap::new();
        lookups.take_over(&mut known);
        let name = ("sip.example".into(), None);
        lookups.tell(&name, known.get_mut(&name).unwrap(), Err(NotFound::Silent));
        let next = known[&name].next;
        bench.names.send([names(), names()].concat()).unwrap();
        lookups.take_over(&mut known);
        let asked = &known[&name];
        assert!(asked.fails && asked.next == next);
        assert_eq!(asked.lines, [TrunkId(1); 2]);
    }
}
