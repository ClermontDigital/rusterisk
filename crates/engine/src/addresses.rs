//! Which addresses this machine has. No line can be at one of them, whatever it says.
//!
//! The settings name two at most. A machine can have more, such as one in a VPN or those of Docker,
//! and they come and go while the engine runs.

use std::{
    collections::BTreeSet,
    fs::File,
    io::{self, Read as _},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::Path,
    time::Duration,
};

use tokio::sync::watch;
use tracing::warn;

use crate::world::Clock;

const BETWEEN_LOOKS: Duration = Duration::from_secs(60);
/// Far more than an office has. The kernel names all routes in the same file.
const LONGEST: u64 = 1024 * 1024;

pub type Addresses = BTreeSet<IpAddr>;
/// Asks the system for all of them.
pub type Ask = fn() -> io::Result<Addresses>;

/// Asks at the start and then once in a while, so that nobody who must not wait has to.
pub struct Lookout {
    /// `here`, except in tests.
    ask: Ask,
    clock: Clock,
    next: Duration,
    found: watch::Sender<Addresses>,
}

impl Lookout {
    /// If the system does not say it, those of the settings count alone.
    pub fn begin(ask: Ask, clock: Clock) -> Self {
        let found = ask().unwrap_or_else(|error| {
            warn!(
                %error,
                "the engine cannot read which addresses this machine has, so for lines only those \
                 of its settings count as its own"
            );
            Addresses::new()
        });
        Self {
            ask,
            clock,
            next: clock.now().since_start + BETWEEN_LOOKS,
            found: watch::Sender::new(found),
        }
    }

    /// Has something new at once, and then whenever there is another address or one less.
    pub fn news(&self) -> watch::Receiver<Addresses> {
        let mut news = self.found.subscribe();
        news.mark_changed();
        news
    }

    /// As if the last look were a minute ago.
    #[cfg(test)]
    pub fn due(mut self) -> Self {
        self.next = Duration::ZERO;
        self
    }

    pub fn look(&mut self) {
        let now = self.clock.now().since_start;
        if now < self.next {
            return;
        }
        self.next = now + BETWEEN_LOOKS;
        // Those from before are more likely to be right than none.
        let Ok(found) = (self.ask)() else {
            return;
        };
        self.found.send_if_modified(|known| {
            let is_new = *known != found;
            *known = found;
            is_new
        });
    }
}

/// Those of the machine that the engine runs on. None where the system does not say it like Linux.
pub fn here() -> io::Result<Addresses> {
    if cfg!(target_os = "linux") {
        named_in(Path::new("/proc/net"))
    } else {
        Ok(Addresses::new())
    }
}

