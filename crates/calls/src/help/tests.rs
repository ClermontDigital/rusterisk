use super::*;

mod moods;

const A: TrunkId = TrunkId(1);
const B: TrunkId = TrunkId(2);
const C: TrunkId = TrunkId(3);
const D: TrunkId = TrunkId(4);
/// Where the caller is.
const HOME: OfficeId = OfficeId(1);
const AWAY: OfficeId = OfficeId(2);
const FAR: OfficeId = OfficeId(3);

const fn line(trunk: TrunkId, office: OfficeId) -> Line {
    Line {
        trunk,
        office,
        has_route: true,
        room: Room::Free,
        can_guess: false,
        has_just_ended: false,
        is_silent: false,
    }
}

/// No reply at all, another address, or something about the number or about our message.
const NOT_ABOUT_ROOM: [u16; 18] = [
    0, 300, 302, 399, 400, 401, 404, 407, 415, 420, 421, 482, 483, 484, 488, 505, 604, 606,
];

fn at(seconds: f64) -> Duration {
    Duration::from_secs_f64(seconds)
}

fn begins(trunk: TrunkId, why: Why) -> Step {
    Step::Try {
        trunk,
        makes_room: false,
        why,
    }
}

fn ends(trunk: TrunkId, why: Why) -> Step {
    Step::End { trunk, why }
}

/// Nobody hears a sentence there.
fn app() -> Caller {
    Caller {
        hears_sentence: false,
        ..desk()
    }
}

fn desk() -> Caller {
    Caller {
        office: Some(HOME),
        hears_sentence: true,
        rang: None,
    }
}

/// A call, the lines of the site, and what time it is.
struct Bench {
    search: Search,
    lines: Vec<Line>,
    now: Duration,
}

impl Bench {
    fn begin(caller: Caller, lines: &[Line]) -> (Self, Vec<Step>) {
        let (search, steps) = Search::begin(caller, true, lines, Duration::ZERO);
        let lines = lines.to_vec();
        let now = Duration::ZERO;
        (Self { search, lines, now }, steps)
    }

    /// The first line has begun.
    fn trying(caller: Caller, lines: &[Line]) -> Self {
        let (bench, steps) = Self::begin(caller, lines);
        assert_eq!(steps, [begins(lines[0].trunk, Why::First)]);
        bench
    }

    /// Lets time pass until this many seconds after the call has come. What has to be done in
    /// between comes with its time.
    fn until(&mut self, seconds: f64) -> Vec<(f64, Step)> {
        let mut all = Vec::new();
        while let Some(due) = self.search.next_due()
            && due <= at(seconds)
        {
            self.now = due;
            let steps = self.search.go_on(&self.lines, due);
            all.extend(steps.into_iter().map(|step| (due.as_secs_f64(), step)));
        }
        self.now = at(seconds);
        // It has said itself when it wants to be woken.
        assert_eq!(self.search.go_on(&self.lines, self.now), []);
        all
    }

    fn hears(&mut self, trunk: TrunkId, news: News) -> Vec<Step> {
        self.search.hears(trunk, news, &self.lines, self.now)
    }

    fn is_going(&self, trunks: &[TrunkId]) -> bool {
        self.search.going().eq(trunks.iter().copied())
    }
}

/// In the order of the site, first those with a route and with room, then those that are full, and
/// then those without a route. First the own office, and then all others together.
#[test]
fn every_line_has_its_place_in_the_order() {
    let of = |n: u32, office, has_route, room| Line {
        trunk: TrunkId(n),
        office,
        has_route,
        room,
        can_guess: false,
        has_just_ended: false,
        is_silent: false,
    };
    let lines = [
        of(1, FAR, true, Room::Full),
        of(2, HOME, false, Room::Free),
        of(3, FAR, true, Room::Free),
        of(4, HOME, true, Room::Full),
        of(5, AWAY, false, Room::Free),
        of(6, HOME, true, Room::Free),
        of(7, AWAY, true, Room::Free),
        of(8, HOME, true, Room::Free),
    ];
    let order = |office| {
        let caller = Caller { office, ..desk() };
        let (mut bench, mut steps) = Bench::begin(caller, &lines);
        let mut order = Vec::new();
        while let [Step::Try { trunk, .. }] = steps[..] {
            order.push(trunk.0);
            steps = bench.hears(trunk, News::Refuses(404));
        }
        assert_eq!(steps, [Step::Sentence(Why::NoneLeft)]);
        order
    };
    assert_eq!(order(Some(HOME)), [6, 8, 4, 2, 3, 7, 1, 5]);
    assert_eq!(order(Some(AWAY)), [7, 5, 3, 6, 8, 1, 4, 2]);
    // Nobody knows the office, and then all of them are as good as one.
    assert_eq!(order(None), [3, 6, 7, 8, 1, 4, 2, 5]);
    // An office without a line.
    assert_eq!(order(Some(OfficeId(9))), [3, 6, 7, 8, 1, 4, 2, 5]);
}

