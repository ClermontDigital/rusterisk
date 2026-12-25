use link::{TrunkPassword, sample};

use super::*;

const LINE: TrunkId = TrunkId(1);
const SECOND: Duration = Duration::from_secs(1);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

fn line() -> Trunk {
    Trunk {
        server: "sip.example.invalid".into(),
        networks: vec!["203.0.113.0/24".parse().unwrap()],
        sign_in: None,
        ..sample::small().trunks.remove(0)
    }
}

fn places(line: &Trunk) -> Places {
    let local = vec!["192.168.0.0/16".parse().unwrap()];
    let ours = ["192.168.1.2", "203.0.113.200"].map(|it| it.parse().unwrap());
    let mut places = Places::new(local, ours.into());
    places.set_lines(std::slice::from_ref(line));
    places
}

/// One in the networks of the line.
fn at(last: u8) -> SocketAddr {
    ([203, 0, 113, last], 5060).into()
}

/// One that is not.
fn stranger(last: u8) -> SocketAddr {
    ([198, 51, 100, last], 5060).into()
}

fn known(places: &Places) -> Vec<SocketAddr> {
    let place = &places.lines[&LINE];
    place.known.iter().map(|it| it.address).collect()
}

/// Where a call for help goes, and where any other goes.
fn best(places: &Places) -> [Option<SocketAddr>; 2] {
    [Lane::Emergency, Lane::Ordinary].map(|lane| places.best(LINE, lane))
}

#[test]
fn an_address_in_the_site_is_the_only_one() {
    let written = |port| Trunk {
        server: "203.0.113.10".into(),
        port,
        ..line()
    };
    for (port, expected) in [(None, 5060), (Some(5080), 5080)] {
        let mut places = places(&written(port));
        let there = ([203, 0, 113, 10], expected).into();
        assert_eq!(best(&places), [Some(there); 2]);
        // Nobody looks it up, so no answer is about it, and nothing of it is kept.
        assert!(!places.answered(SECOND, LINE, &[at(1)]));
        assert_eq!(best(&places), [Some(there); 2]);
        assert_eq!(places.to_keep(), []);
        // It is silent, and there is no other.
        places.is_silent(SECOND, LINE, there);
        assert_eq!(best(&places), [Some(there); 2]);
        places.set_ours(vec!["::ffff:203.0.113.10".parse().unwrap()]);
        assert_eq!(best(&places), [None; 2]);
        places.set_ours(Vec::new());
        assert_eq!(best(&places), [Some(there); 2]);
    }
}

#[test]
fn a_name_has_no_address_before_the_first_answer() {
    let mut places = places(&line());
    assert_eq!(best(&places), [None; 2]);
    assert!(!places.answered(SECOND, LINE, &[]));
    assert!(!places.answered(SECOND, TrunkId(2), &[at(1)]));
    assert_eq!(best(&places), [None; 2]);
    assert!(places.answered(SECOND, LINE, &[at(2), at(1)]));
    assert_eq!(best(&places), [Some(at(2)); 2]);
    // An answer without anything takes nothing away.
    assert!(!places.answered(2 * SECOND, LINE, &[]));
    assert_eq!(known(&places), [at(2), at(1)]);
}

#[test]
fn a_name_leads_to_no_address_that_nobody_can_mean() {
    let mut places = places(&line());
    for no in [
        "127.0.0.1:5060",
        "0.0.0.0:5060",
        "169.254.169.254:5060",
        "224.0.0.1:5060",
        "255.255.255.255:5060",
        "10.0.0.1:5060",
        "100.64.0.1:5060",
        // A phone, and two of our own.
        "192.168.1.11:5060",
        "192.168.1.2:5060",
        "203.0.113.200:5060",
        "203.0.113.10:0",
        "[2001:db8::1]:5060",
        "[::ffff:203.0.113.10]:5060",
    ] {
        let answer = [no.parse().unwrap()];
        assert!(!places.answered(SECOND, LINE, &answer), "{no}");
        let kept = LineAt {
            line: LINE,
            server: "sip.example.invalid".into(),
            port: None,
            addresses: answer.into(),
        };
        places.restore(SECOND, &kept);
        assert_eq!(known(&places), [], "{no}");
        // It takes nothing from one beside it.
        let answer = [answer[0], at(1), at(1)];
        let mut other = self::places(&line());
        assert!(other.answered(SECOND, LINE, &answer));
        assert_eq!(known(&other), [at(1)], "{no}");
    }
    // One that has become ours since then.
    places.answered(SECOND, LINE, &[at(1), at(2)]);
    places.set_ours(vec![at(1).ip()]);
    assert_eq!(best(&places), [Some(at(2)); 2]);
}