fn named_in(folder: &Path) -> io::Result<Addresses> {
    let mut found: Addresses = ipv4(&read(&folder.join("fib_trie"))?).collect();
    if found.is_empty() {
        // Each machine has one that leads to itself.
        return Err(io::Error::other("the kernel names no address"));
    }
    match read(&folder.join("if_inet6")) {
        Ok(text) => found.extend(ipv6(&text)),
        // A kernel without IPv6 has no such file.
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    Ok(found)
}

fn read(path: &Path) -> io::Result<String> {
    let mut text = String::new();
    let length = File::open(path)?
        .take(LONGEST + 1)
        .read_to_string(&mut text)?;
    // Half of it could lack the one that counts.
    if length as u64 > LONGEST {
        return Err(io::Error::other("the kernel names too many routes"));
    }
    Ok(text)
}

/// The kernel writes each address in a line of its own, and below it what is there. Networks are
/// there too, and other machines that have a route of their own.
fn ipv4(text: &str) -> impl Iterator<Item = IpAddr> {
    let mut address = None;
    text.lines().filter_map(move |line| {
        let line = line.trim_start();
        if let Some(leaf) = line.strip_prefix("|-- ") {
            address = leaf.trim_end().parse::<Ipv4Addr>().ok();
            return None;
        }
        let mut words = line.split_whitespace();
        let is_ours = words.next() == Some("/32") && words.any(|word| word == "LOCAL");
        address.filter(|_| is_ours).map(IpAddr::V4)
    })
}

/// One line for each address, which comes first and without colons.
fn ipv6(text: &str) -> impl Iterator<Item = IpAddr> {
    text.lines().filter_map(|line| {
        let digits = line.split_whitespace().next()?;
        let is_whole = digits.len() == 32 && digits.bytes().all(|byte| byte.is_ascii_hexdigit());
        let number = u128::from_str_radix(digits, 16).ok()?;
        is_whole.then(|| Ipv6Addr::from_bits(number).into())
    })
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, fs};

    use tempfile::TempDir;

    use super::*;

    /// A machine in an office with a VPN, Docker, and another machine that has its own route.
    const ROUTES: &str = "\
Main:
  +-- 0.0.0.0/0 3 0 5
     |-- 0.0.0.0
        /0 universe UNICAST
     +-- 10.50.0.0/24 2 0 2
        +-- 10.50.0.0/29 2 0 2
           |-- 10.50.0.0
              /24 link UNICAST
           |-- 10.50.0.2
              /32 host LOCAL
           |-- 10.50.0.7
              /32 universe UNICAST
        |-- 10.50.0.255
           /32 link BROADCAST
     +-- 127.0.0.0/8 2 0 2
        +-- 127.0.0.0/31 1 0 0
           |-- 127.0.0.0
              /8 host LOCAL
           |-- 127.0.0.1
              /32 host LOCAL
        |-- 127.255.255.255
           /32 link BROADCAST
     +-- 172.17.0.0/16 2 0 2
        +-- 172.17.0.0/31 1 0 0
           |-- 172.17.0.0
              /16 link UNICAST
           |-- 172.17.0.1
              /32 host LOCAL
        |-- 172.17.255.255
           /32 link BROADCAST
     +-- 192.168.1.0/24 2 0 2
        |-- 192.168.1.0
           /24 link UNICAST
        |-- 192.168.1.2
           /32 link UNICAST
           /32 host LOCAL tos=16
        |-- 192.168.1.255
           /32 link BROADCAST
Local:
  +-- 0.0.0.0/0 3 0 5
     |-- 192.168.1.2
        /32 host LOCAL
";
    const IPV4: [&str; 4] = ["10.50.0.2", "127.0.0.1", "172.17.0.1", "192.168.1.2"];

    const INTERFACES: &str = "\
00000000000000000000000000000001 01 80 10 80       lo
20010db8000000000000000000000002 02 40 00 00     ens4
fe80000000000000400a0afffe800002 02 40 20 80     ens4
";
    const IPV6: [&str; 3] = ["::1", "2001:db8::2", "fe80::400a:aff:fe80:2"];

    fn all(addresses: &[&str]) -> Addresses {
        let addresses = addresses.iter();
        addresses.map(|address| address.parse().unwrap()).collect()
    }

    #[test]
    fn finds_all_of_this_machine_and_nobody_else() {
        assert_eq!(ipv4(ROUTES).collect::<Addresses>(), all(&IPV4));
        assert_eq!(ipv6(INTERFACES).collect::<Addresses>(), all(&IPV6));
    }

    #[test]
    fn what_makes_no_sense_is_left_out() {
        for text in [
            "",
            "/32 host LOCAL",
            "|-- 10.0.0.1",
            "|-- 10.0.0.1\n/32 link UNICAST",
            "|-- 10.0.0.1\n/3 host LOCAL",
            "|-- 10.0.0.1\n/32 host LOCALLY",
            "|-- 10.0.0\n/32 host LOCAL",
            // It is not known whose this is, and not the one before.
            "|-- 10.0.0.1\n|-- x\n/32 host LOCAL",
        ] {
            assert_eq!(ipv4(text).next(), None, "{text}");
        }
        for text in [
            "",
            "\n\n",
            "::1 01 80 10 80 lo",
            "0000000000000000000000000000001 01 80 10 80 lo",
            "000000000000000000000000000000001 01 80 10 80 lo",
            "+0000000000000000000000000000001 01 80 10 80 lo",
            "0000000000000000000000000000000g 01 80 10 80 lo",
        ] {
            assert_eq!(ipv6(text).next(), None, "{text}");
        }
    }

    #[test]
    fn half_an_answer_is_none() {
        let folder = TempDir::new().unwrap();
        let write = |name, text: &str| fs::write(folder.path().join(name), text).unwrap();
        let named = || named_in(folder.path());
        assert!(named().is_err());
        write("fib_trie", ROUTES);
        assert_eq!(named().unwrap(), all(&IPV4));
        write("if_inet6", INTERFACES);
        let both = [&IPV4[..], &IPV6].concat();
        assert_eq!(named().unwrap(), all(&both));
        // It is there and cannot be read.
        fs::remove_file(folder.path().join("if_inet6")).unwrap();
        fs::create_dir(folder.path().join("if_inet6")).unwrap();
        assert!(named().is_err());
        fs::remove_dir(folder.path().join("if_inet6")).unwrap();

        let longest = usize::try_from(LONGEST).unwrap();
        let with_length = |length: usize| ROUTES.to_owned() + &" ".repeat(length - ROUTES.len());
        write("fib_trie", &with_length(longest));
        assert_eq!(named().unwrap(), all(&IPV4));
        write("fib_trie", &with_length(longest + 1));
        assert!(named().is_err());
        write("fib_trie", "Main:\nLocal:\n");
        assert!(named().is_err());
    }

    thread_local! {
        static ANSWER: Cell<Option<&'static [&'static str]>> = const { Cell::new(None) };
        static ASKED: Cell<usize> = const { Cell::new(0) };
    }

    fn answer() -> io::Result<Addresses> {
        ASKED.set(ASKED.get() + 1);
        let answer = ANSWER.get().map(all);
        answer.ok_or_else(|| io::Error::other("on purpose"))
    }

    #[test]
    fn asks_once_a_minute_and_says_only_what_is_new() {
        ANSWER.set(Some(&["10.0.0.1"]));
        let mut lookout = Lookout::begin(answer, Clock::start());
        let mut news = lookout.news();
        let mut look = |lookout: &mut Lookout| {
            lookout.look();
            let is_new = news.has_changed().unwrap();
            is_new.then(|| news.borrow_and_update().clone())
        };
        ANSWER.set(Some(&["10.0.0.2"]));
        // The minute is not over.
        assert_eq!(look(&mut lookout), Some(all(&["10.0.0.1"])));
        assert_eq!((look(&mut lookout), ASKED.get()), (None, 1));
        for (n, (answer, expected)) in [
            (Some(&["10.0.0.2"][..]), Some(&["10.0.0.2"][..])),
            (Some(&["10.0.0.2"]), None),
            // The one from before still counts.
            (None, None),
            (
                Some(&["10.0.0.2", "10.0.0.3"]),
                Some(&["10.0.0.2", "10.0.0.3"]),
            ),
            (Some(&["10.0.0.3"]), Some(&["10.0.0.3"])),
        ]
        .into_iter()
        .enumerate()
        {
            ANSWER.set(answer);
            // A minute later.
            lookout.next = Duration::ZERO;
            assert_eq!(look(&mut lookout), expected.map(all), "{n}");
            assert_eq!((look(&mut lookout), ASKED.get()), (None, n + 2));
        }
        assert!(lookout.next > Duration::from_secs(59));
    }

    #[test]
    fn a_machine_that_says_nothing_at_the_start_can_say_it_later() {
        ANSWER.set(None);
        let mut lookout = Lookout::begin(answer, Clock::start());
        let mut news = lookout.news();
        assert_eq!(*news.borrow_and_update(), Addresses::new());
        ANSWER.set(Some(&["10.0.0.1"]));
        lookout.next = Duration::ZERO;
        lookout.look();
        assert_eq!(*news.borrow_and_update(), all(&["10.0.0.1"]));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn the_machine_of_this_test_has_the_address_that_it_uses() {
        let here = here().unwrap();
        assert!(here.contains(&IpAddr::V4(Ipv4Addr::LOCALHOST)));
        if let Ok(address) = crate::settings::default_address() {
            assert!(here.contains(&address.into()), "{here:?}");
        }
    }
}