/// One that has fallen silent comes after its equals, and before everything that is not as good.
#[test]
fn a_line_that_has_fallen_silent_is_tried_later() {
    let silent = |trunk, office| Line {
        is_silent: true,
        ..line(trunk, office)
    };
    let full = Line {
        room: Room::Full,
        ..line(C, HOME)
    };
    for (lines, expected) in [
        ([silent(A, HOME), line(B, HOME), full], [B, A, C]),
        ([silent(A, HOME), line(B, AWAY), full], [A, C, B]),
        ([silent(A, HOME), silent(B, HOME), full], [A, B, C]),
    ] {
        let (mut bench, mut steps) = Bench::begin(desk(), &lines);
        for trunk in expected {
            let [Step::Try { trunk: tried, .. }] = steps[..] else {
                panic!("{steps:?}");
            };
            assert_eq!(tried, trunk, "{lines:?}");
            steps = bench.hears(trunk, News::Refuses(404));
        }
    }
}

#[test]
fn after_a_refusal_the_next_line_begins_at_once() {
    for code in [
        0, 302, 401, 403, 404, 407, 408, 480, 486, 488, 500, 503, 600,
    ] {
        for caller in [desk(), app()] {
            let mut bench = Bench::trying(caller, &[line(A, HOME), line(B, HOME)]);
            assert_eq!(bench.until(0.3), []);
            let next = begins(B, Why::Refused(code));
            assert_eq!(bench.hears(A, News::Refuses(code)), [next]);
            assert_eq!(bench.hears(B, News::Rings), [Step::Ring]);
            assert_eq!(bench.hears(B, News::Answers), [Step::Connect(B)]);
        }
    }
    // Also if it has rung before, or has answered and nobody can hear anything.
    let mut bench = Bench::trying(desk(), &[line(A, HOME), line(B, HOME), line(C, HOME)]);
    bench.hears(A, News::Rings);
    assert_eq!(bench.until(20.0), []);
    let next = begins(B, Why::Refused(486));
    assert_eq!(bench.hears(A, News::Refuses(486)), [next]);
    bench.hears(B, News::Rings);
    let unusable = Why::Unusable;
    let expected = [ends(B, unusable), begins(C, unusable)];
    assert_eq!(bench.hears(B, News::IsUnusable), expected);
}

/// After 2 seconds without a word, and after 5 without ringing.
#[test]
fn a_slow_line_goes_on_beside_the_next_one() {
    let lines = [line(A, HOME), line(B, HOME)];
    let mut bench = Bench::trying(desk(), &lines);
    assert_eq!(bench.until(3.9), [(2.0, begins(B, Why::Silent))]);
    assert!(bench.is_going(&[A, B]));

    let mut bench = Bench::trying(desk(), &lines);
    bench.until(1.9);
    assert_eq!(bench.hears(A, News::Replies), []);
    assert_eq!(bench.until(4.9), []);
    assert_eq!(bench.until(9.9), [(5.0, begins(B, Why::DoesNotRing))]);
    // The first answer wins, whoever began first.
    let expected = [Step::Connect(B), ends(A, Why::OtherAnswered)];
    assert_eq!(bench.hears(B, News::Answers), expected);
    // Whatever comes later has no meaning.
    assert_eq!(bench.hears(A, News::Answers), []);
    assert_eq!(bench.until(300.0), []);
}

/// It begins once the lines of the office have refused or are given up, or when nothing has rung for
/// 10 seconds.
#[test]
fn another_office_is_asked_after_the_own_one() {
    let lines = [line(B, AWAY), line(A, HOME)];
    let tries = |bench: &mut Bench| bench.until(12.0)[0];
    let mut bench = Bench::begin(desk(), &lines).0;
    assert_eq!(tries(&mut bench), (4.0, begins(B, Why::Silent)));

    let mut bench = Bench::begin(desk(), &lines).0;
    bench.hears(A, News::Replies);
    assert_eq!(tries(&mut bench), (10.0, begins(B, Why::NothingRings)));

    let mut bench = Bench::begin(desk(), &lines).0;
    let next = begins(B, Why::Refused(503));
    assert_eq!(bench.hears(A, News::Refuses(503)), [next]);
}

