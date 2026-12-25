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
    /// would always lose the same one, and nobody can answer what never arrives.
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
    /// The last ones that were lost.
    lost: VecDeque<Vec<u8>>,
}

const SHORTEST: Duration = Duration::from_millis(1);
/// So much longer a message takes on a connection when a part of it was lost on the way, and had
/// to be sent again.
const SENT_AGAIN: Duration = Duration::from_millis(200);
/// How often the same packet is lost while every third one is.
const MOST_LOSSES: usize = 3;
/// More than anyone repeats at the same time.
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
                let is_same = |lost: &&Vec<u8>| **lost == packet.bytes;
                if way.lost.iter().filter(is_same).count() == MOST_LOSSES {
                    way.count -= 1;
                    return vec![SHORTEST];
                }
                way.lost.push_back(packet.bytes.clone());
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