/// Each cell of what an address may get, by whether it is in the networks of its line.
#[test]
fn one_outside_of_the_networks_gets_a_call_for_help_and_only_when_all_others_are_silent() {
    let mut places = places(&line());
    places.answered(SECOND, LINE, &[stranger(1), at(1), at(2)]);
    assert_eq!(best(&places), [Some(at(1)); 2]);
    places.is_silent(2 * SECOND, LINE, at(1));
    assert_eq!(best(&places), [Some(at(2)); 2]);
    places.is_silent(3 * SECOND, LINE, at(2));
    assert_eq!(best(&places), [Some(stranger(1)), Some(at(1))]);
    // It replies, and leads. One in the networks that is new comes first all the same.
    places.has_replied(4 * SECOND, LINE, stranger(1));
    assert_eq!(best(&places), [Some(stranger(1)), Some(at(1))]);
    places.answered(5 * SECOND, LINE, &[stranger(1), at(1), at(2), at(3)]);
    assert_eq!(best(&places), [Some(at(3)); 2]);
    places.is_silent(6 * SECOND, LINE, at(3));
    assert_eq!(best(&places), [Some(stranger(1)), Some(at(1))]);
    // Once one of the others replies, that one leads.
    places.has_replied(7 * SECOND, LINE, at(2));
    assert_eq!(best(&places), [Some(at(2)); 2]);
    places.has_replied(8 * SECOND, LINE, stranger(1));
    assert_eq!(best(&places), [Some(at(2)); 2]);
}

#[test]
fn an_answer_with_only_a_stranger_changes_nothing() {
    let mut places = places(&line());
    places.answered(SECOND, LINE, &[at(1)]);
    places.has_replied(2 * SECOND, LINE, at(1));
    for n in 0..100 {
        places.answered((3 + n) * SECOND, LINE, &[stranger(1)]);
        assert_eq!(best(&places), [Some(at(1)); 2]);
    }
    let mut again = self::places(&line());
    let kept = places.to_keep();
    assert_eq!(kept[0].addresses, [at(1)]);
    again.restore(SECOND, &kept[0]);
    assert_eq!(best(&again), [Some(at(1)); 2]);
}

#[test]
fn the_one_that_replies_leads_whatever_the_name_says() {
    let mut places = places(&line());
    places.answered(SECOND, LINE, &[at(1), at(2), at(3)]);
    places.is_silent(2 * SECOND, LINE, at(1));
    places.has_replied(3 * SECOND, LINE, at(2));
    assert_eq!(best(&places), [Some(at(2)); 2]);
    // Another order, and without it.
    for answer in [vec![at(1), at(3), at(2)], vec![at(3)], vec![at(4), at(1)]] {
        places.answered(4 * SECOND, LINE, &answer);
        assert_eq!(best(&places), [Some(at(2)); 2]);
        assert!(known(&places).contains(&at(2)));
    }
    // One that is there again does not take over.
    places.has_replied(5 * SECOND, LINE, at(1));
    assert_eq!(best(&places), [Some(at(2)); 2]);
    // Then it is silent, and stays behind the others until something comes from there.
    places.is_silent(6 * SECOND, LINE, at(2));
    let next = best(&places)[0].unwrap();
    assert_ne!(next, at(2));
    places.has_replied(7 * SECOND, LINE, next);
    places.has_replied(8 * SECOND, LINE, at(2));
    assert_eq!(best(&places), [Some(next); 2]);
}