/// Three silent lines. The first one has had its 4 seconds when the third one is due.
#[test]
fn a_silent_line_gives_way_and_gets_another_call_later() {
    let lines = [line(A, HOME), line(B, HOME), line(C, HOME)];
    let mut bench = Bench::trying(desk(), &lines);
    let expected = [
        (2.0, begins(B, Why::Silent)),
        (4.0, ends(A, Why::GivesWay)),
        (4.0, begins(C, Why::Silent)),
        // All three are given up.
        (8.0, Step::Sentence(Why::NoneLeft)),
    ];
    assert_eq!(bench.until(17.9), expected);
    // What comes from the first call there now is nothing for this.
    assert_eq!(bench.hears(A, News::Rings), []);
    let expected = [
        (18.0, ends(B, Why::GivesWay)),
        (18.0, begins(A, Why::NewRound)),
    ];
    assert_eq!(bench.until(18.0), expected);
    assert_eq!(bench.until(27.9), []);
    assert!(bench.is_going(&[C, A]));
    assert_eq!(bench.hears(A, News::Rings), [Step::Ring]);
    let expected = [Step::Connect(A), ends(C, Why::OtherAnswered)];
    assert_eq!(bench.hears(A, News::Answers), expected);
}

/// A line that has said nothing goes before one that has. The next one waits for that, if it has to.
#[test]
fn the_only_line_that_has_replied_goes_on() {
    let lines = [line(A, HOME), line(B, HOME), line(C, HOME), line(D, HOME)];
    let mut bench = Bench::trying(desk(), &lines);
    bench.hears(A, News::Replies);
    let expected = [
        (5.0, begins(B, Why::DoesNotRing)),
        (9.0, ends(B, Why::GivesWay)),
        (9.0, begins(C, Why::Silent)),
        (13.0, ends(C, Why::GivesWay)),
        (13.0, begins(D, Why::NothingRings)),
    ];
    assert_eq!(bench.until(14.0), expected);
    assert!(bench.is_going(&[A, D]));

    // Both have replied. The one that did so first has 10 seconds from then on.
    let mut bench = Bench::trying(desk(), &lines);
    bench.until(1.0);
    bench.hears(A, News::Replies);
    assert_eq!(bench.until(5.0), [(5.0, begins(B, Why::DoesNotRing))]);
    bench.hears(B, News::Replies);
    let expected = [
        (11.0, ends(A, Why::GivesWay)),
        (11.0, begins(C, Why::NothingRings)),
    ];
    assert_eq!(bench.until(12.0), expected);
}

#[test]
fn while_a_line_rings_nothing_begins() {
    let lines = [line(A, HOME), line(B, HOME), line(C, HOME), line(D, AWAY)];
    let mut bench = Bench::trying(desk(), &lines);
    bench.until(2.0);
    assert_eq!(bench.hears(A, News::Rings), [Step::Ring]);
    assert_eq!(bench.hears(A, News::Rings), []);
    assert_eq!(bench.until(20.0), []);
    // Even if the other one refuses.
    assert_eq!(bench.hears(B, News::Refuses(503)), []);
    assert_eq!(bench.until(31.9), []);
    // It has rung for 30 seconds, and goes on. The others have the second place, one by one.
    let expected = [
        (32.0, begins(C, Why::Refused(503))),
        (36.0, ends(C, Why::GivesWay)),
        (36.0, begins(D, Why::RingsForLong)),
    ];
    assert_eq!(bench.until(40.0), expected);
    assert!(bench.is_going(&[A, D]));
    // Each had its turn. As long as one rings, nobody says that there is nobody.
    assert_eq!(bench.until(600.0), []);
    let sentence = Step::Sentence(Why::NoneLeft);
    assert_eq!(bench.hears(A, News::Refuses(480)), [sentence]);
    assert_eq!(bench.until(609.0), []);
    let expected = [(610.0, begins(A, Why::NewRound))];
    assert_eq!(bench.until(610.0), expected);
}

/// The own line rings for ever, and then the lines of another office are asked.
#[test]
fn a_line_that_rings_for_ever_is_never_touched() {
    let lines = [line(A, HOME), line(B, AWAY), line(C, AWAY)];
    let mut bench = Bench::trying(desk(), &lines);
    bench.hears(A, News::Rings);
    let expected = [
        (30.0, begins(B, Why::RingsForLong)),
        (34.0, ends(B, Why::GivesWay)),
        (34.0, begins(C, Why::RingsForLong)),
    ];
    assert_eq!(bench.until(34.0), expected);
    let expected = [Step::Connect(C), ends(A, Why::OtherAnswered)];
    assert_eq!(bench.hears(C, News::Answers), expected);

    // Two that ring are enough, however long they do.
    let mut bench = Bench::trying(desk(), &lines);
    bench.hears(A, News::Rings);
    bench.until(30.0);
    assert_eq!(bench.hears(B, News::Rings), []);
    assert_eq!(bench.until(300.0), []);
    let next = begins(C, Why::Refused(486));
    assert_eq!(bench.hears(B, News::Refuses(486)), [next]);
}

