//! A made-up network. It loses, doubles and delays packets, always in the same way for the same
//! seed.

use std::{collections::BTreeMap, net::SocketAddr, time::Duration};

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
    /// on the seed. The rest arrives after 1 ms.
    EveryThird,
    /// One in three is lost, one in ten comes twice, and each takes up to 40 ms, so that they
    /// overtake each other.
    Storm,
}

pub struct Network {
    weather: Weather,
    random: Repeatable,
    /// How many went each way.
    counts: BTreeMap<(SocketAddr, SocketAddr), u64>,
}

const SHORTEST: Duration = Duration::from_millis(1);

impl Network {
    pub fn new(weather: Weather, seed: u64) -> Self {
        Self {
            weather,
            random: Repeatable::new(seed),
            counts: BTreeMap::new(),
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
                let count = self.counts.entry((packet.from, packet.to)).or_insert(first);
                *count += 1;
                if count.is_multiple_of(3) {
                    vec![]
                } else {
                    vec![SHORTEST]
                }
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
            bytes: vec![],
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
