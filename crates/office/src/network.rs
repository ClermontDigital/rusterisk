//! A made-up network. It loses, doubles and delays packets, always in the same way for the same
//! seed.

use std::{
    collections::{BTreeMap, VecDeque},
    net::SocketAddr,
    time::Duration,
};

use types::{Random, Repeatable};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub from: SocketAddr,
    pub to: SocketAddr,
    pub bytes: Vec<u8>,
}

/// What happens on the way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weather {
    /// Everything arrives, after 1 ms.
    Fine,
    /// On each way between two ports, every third packet is lost. Which one is the first depends
    /// on the seed. The rest arrives after 1 ms. The same packet is lost three times at most, and
    /// the next one is lost in its place. Otherwise a phone that sends three packets again and again
    /// would always lose the same one, and nobody can answer what never arrives. See `known_by` for
    /// what the same packet is.
    EveryThird,
    /// One in three is lost, one in ten comes twice, and each takes up to 40 ms, so that they
    /// overtake each other.
    Storm,
}

pub struct Network {
    weather: Weather,
    random: Repeatable,
    ways: BTreeMap<(SocketAddr, SocketAddr), Way>,
}

/// From one port to another one, while every third packet is lost.
struct Way {
    count: u64,
    /// What the last ones that were lost are known by.
    lost: VecDeque<Vec<u8>>,
}

const SHORTEST: Duration = Duration::from_millis(1);
/// So much longer a message takes on a connection when a part of it was lost on the way, and had
/// to be sent again.
const SENT_AGAIN: Duration = Duration::from_millis(200);
/// How often the same packet is lost while every third one is.
const MOST_LOSSES: usize = 3;
/// More than anyone repeats at the same time. Sound is not among them: nobody sends it again, and
/// where it shares a way with something else, as for a page, it would push out what is.
const REMEMBERED: usize = 30;

impl Network {
    pub fn new(weather: Weather, seed: u64) -> Self {
        Self {
            weather,
            random: Repeatable::new(seed),
            ways: BTreeMap::new(),
        }
    }

    pub fn weather(&self) -> Weather {
        self.weather
    }

    pub fn change(&mut self, weather: Weather) {
        self.weather = weather;
    }

    /// How long until it arrives, once for each time that it does.
    pub fn carry(&mut self, packet: &Packet) -> Vec<Duration> {
        match self.weather {
            Weather::Fine => vec![SHORTEST],
            Weather::EveryThird => {
                let first = self.below(3);
                let way = self.ways.entry((packet.from, packet.to));
                let way = way.or_insert_with(|| Way {
                    count: first,
                    lost: VecDeque::new(),
                });
                way.count += 1;
                if !way.count.is_multiple_of(3) {
                    return vec![SHORTEST];
                }
                let known_by = known_by(&packet.bytes);
                let is_same = |lost: &&Vec<u8>| **lost == known_by;
                if way.lost.iter().filter(is_same).count() == MOST_LOSSES {
                    way.count -= 1;
                    return vec![SHORTEST];
                }
                if !is_sound(&packet.bytes) {
                    way.lost.push_back(known_by);
                }
                if way.lost.len() > REMEMBERED {
                    way.lost.pop_front();
                }
                vec![]
            }
            Weather::Storm => {
                let times = match self.below(30) {
                    0..10 => 0,
                    10..13 => 2,
                    _ => 1,
                };
                let delay = |n| SHORTEST + Duration::from_micros(n);
                (0..times).map(|_| delay(self.below(39_000))).collect()
            }
        }
    }

    /// How long a message takes on a connection. That loses nothing, and whoever uses it keeps the
    /// order. What the weather takes is sent again, which nobody at either end sees.
    pub fn in_order(&mut self) -> Duration {
        let again = |is_lost: bool| if is_lost { SENT_AGAIN } else { Duration::ZERO };
        match self.weather {
            Weather::Fine => SHORTEST,
            Weather::EveryThird => SHORTEST + again(self.below(3) == 0),
            Weather::Storm => {
                let delay = Duration::from_micros(self.below(39_000));
                SHORTEST + delay + again(self.below(3) == 0)
            }
        }
    }

    pub fn below(&mut self, limit: u64) -> u64 {
        let mut bytes = [0; 8];
        self.random.fill(&mut bytes);
        u64::from_le_bytes(bytes) % limit
    }
}

/// What tells that a packet is one that was sent before. For nearly all that is every byte of it.
/// A packet about the keys of sealed sound gets a new number each time it is sent (RFC 6347,
/// 4.2.4), and what is sealed in it looks new as well. So it is known by its kind (RFC 7983) and its
/// size. Without that, somebody who sends three of them again and again loses the same one for
/// ever, which no real network does.
fn known_by(bytes: &[u8]) -> Vec<u8> {
    match bytes.first() {
        Some(kind @ 20..=63) => {
            let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
            [&[*kind][..], &size.to_be_bytes()].concat()
        }
        _ => bytes.to_vec(),
    }
}