/// Somebody who has heard it ring for a while hears no sentence, and an app does not give up, only
/// because the line has refused after that.
#[test]
fn the_time_without_ringing_begins_anew_when_a_line_has_rung() {
    for caller in [desk(), app()] {
        let lines = [line(A, HOME), line(B, HOME)];
        let mut bench = Bench::trying(caller, &lines);
        bench.hears(A, News::Rings);
        bench.until(20.0);
        bench.hears(A, News::Refuses(480));
        bench.hears(B, News::Replies);
        assert_eq!(bench.until(26.0), []);
        assert_eq!(bench.hears(B, News::Rings), [Step::Ring]);
        assert_eq!(bench.hears(B, News::Answers), [Step::Connect(B)]);

        // It does not ring, and that is said 15 seconds later.
        let mut bench = Bench::trying(caller, &lines);
        bench.hears(A, News::Rings);
        bench.until(20.0);
        bench.hears(A, News::Refuses(480));
        bench.hears(B, News::Replies);
        let (when, step) = bench.until(36.0)[0];
        assert_eq!(when, 35.0);
        let says = [Step::Sentence(Why::TooLong), ends(B, Why::CallerRefused)];
        assert!(says.contains(&step), "{step:?}");
    }
}

/// An app hears no before that, and then all its calls end.
#[test]
fn a_line_that_was_given_up_can_come_back() {
    let lines = [line(A, HOME), line(B, HOME)];
    let mut bench = Bench::trying(app(), &lines);
    let end = |seconds, why| {
        [
            (seconds, ends(A, Why::CallerRefused)),
            (seconds, ends(B, Why::CallerRefused)),
            (seconds, Step::Refuse(why)),
        ]
    };
    bench.until(5.0);
    assert_eq!(bench.until(6.0), end(6.0, Why::NoneLeft));
    assert_eq!(bench.until(300.0), []);

    let mut bench = Bench::trying(app(), &lines);
    bench.until(5.0);
    assert_eq!(bench.hears(A, News::Replies), []);
    assert_eq!(bench.until(16.0), end(15.0, Why::TooLong));

    let mut bench = Bench::trying(app(), &lines);
    bench.until(5.0);
    bench.hears(A, News::Replies);
    bench.until(14.0);
    assert_eq!(bench.hears(A, News::Rings), [Step::Ring]);
    let expected = [Step::Connect(A), ends(B, Why::OtherAnswered)];
    assert_eq!(bench.hears(A, News::Answers), expected);
}

/// The most frequent fault: one line, and no internet. The call on it goes on, and there is never a
/// second one beside it.
#[test]
fn a_single_line_is_tried_again_and_again() {
    let mut bench = Bench::trying(desk(), &[line(A, HOME)]);
    let sentence = [(4.0, Step::Sentence(Why::NoneLeft))];
    assert_eq!(bench.until(31.9), sentence);
    // Signalling has given up.
    bench.now = at(32.0);
    assert_eq!(bench.hears(A, News::Refuses(0)), []);
    assert_eq!(bench.until(33.9), []);
    assert_eq!(bench.until(34.0), [(34.0, begins(A, Why::NewRound))]);
    bench.until(36.0);
    assert_eq!(bench.hears(A, News::Rings), [Step::Ring]);
    // From then on there is no sentence until the line refuses.
    assert_eq!(bench.until(50.0), []);
    let again = Step::Sentence(Why::Refused(480));
    let expected = [again, begins(A, Why::NewRound)];
    assert_eq!(bench.hears(A, News::Refuses(480)), expected);
}

/// A round in which the line still has its call takes none away. Otherwise nobody would try any more
/// after a minute, and the caller would hear the sentence for two more.
#[test]
fn the_only_line_is_tried_six_more_times_however_long_that_takes() {
    let silent = [0, 34, 74, 114, 154, 194, 234].map(|began| (began, began + 32));
    let mut says_100 = [0, 45, 95, 145, 195, 245, 295].map(|began| (began, began + 41));
    says_100[0].1 = 41;
    for (replies, expected, says_so) in [(false, silent, 4), (true, says_100, 15)] {
        let mut bench = Bench::trying(desk(), &[line(A, HOME)]);
        let mut calls = vec![(0, 0)];
        let mut said = Vec::new();
        for second in 1..=600 {
            for (when, step) in bench.until(second.into()) {
                assert_eq!(when, f64::from(second));
                match step {
                    Step::Try { trunk: A, .. } => calls.push((second, 0)),
                    Step::End { why, .. } => {
                        assert_eq!(why, Why::NeverRings);
                        calls.last_mut().unwrap().1 = second;
                    }
                    Step::Sentence(_) => said.push(second),
                    _ => panic!("{step:?}"),
                }
            }
            let (began, end) = calls.last_mut().unwrap();
            if *end != 0 {
                continue;
            }
            if replies && second == *began + 1 {
                assert_eq!(bench.hears(A, News::Replies), []);
            } else if !replies && second == *began + 32 {
                // Signalling has given up.
                *end = second;
                assert_eq!(bench.hears(A, News::Refuses(0)), []);
            }
        }
        assert_eq!(calls, expected);
        assert_eq!(said, [says_so]);
        assert_eq!(bench.search.next_due(), None);
    }
}