#[test]
fn if_all_are_silent_each_has_its_turn() {
    let mut places = places(&line());
    places.answered(SECOND, LINE, &[at(1), at(2), stranger(1)]);
    let mut asked = Vec::new();
    for n in 2..8 {
        let next = places.best(LINE, Lane::Emergency).unwrap();
        asked.push(next);
        places.is_silent(n * SECOND, LINE, next);
    }
    let round = [at(1), at(2), stranger(1)];
    assert_eq!(asked, [round, round].concat());
}

#[test]
fn one_wrong_answer_leaves_room_for_those_from_before() {
    let mut places = places(&line());
    let right = [at(1), at(2), at(3)];
    places.answered(SECOND, LINE, &right);
    places.has_replied(2 * SECOND, LINE, at(1));
    let wrong: Vec<SocketAddr> = (50..70).flat_map(|n| [at(n), stranger(n)]).collect();
    places.answered(3 * SECOND, LINE, &wrong);
    let all = known(&places);
    assert_eq!(all.len(), limits::ADDRESSES_PER_LINE);
    assert!(right.iter().all(|it| all.contains(it)), "{all:?}");
    assert_eq!(all[0], at(1));
    // Those that nothing has ever come from go first.
    places.is_silent(4 * SECOND, LINE, at(1));
    places.has_replied(4 * SECOND, LINE, at(2));
    for n in 0..10 {
        let first = 100 + 4 * n;
        let wrong: Vec<SocketAddr> = (first..first + 4).map(at).collect();
        places.answered((5 + u32::from(n)) * SECOND, LINE, &wrong);
        let all = known(&places);
        assert_eq!(all.len(), limits::ADDRESSES_PER_LINE);
        assert!(all.contains(&at(1)) && all.contains(&at(2)), "{all:?}");
    }
}

#[test]
fn one_that_is_not_named_any_more_goes_after_a_week() {
    let mut places = places(&line());
    places.answered(DAY, LINE, &[at(1), at(2), stranger(1), stranger(2)]);
    places.has_replied(2 * DAY, LINE, at(2));
    places.is_silent(2 * DAY, LINE, at(2));
    // One outside of the networks goes with the answer that does not name it.
    places.answered(3 * DAY, LINE, &[at(3), stranger(2)]);
    assert_eq!(known(&places), [at(3), at(2), at(1), stranger(2)]);
    places.answered(8 * DAY - SECOND, LINE, &[at(3)]);
    assert_eq!(known(&places), [at(3), at(2), at(1)]);
    places.answered(8 * DAY, LINE, &[at(3)]);
    assert_eq!(known(&places), [at(3), at(2)]);
    places.answered(9 * DAY, LINE, &[at(3)]);
    assert_eq!(known(&places), [at(3)]);
    // The one that leads stays, also if it is outside.
    places.answered(9 * DAY, LINE, &[at(3), stranger(1)]);
    places.is_silent(9 * DAY, LINE, at(3));
    places.has_replied(9 * DAY, LINE, stranger(1));
    places.answered(30 * DAY, LINE, &[at(3)]);
    assert_eq!(best(&places)[0], Some(stranger(1)));
    // Without an answer nothing goes, however long that lasts.
    assert_eq!(known(&places), [at(3), stranger(1)]);
}

#[test]
fn what_is_known_goes_only_with_the_server() {
    let mut places = places(&line());
    places.answered(SECOND, LINE, &[at(1), stranger(1)]);
    places.has_replied(SECOND, LINE, at(1));
    let same = |line: Trunk| Trunk {
        server: "SIP.example.invalid".into(),
        our_port: 5070,
        ..line
    };
    places.set_lines(&[same(line())]);
    assert_eq!(best(&places), [Some(at(1)); 2]);
    // Other networks count at once.
    let wider = Trunk {
        networks: vec!["198.51.100.0/24".parse().unwrap()],
        ..same(line())
    };
    places.set_lines(&[wider]);
    assert_eq!(places.best(LINE, Lane::Ordinary), Some(stranger(1)));
    assert_eq!(places.outside(LINE), [at(1).ip()]);
    for change in [
        |line: &mut Trunk| line.server = "other.example.invalid".into(),
        |line: &mut Trunk| line.port = Some(5080),
        |line: &mut Trunk| line.id = TrunkId(2),
    ] {
        let mut places = self::places(&line());
        places.answered(SECOND, LINE, &[at(1)]);
        let mut other = line();
        change(&mut other);
        places.set_lines(std::slice::from_ref(&other));
        assert_eq!(places.best(other.id, Lane::Emergency), None);
        places.set_lines(&[line()]);
        assert_eq!(best(&places), [None; 2]);
    }
}