/// Sound, sealed or not, and what is reported about it (RFC 7983).
fn is_sound(bytes: &[u8]) -> bool {
    matches!(bytes.first(), Some(128..=191))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packets() -> impl Iterator<Item = Packet> {
        (0..3000).map(|n| Packet {
            from: SocketAddr::from(([192, 168, 1, 101], 5060 + n % 2)),
            to: SocketAddr::from(([192, 168, 1, 2], 5060)),
            bytes: n.to_be_bytes().to_vec(),
        })
    }

    fn carried(weather: Weather, seed: u64) -> Vec<Vec<Duration>> {
        let mut network = Network::new(weather, seed);
        packets().map(|packet| network.carry(&packet)).collect()
    }

    #[test]
    fn the_same_seed_gives_the_same_weather() {
        for weather in [Weather::EveryThird, Weather::Storm] {
            assert_eq!(carried(weather, 1), carried(weather, 1));
            assert!((2..20).any(|seed| carried(weather, 1) != carried(weather, seed)));
        }
    }

    #[test]
    fn every_third_is_lost_on_each_way() {
        let all = carried(Weather::EveryThird, 1);
        for way in [0, 1] {
            let way: Vec<bool> = all.iter().skip(way).step_by(2).map(Vec::is_empty).collect();
            let first = way.iter().position(|is_lost| *is_lost).unwrap();
            assert!(first < 3);
            for (place, is_lost) in way.iter().enumerate() {
                assert_eq!(*is_lost, place % 3 == first, "{place}");
            }
        }
    }

    /// Someone sends three packets again and again.
    #[test]
    fn nothing_is_lost_more_than_three_times() {
        for seed in 0..10 {
            let mut network = Network::new(Weather::EveryThird, seed);
            let all: Vec<Packet> = packets().step_by(2).take(3).collect();
            let mut lost = [0; 3];
            for n in 0..300 {
                if network.carry(&all[n % 3]).is_empty() {
                    lost[n % 3] += 1;
                }
            }
            assert_eq!(lost, [MOST_LOSSES; 3]);
        }
    }

    /// Someone sends three packets about the keys again and again, each time with a new number.
    #[test]
    fn a_packet_about_the_keys_is_the_same_one_when_it_is_sent_again() {
        for seed in 0..10 {
            let mut network = Network::new(Weather::EveryThird, seed);
            let mut lost = [0; 3];
            for n in 0..300_u16 {
                let which = usize::from(n % 3);
                let mut bytes = vec![22; 100 * (which + 1)];
                bytes[4..6].copy_from_slice(&n.to_be_bytes());
                let packet = Packet {
                    bytes,
                    ..packets().next().unwrap()
                };
                if network.carry(&packet).is_empty() {
                    lost[which] += 1;
                }
            }
            assert_eq!(lost, [MOST_LOSSES; 3]);
        }
    }

    /// A page sends its sound from the port of its handshake. However much of that is lost between
    /// two attempts, the fourth attempt arrives.
    #[test]
    fn sound_on_the_same_way_does_not_make_it_forget_what_was_lost() {
        for seed in 0..10 {
            let mut network = Network::new(Weather::EveryThird, seed);
            let on_this_way = |bytes| Packet {
                bytes,
                ..packets().next().unwrap()
            };
            let (mut lost, mut sent) = (0, 0_u64);
            for attempt in 0..30_u16 {
                // Two seconds of sound between two attempts, and then as much as it takes for
                // this attempt to be the third packet again.
                while sent % 100 != 99 || network.ways.values().any(|way| way.count % 3 != 2) {
                    sent += 1;
                    let mut sound = vec![128; 172];
                    sound[4..12].copy_from_slice(&sent.to_be_bytes());
                    network.carry(&on_this_way(sound));
                }
                sent += 1;
                let mut keys = vec![22; 543];
                keys[4..6].copy_from_slice(&attempt.to_be_bytes());
                lost += usize::from(network.carry(&on_this_way(keys)).is_empty());
            }
            assert_eq!(lost, MOST_LOSSES);
        }
    }

    /// Anything else that differs is another packet, however much it looks the same.
    #[test]
    fn other_packets_of_the_same_size_are_not_the_same() {
        let mut network = Network::new(Weather::EveryThird, 1);
        let all = packets().step_by(2).take(300);
        let lost = all.filter(|packet| network.carry(packet).is_empty());
        assert_eq!(lost.count(), 100);
    }

    #[test]
    fn a_storm_loses_doubles_and_mixes() {
        let all = carried(Weather::Storm, 1);
        let times = |n| all.iter().filter(|arrivals| arrivals.len() == n).count();
        assert!((900..1100).contains(&times(0)), "{} lost", times(0));
        assert!((230..370).contains(&times(2)), "{} doubled", times(2));
        assert!(
            all.iter()
                .flatten()
                .all(|delay| *delay < Duration::from_millis(40))
        );
        assert!(
            all.iter()
                .flatten()
                .any(|delay| *delay > Duration::from_millis(38))
        );
    }
}