/// Its provider may have to wait for a way that is dead, but not for ever.
#[test]
fn a_line_that_has_replied_ends_after_forty_seconds_unless_it_rings() {
    let mut bench = Bench::trying(desk(), &[line(A, HOME)]);
    bench.until(1.0);
    bench.hears(A, News::Replies);
    let sentence = (15.0, Step::Sentence(Why::TooLong));
    assert_eq!(bench.until(40.9), [sentence]);
    // Another reply is no reason to wait longer.
    bench.hears(A, News::Replies);
    assert_eq!(bench.until(41.0), [(41.0, ends(A, Why::NeverRings))]);
    assert_eq!(bench.until(45.0), [(45.0, begins(A, Why::NewRound))]);
    bench.hears(A, News::Replies);
    bench.until(84.9);
    assert_eq!(bench.hears(A, News::Rings), [Step::Ring]);
    assert_eq!(bench.until(4000.0), []);
    assert_eq!(bench.hears(A, News::Answers), [Step::Connect(A)]);

    // Also beside one that rings. That one goes on alone.
    let mut bench = Bench::trying(desk(), &[line(A, HOME), line(B, HOME)]);
    assert_eq!(bench.until(2.5), [(2.0, begins(B, Why::Silent))]);
    bench.hears(B, News::Replies);
    bench.until(3.0);
    assert_eq!(bench.hears(A, News::Rings), [Step::Ring]);
    assert_eq!(bench.until(100.0), [(42.5, ends(B, Why::NeverRings))]);
    assert!(bench.is_going(&[A]));
}

/// As long as that is so, nobody else gets the place of the caller.
#[test]
fn something_can_come_of_a_line_for_so_long() {
    let mut bench = Bench::trying(desk(), &[line(A, HOME), line(B, HOME)]);
    let expects = |bench: &Bench, seconds| {
        assert_eq!(bench.search.expects_until(), at(seconds));
    };
    expects(&bench, 4.0);
    bench.until(2.0);
    expects(&bench, 6.0);
    bench.until(3.0);
    bench.hears(A, News::Replies);
    expects(&bench, 18.0);
    bench.until(5.0);
    bench.hears(A, News::Replies);
    expects(&bench, 18.0);
    assert!(!bench.search.has_round());
    bench.hears(A, News::Refuses(480));
    expects(&bench, 6.0);
    let sentence = Step::Sentence(Why::NoneLeft);
    assert_eq!(bench.hears(B, News::Refuses(480)), [sentence]);
    expects(&bench, 0.0);
    // Until the last round has begun.
    for round in 1..=6 {
        assert!(bench.search.has_round());
        bench.until(5.0 + 10.0 * f64::from(round));
        for trunk in [A, B] {
            bench.hears(trunk, News::Refuses(480));
        }
    }
    assert!(!bench.search.has_round());

    // All tries on a full line are one.
    let full = Line {
        room: Room::CanBeMade,
        ..line(A, HOME)
    };
    let (mut bench, _) = Bench::begin(desk(), &[full]);
    for seconds in [0.5, 1.0] {
        bench.until(seconds);
        bench.hears(A, News::Refuses(486));
        expects(&bench, 15.5);
    }

    // Whoever has no place loses none.
    let (search, _) = Search::begin(desk(), false, &[line(A, HOME)], Duration::ZERO);
    assert!(!search.has_round());
    assert_eq!(search.expects_until(), Duration::ZERO);
}

#[test]
fn there_are_six_more_rounds() {
    let mut bench = Bench::trying(desk(), &[line(A, HOME)]);
    let sentence = Step::Sentence(Why::NoneLeft);
    assert_eq!(bench.hears(A, News::Refuses(480)), [sentence]);
    for round in 1..=6 {
        let when = 10.0 * f64::from(round);
        let expected = [(when, begins(A, Why::NewRound))];
        assert_eq!(bench.until(when), expected);
        assert_eq!(bench.hears(A, News::Refuses(480)), []);
    }
    assert_eq!(bench.until(600.0), []);
    assert_eq!(bench.search.next_due(), None);
}

/// A new engine has no site yet, or too many others call for help. However long that takes, a line
/// is tried in the next round, and as often as for anybody else. Whoever had no place has not even
/// had the first turn.
#[test]
fn a_round_without_anything_to_try_does_not_count() {
    for (has_place, last) in [(true, 12), (false, 13)] {
        let all = vec![line(A, HOME)];
        let lines = if has_place { Vec::new() } else { all.clone() };
        let now = Duration::ZERO;
        let (search, _) = Search::begin(desk(), has_place, &lines, now);
        let mut bench = Bench { search, lines, now };
        assert_eq!(bench.until(69.0), []);
        bench.lines = all;
        bench.search.has_place = true;
        for round in 7..=last {
            let when = 10.0 * f64::from(round);
            let expected = [(when, begins(A, Why::NewRound))];
            assert_eq!(bench.until(when), expected, "{has_place}");
            assert_eq!(bench.hears(A, News::Refuses(480)), []);
        }
        assert_eq!(bench.until(600.0), []);
        assert_eq!(bench.search.next_due(), None);
    }
}