#[test]
fn what_is_kept_changes_only_with_what_is_known() {
    let mut places = places(&line());
    assert_eq!(places.to_keep(), []);
    places.answered(SECOND, LINE, &[stranger(1)]);
    assert_eq!(places.to_keep(), []);
    places.answered(SECOND, LINE, &[at(3), at(1), at(2), stranger(1)]);
    let kept = places.to_keep();
    let expected = LineAt {
        line: LINE,
        server: "sip.example.invalid".into(),
        port: None,
        addresses: vec![at(1), at(2), at(3)],
    };
    assert_eq!(kept, [expected]);
    for answer in [[at(2), at(1), at(3)], [at(1), at(3), at(2)]] {
        places.answered(SECOND, LINE, &answer);
        assert_eq!(places.to_keep(), kept);
    }
    places.has_replied(SECOND, LINE, at(3));
    assert_eq!(places.to_keep()[0].addresses, [at(3), at(1), at(2)]);
}

#[test]
fn what_was_kept_counts_only_for_the_same_server_and_after_a_new_answer() {
    let kept = |addresses: &[SocketAddr]| LineAt {
        line: LINE,
        server: "sip.example.invalid".into(),
        port: None,
        addresses: addresses.into(),
    };
    let right = kept(&[at(3), at(1), stranger(1)]);
    let mut places = places(&line());
    places.restore(SECOND, &right);
    // Not the one outside, and the one that has led comes first.
    assert_eq!(known(&places), [at(3), at(1)]);
    assert_eq!(best(&places), [Some(at(3)); 2]);

    let mut late = self::places(&line());
    late.answered(SECOND, LINE, &[at(1)]);
    late.restore(SECOND, &right);
    assert_eq!(known(&late), [at(1), at(3)]);

    for change in [
        |kept: &mut LineAt| kept.server = "other.example.invalid".into(),
        |kept: &mut LineAt| kept.port = Some(5060),
        |kept: &mut LineAt| kept.line = TrunkId(2),
    ] {
        let mut wrong = right.clone();
        change(&mut wrong);
        let mut places = self::places(&line());
        places.restore(SECOND, &wrong);
        assert_eq!(best(&places), [None; 2]);
    }
    // However many there are.
    let many: Vec<SocketAddr> = (1..=100).map(at).collect();
    let mut places = self::places(&line());
    places.restore(SECOND, &kept(&many));
    assert_eq!(known(&places), many[..limits::ADDRESSES_PER_LINE]);
}

#[test]
fn it_says_why_no_call_can_go_out() {
    let mut places = places(&line());
    let why = |places: &Places, line: &Trunk| {
        [Lane::Emergency, Lane::Ordinary].map(|lane| places.path(line, lane).err())
    };
    let unknown = Some("it is not known where its server is");
    assert_eq!(why(&places, &line()), [unknown; 2]);
    places.answered(SECOND, LINE, &[stranger(1)]);
    let only_help = "its server is not in its networks, so only calls for help go there";
    assert_eq!(why(&places, &line()), [None, Some(only_help)]);
    places.answered(SECOND, LINE, &[at(1)]);
    assert_eq!(why(&places, &line()), [None; 2]);
    let other = Trunk {
        our_port: 5060,
        ..line()
    };
    let port = Some("its port is not one for lines");
    assert_eq!(why(&places, &other), [port; 2]);
    let with_password = Trunk {
        sign_in: sample::small().trunks.remove(0).sign_in,
        ..line()
    };
    assert_eq!(why(&places, &with_password), [None; 2]);
    let mut without = with_password;
    without.sign_in.as_mut().unwrap().password = TrunkPassword::Kept;
    let missing = Some("its password is missing");
    assert_eq!(why(&places, &without), [None, missing]);
}