/// Eight silent lines take more than 10 seconds. If a round began anew by then, the last ones would
/// never be tried a second time. The last one here begins to work after 50.
#[test]
fn a_round_does_not_begin_before_every_line_had_its_turn() {
    let lines = [1, 2, 3, 4, 5, 6, 7, 8].map(|n| line(TrunkId(n), HOME));
    let last = lines[7].trunk;
    let mut bench = Bench::trying(desk(), &lines);
    let mut tried = Vec::new();
    for second in 1..=60 {
        for (when, step) in bench.until(second.into()) {
            if let Step::Try { trunk, .. } = step
                && trunk == last
            {
                tried.push(when);
            }
        }
        if second >= 50 && bench.search.going().any(|trunk| trunk == last) {
            bench.hears(last, News::Rings);
            assert_eq!(bench.hears(last, News::Answers)[0], Step::Connect(last));
            break;
        }
    }
    assert!(bench.search.next_due().is_none(), "{tried:?}");
    assert_eq!(tried, [14.0, 47.0]);
}

/// Something comes from a call that has ended, just when the next line has to begin.
#[test]
fn nothing_that_is_due_gets_lost() {
    let lines = [line(A, HOME), line(B, HOME), line(C, HOME)];
    let mut bench = Bench::trying(desk(), &lines);
    let next = begins(B, Why::Refused(503));
    assert_eq!(bench.hears(A, News::Refuses(503)), [next]);
    bench.now = at(2.0);
    assert_eq!(bench.hears(A, News::Rings), []);
    assert_eq!(bench.search.next_due(), Some(at(2.0)));
    assert_eq!(bench.until(2.0), [(2.0, begins(C, Why::Silent))]);
}

/// Its last call rang there for a long time, and nobody has answered.
#[test]
fn whoever_dials_again_begins_with_another_line() {
    let caller = |hears_sentence| Caller {
        rang: Some(A),
        hears_sentence,
        ..desk()
    };
    let lines = [line(A, HOME), line(B, HOME), line(C, AWAY)];
    let (mut bench, steps) = Bench::begin(caller(true), &lines);
    assert_eq!(steps, [begins(B, Why::First)]);
    let next = begins(A, Why::Refused(503));
    assert_eq!(bench.hears(B, News::Refuses(503)), [next]);

    // Emergency services should see the right address first, so the own line begins as well.
    for hears_sentence in [true, false] {
        let lines = [line(C, AWAY), line(A, HOME), line(D, FAR)];
        let (mut bench, steps) = Bench::begin(caller(hears_sentence), &lines);
        assert_eq!(steps, [begins(A, Why::First), begins(C, Why::RangBefore)]);
        bench.hears(A, News::Rings);
        bench.hears(C, News::Rings);
        assert_eq!(bench.until(60.0), []);
    }
    // There is no other one.
    let (_, steps) = Bench::begin(caller(true), &[line(A, HOME)]);
    assert_eq!(steps, [begins(A, Why::First)]);
    // It was the line of another office, and comes last there.
    let lines = [line(A, AWAY), line(B, HOME), line(C, AWAY)];
    let (mut bench, steps) = Bench::begin(caller(true), &lines);
    assert_eq!(steps, [begins(B, Why::First)]);
    let next = begins(C, Why::Refused(503));
    assert_eq!(bench.hears(B, News::Refuses(503)), [next]);
}

/// An ordinary call ends for this one, and the provider may see that a moment later.
#[test]
fn a_full_line_is_tried_three_times() {
    let full = Line {
        room: Room::CanBeMade,
        ..line(A, HOME)
    };
    let makes_room = |why| Step::Try {
        trunk: A,
        makes_room: true,
        why,
    };
    let again = |seconds| [(seconds, begins(A, Why::TriesAgain))];
    let (mut bench, steps) = Bench::begin(desk(), &[full, line(B, HOME)]);
    // One with room comes first.
    assert_eq!(steps, [begins(B, Why::First)]);
    let first = makes_room(Why::Refused(503));
    assert_eq!(bench.hears(B, News::Refuses(503)), [first]);
    bench.until(0.1);
    assert_eq!(bench.hears(A, News::Refuses(486)), []);
    assert_eq!(bench.until(0.7), again(0.6));
    assert_eq!(bench.hears(A, News::Refuses(503)), []);
    assert_eq!(bench.until(1.3), again(1.2));
    let sentence = Step::Sentence(Why::NoneLeft);
    assert_eq!(bench.hears(A, News::Refuses(503)), [sentence]);
    // No other call ends for this one, however often the line is tried.
    bench.until(11.3);
    let next = begins(A, Why::Refused(503));
    assert_eq!(bench.hears(B, News::Refuses(503)), [next]);
    assert_eq!(bench.hears(A, News::Refuses(486)), []);
    assert_eq!(bench.until(21.2), []);

    // The number does not speak of room.
    for code in NOT_ABOUT_ROOM {
        let (mut bench, _) = Bench::begin(desk(), &[full]);
        let sentence = Step::Sentence(Why::NoneLeft);
        assert_eq!(bench.hears(A, News::Refuses(code)), [sentence], "{code}");
    }
    // There was room, because it has rung.
    let (mut bench, _) = Bench::begin(desk(), &[full]);
    bench.hears(A, News::Rings);
    let sentence = Step::Sentence(Why::NoneLeft);
    assert_eq!(bench.hears(A, News::Refuses(486)), [sentence]);
    // Nobody gives way there.
    let crowded = Line {
        room: Room::Full,
        ..full
    };
    let mut bench = Bench::trying(desk(), &[crowded]);
    assert_eq!(bench.hears(A, News::Refuses(486)), [sentence]);
}

/// The provider allows fewer calls than the site says, or counts one that is over already.
#[test]
fn a_line_that_refuses_although_it_is_free_is_tried_three_times_more() {
    let line = |trunk, office| Line {
        can_guess: true,
        ..line(trunk, office)
    };
    let makes_room = |trunk, code| Step::Try {
        trunk,
        makes_room: true,
        why: Why::Refused(code),
    };
    let sentence = Step::Sentence(Why::NoneLeft);
    // As long as another line of the office has room, nobody else's call ends. But that comes
    // before another office.
    let all = [line(A, HOME), line(B, HOME), line(C, AWAY), line(D, FAR)];
    let mut bench = Bench::trying(desk(), &all);
    let next = begins(B, Why::Refused(486));
    assert_eq!(bench.hears(A, News::Refuses(486)), [next]);
    assert_eq!(bench.hears(B, News::Refuses(486)), [makes_room(B, 486)]);
    for seconds in [0.5, 1.0] {
        assert_eq!(bench.hears(B, News::Refuses(486)), []);
        let again = begins(B, Why::TriesAgain);
        assert_eq!(bench.until(seconds), [(seconds, again)]);
    }
    let next = begins(C, Why::Refused(486));
    assert_eq!(bench.hears(B, News::Refuses(486)), [next]);
    // Of other offices, all are alike.
    let next = begins(D, Why::Refused(486));
    assert_eq!(bench.hears(C, News::Refuses(486)), [next]);
    assert_eq!(bench.hears(D, News::Refuses(600)), [makes_room(D, 600)]);
    assert_eq!(bench.hears(D, News::Refuses(404)), [sentence]);
    // One that is full would cost somebody a call as well.
    let full = Line {
        room: Room::CanBeMade,
        ..line(B, HOME)
    };
    let mut bench = Bench::trying(desk(), &[line(A, HOME), full]);
    assert_eq!(bench.hears(A, News::Refuses(486)), [makes_room(A, 486)]);

    // On two lines at most.
    let all = [line(A, HOME), line(B, HOME), line(C, HOME), line(D, AWAY)];
    let mut bench = Bench::trying(desk(), &all);
    assert_eq!(bench.until(2.0), [(2.0, begins(B, Why::Silent))]);
    let next = begins(C, Why::Refused(486));
    assert_eq!(bench.hears(A, News::Refuses(486)), [next]);
    for trunk in [B, C] {
        let steps = bench.hears(trunk, News::Refuses(503));
        assert_eq!(steps, [makes_room(trunk, 503)]);
    }
    assert_eq!(bench.hears(B, News::Refuses(404)), []);
    let next = begins(D, Why::Refused(404));
    assert_eq!(bench.hears(C, News::Refuses(404)), [next]);
    assert_eq!(bench.hears(D, News::Refuses(486)), [sentence]);

    // Only in the first round.
    let one = [line(A, HOME)];
    let mut bench = Bench::trying(desk(), &one);
    assert_eq!(bench.hears(A, News::Refuses(404)), [sentence]);
    assert_eq!(bench.until(10.0), [(10.0, begins(A, Why::NewRound))]);
    assert_eq!(bench.hears(A, News::Refuses(486)), []);
    assert_eq!(bench.until(19.0), []);

    // The number does not speak of room, or it has rung.
    for code in NOT_ABOUT_ROOM {
        let mut bench = Bench::trying(desk(), &one);
        assert_eq!(bench.hears(A, News::Refuses(code)), [sentence], "{code}");
    }
    let mut bench = Bench::trying(desk(), &one);
    bench.hears(A, News::Rings);
    assert_eq!(bench.hears(A, News::Refuses(486)), [sentence]);
}

/// Whoever hangs up and dials again finds the last call there. The provider needs a moment to see
/// that it is over, and until then nobody else's call has to end.
#[test]
fn a_line_whose_last_call_has_just_ended_is_tried_twice_more() {
    let twice_more = |bench: &mut Bench, from: f64| {
        for seconds in [from + 0.5, from + 1.0] {
            assert_eq!(bench.hears(A, News::Refuses(486)), []);
            assert_eq!(bench.until(seconds - 0.1), []);
            let again = begins(A, Why::TriesAgain);
            assert_eq!(bench.until(seconds), [(seconds, again)]);
        }
    };
    let has_ended = |can_guess| Line {
        has_just_ended: true,
        can_guess,
        ..line(A, HOME)
    };
    let sentence = Step::Sentence(Why::NoneLeft);
    let mut bench = Bench::trying(desk(), &[has_ended(false)]);
    twice_more(&mut bench, 0.0);
    assert_eq!(bench.hears(A, News::Refuses(486)), [sentence]);
    // The next round does the same once more.
    assert_eq!(bench.until(11.0), [(11.0, begins(A, Why::NewRound))]);
    twice_more(&mut bench, 11.0);
    assert_eq!(bench.hears(A, News::Refuses(486)), []);
    assert_eq!(bench.until(20.0), []);

    // If that does not help, an ordinary call ends.
    let mut bench = Bench::trying(desk(), &[has_ended(true)]);
    twice_more(&mut bench, 0.0);
    let makes_room = Step::Try {
        trunk: A,
        makes_room: true,
        why: Why::Refused(486),
    };
    assert_eq!(bench.hears(A, News::Refuses(486)), [makes_room]);
    twice_more(&mut bench, 1.0);
    assert_eq!(bench.hears(A, News::Refuses(486)), [sentence]);

    // Another line of the office does not have to wait for it, and another office does.
    for (office, is_next) in [(HOME, true), (AWAY, false)] {
        let mut bench = Bench::trying(desk(), &[has_ended(true), line(B, office)]);
        let steps = bench.hears(A, News::Refuses(486));
        let next = [begins(B, Why::Refused(486))];
        assert_eq!(steps, next[..usize::from(is_next)]);
    }

    // The number does not speak of room, or it has rung.
    for code in NOT_ABOUT_ROOM {
        let mut bench = Bench::trying(desk(), &[has_ended(true)]);
        assert_eq!(bench.hears(A, News::Refuses(code)), [sentence], "{code}");
    }
    let mut bench = Bench::trying(desk(), &[has_ended(true)]);
    bench.hears(A, News::Rings);
    assert_eq!(bench.hears(A, News::Refuses(486)), [sentence]);
}

#[test]
fn without_a_line_or_a_place_the_caller_hears_so_at_once() {
    for (caller, says) in [
        (desk(), Step::Sentence as fn(Why) -> Step),
        (app(), Step::Refuse as fn(Why) -> Step),
    ] {
        let (_, steps) = Bench::begin(caller, &[]);
        assert_eq!(steps, [says(Why::NoLine)]);
        let lines = [line(A, HOME)];
        let (_, steps) = Search::begin(caller, false, &lines, Duration::ZERO);
        assert_eq!(steps, [says(Why::NoPlace)]);
    }
    // Somebody else has hung up.
    let lines = vec![line(A, HOME)];
    let now = Duration::ZERO;
    let (search, _) = Search::begin(desk(), false, &lines, now);
    let mut bench = Bench { search, lines, now };
    assert_eq!(bench.until(29.0), []);
    bench.search.has_place = true;
    let steps = bench.search.go_on(&bench.lines, bench.now);
    assert_eq!(steps, [begins(A, Why::NewRound)]);
}

/// A new line gets its turn in the next round. One that is gone gets none, and a call that is on it
/// goes on.
#[test]
fn the_site_changes_while_lines_are_tried() {
    let mut bench = Bench::trying(desk(), &[line(A, HOME), line(B, HOME)]);
    bench.lines = vec![line(C, HOME)];
    assert_eq!(bench.until(13.9), [(4.0, Step::Sentence(Why::NoneLeft))]);
    assert!(bench.is_going(&[A]));
    assert_eq!(bench.until(14.0), [(14.0, begins(C, Why::NewRound))]);
    let expected = [Step::Connect(A), ends(C, Why::OtherAnswered)];
    assert_eq!(bench.hears(A, News::Answers), expected);
}

#[test]
fn each_reason_is_said_in_a_few_words() {
    for (why, words) in [
        (Why::Silent, "silent for 2 s"),
        (Why::DoesNotRing, "does not ring for 5 s"),
        (Why::NothingRings, "nothing rings for 10 s"),
        (Why::TooLong, "nothing rings for 15 s"),
        (Why::RingsForLong, "rings for 30 s"),
        (Why::Refused(0), "no reply at all"),
        (Why::Refused(486), "refused with 486"),
    ] {
        assert_eq!(why.to_string(), words);
    }
}
