//! What two phones that talk agree on later: to hold the call, to go on, another codec.
//!
//! 101 has called with "offer of the caller", and 102 has said "their answer". So the next offer of
//! 101 is number 1, and that of 102 is its first, number 0. With ours it is the other way round.

use super::*;

const fn t(n: u32) -> OfferId {
    OfferId { by: Side::Them, n }
}

const fn u(n: u32) -> OfferId {
    OfferId { by: Side::Us, n }
}

fn make_offer(leg: LegId, id: OfferId, like: LegId) -> Output {
    let like = Some(like);
    Output::Sound(SoundOrder::MakeOffer { leg, id, like })
}

fn make_answer(leg: LegId, id: OfferId, like: LegId) -> Output {
    let like = Some(like);
    Output::Sound(SoundOrder::MakeAnswer { leg, id, like })
}

fn take_offer(leg: LegId, id: OfferId, text: &str) -> Output {
    let sdp = sdp(text);
    Output::Sound(SoundOrder::TakeOffer { leg, id, sdp })
}

fn take_answer(leg: LegId, id: OfferId, text: &str) -> Output {
    let sdp = sdp(text);
    Output::Sound(SoundOrder::TakeAnswer { leg, id, sdp })
}

fn withdraw(leg: LegId, id: OfferId) -> Output {
    Output::Sound(SoundOrder::Withdraw { leg, id })
}

fn offer(leg: LegId, id: OfferId) -> Output {
    let sdp = sdp("ours");
    Output::Signal(SignalOrder::Offer { leg, id, sdp })
}

fn accept(leg: LegId, id: OfferId) -> Output {
    let sdp = sdp("ours");
    Output::Signal(SignalOrder::Accept { leg, id, sdp })
}

fn reject(leg: LegId, id: OfferId, why: Rejection) -> Output {
    Output::Signal(SignalOrder::Reject { leg, id, why })
}

fn answer(leg: LegId) -> Output {
    let sdp = sdp("ours");
    Output::Signal(SignalOrder::Answer {
        leg,
        shown: None,
        sdp,
    })
}

fn join(a: LegId, b: LegId) -> Output {
    Output::Sound(SoundOrder::Join { a, b })
}

const REFUSED: Rejection = Rejection::NotAcceptable;

fn crossed(milliseconds: u64) -> Rejection {
    let wait = Duration::from_millis(milliseconds);
    Rejection::Crossed { wait }
}

impl Bench {
    /// A phone makes an offer, or wants ours.
    fn offers(&mut self, leg: LegId, id: OfferId, text: Option<&str>) -> Vec<Output> {
        let sdp = text.map(sdp);
        self.signal(SignalEvent::Offered { leg, id, sdp })
    }

    fn accepts(&mut self, leg: LegId, id: OfferId, text: &str) -> Vec<Output> {
        let sdp = sdp(text);
        self.signal(SignalEvent::Accepted { leg, id, sdp })
    }

    fn rejects(&mut self, leg: LegId, id: OfferId, why: Rejection) -> Vec<Output> {
        self.signal(SignalEvent::Rejected { leg, id, why })
    }

    pub(super) fn unusable(&mut self, leg: LegId, id: OfferId) -> Vec<Output> {
        let why = Unusable::NoCommonCodec;
        self.sound(SoundEvent::Unusable { leg, id, why })
    }

    /// What the other phone has said changes nothing for this one.
    pub(super) fn no_news(&mut self, leg: LegId, id: OfferId) -> Vec<Output> {
        self.sound(SoundEvent::NoNews { leg, id })
    }

    /// Two phones talk, and nothing is open between them. Nothing will be, until one of them wants
    /// it.
    fn is_settled(&self) -> bool {
        let is_settled = self.exchange.legs.values().all(|known| {
            let Known { asks, opens, .. } = known;
            asks.is_none() && opens.is_none()
        });
        let ends = self.exchange.timers.first().unwrap().0;
        is_settled && self.exchange.legs.len() == 2 && ends > self.now + Duration::from_secs(1000)
    }

    /// 101 has made this offer, which 102 has got.
    fn told(text: &str) -> Self {
        let mut bench = Self::talking();
        let out = bench.offers(A, t(1), Some(text));
        assert_eq!(out, [take_offer(A, t(1), text), make_offer(B, u(1), A)]);
        assert_eq!(bench.ours(B, u(1)), [offer(B, u(1))]);
        bench
    }
}

#[test]
fn a_phone_wants_another_codec() {
    for (one, first, other, ours) in [(A, 1, B, 1), (B, 0, A, 0)] {
        let mut bench = Bench::talking();
        assert!(bench.is_settled());
        for (n, text) in (0..).zip(["one codec", "both", "one codec", "both"]) {
            let (theirs, ours) = (t(first + n), u(ours + n));
            let out = bench.offers(one, theirs, Some(text));
            let expected = [take_offer(one, theirs, text), make_offer(other, ours, one)];
            assert_eq!(out, expected);
            assert_eq!(bench.ours(other, ours), [offer(other, ours)]);
            // It answers the same each time, or something else.
            let said = ["fine", "fine", "well", "fine"][n as usize];
            let out = bench.accepts(other, ours, said);
            let expected = [
                take_answer(other, ours, said),
                make_answer(one, theirs, other),
            ];
            assert_eq!(out, expected);
            assert!(!bench.is_settled());
            assert_eq!(bench.ours(one, theirs), [accept(one, theirs)]);
            assert!(bench.is_settled());
            assert_eq!(bench.wait(60), []);
        }
    }
}

/// Most offers change nothing for the other phone, so that one is not asked. Many phones also say
/// the same again every few minutes, only to hear that the call is still there.
#[test]
fn a_phone_holds_the_call_and_goes_on() {
    for (one, first, other, ours) in [(A, 1, B, 1), (B, 0, A, 0)] {
        let mut bench = Bench::talking();
        for (n, text) in (0..).zip(["hold", "go on", "go on"]) {
            let (theirs, ours) = (t(first + n), u(ours + n));
            let out = bench.offers(one, theirs, Some(text));
            let expected = [take_offer(one, theirs, text), make_offer(other, ours, one)];
            assert_eq!(out, expected);
            let out = bench.no_news(other, ours);
            assert_eq!(out, [make_answer(one, theirs, other)]);
            assert!(!bench.is_settled());
            assert_eq!(bench.ours(one, theirs), [accept(one, theirs)]);
            assert!(bench.is_settled());
            assert_eq!(bench.wait(60), []);
        }
    }
}

#[test]
fn the_other_phone_does_not_want_that() {
    for why in [REFUSED, Rejection::TooOften] {
        let mut bench = Bench::told("hold");
        // The first phone gets an answer all the same, from what was agreed before.
        let out = bench.rejects(B, u(1), why);
        assert_eq!(out, [withdraw(B, u(1)), make_answer(A, t(1), B)]);
        assert_eq!(bench.ours(A, t(1)), [accept(A, t(1))]);
        assert!(bench.is_settled());

        // It is asked again when there is something new.
        let out = bench.offers(A, t(2), Some("go on"));
        let expected = [take_offer(A, t(2), "go on"), make_offer(B, u(2), A)];
        assert_eq!(out, expected);
    }
}

#[test]
fn an_offer_that_is_of_no_use_changes_nothing() {
    // Sound says so before it has made our offer.
    let mut bench = Bench::talking();
    bench.offers(A, t(1), Some("nonsense"));
    assert_eq!(bench.unusable(A, t(1)), [reject(A, t(1), REFUSED)]);
    assert_eq!(bench.ours(B, u(1)), [withdraw(B, u(1))]);
    assert!(bench.is_settled());
    // The same again gets the same answer, also if sound has nothing to tell the other phone.
    let out = bench.offers(A, t(2), Some("nonsense"));
    assert_eq!(out.len(), 2);
    assert_eq!(bench.unusable(A, t(2)), [reject(A, t(2), REFUSED)]);
    // That was about what does not count any more.
    assert_eq!(bench.no_news(B, u(2)), [make_offer(B, u(3), A)]);
    assert_eq!(bench.no_news(B, u(3)), []);
    assert!(bench.is_settled());

    // Or when it should answer. By then the other phone has heard of it, so that one has to hear
    // that all is as before.
    let mut bench = Bench::told("other codec");
    bench.accepts(B, u(1), "fine");
    let expected = [
        reject(A, t(1), REFUSED),
        // This one would have heard in its answer what the other one has said.
        make_offer(A, u(0), B),
        make_offer(B, u(2), A),
    ];
    assert_eq!(bench.unusable(A, t(1)), expected);
    assert_eq!(bench.no_news(A, u(0)), []);
    assert_eq!(bench.ours(B, u(2)), [offer(B, u(2))]);
    let out = bench.accepts(B, u(2), "fine");
    assert_eq!(out, [take_answer(B, u(2), "fine"), make_offer(A, u(1), B)]);
    assert_eq!(bench.no_news(A, u(1)), []);
    assert!(bench.is_settled());
}

#[test]
fn an_answer_that_is_of_no_use_changes_nothing() {
    let mut bench = Bench::told("hold");
    bench.accepts(B, u(1), "nonsense");
    assert_eq!(bench.unusable(B, u(1)), []);
    // Sound may have made this answer before it has looked at the one of the other phone.
    let expected = [accept(A, t(1)), make_offer(A, u(0), B)];
    assert_eq!(bench.ours(A, t(1)), expected);
    assert_eq!(bench.no_news(A, u(0)), []);
    assert!(bench.is_settled());

    // We could not even make an offer.
    let mut bench = Bench::talking();
    bench.offers(A, t(1), Some("hold"));
    assert_eq!(bench.unusable(B, u(1)), [make_answer(A, t(1), B)]);
    bench.ours(A, t(1));
    assert!(bench.is_settled());
}

/// The offer of the second phone waits, and then has its turn.
fn second_offer(bench: &mut Bench) {
    let expected = [
        accept(A, t(1)),
        take_offer(B, t(0), "hold as well"),
        make_offer(A, u(0), B),
    ];
    assert_eq!(bench.ours(A, t(1)), expected);
    assert_eq!(bench.ours(A, u(0)), [offer(A, u(0))]);
    let out = bench.accepts(A, u(0), "still on hold");
    let expected = [
        take_answer(A, u(0), "still on hold"),
        make_answer(B, t(0), A),
    ];
    assert_eq!(out, expected);
    assert_eq!(bench.ours(B, t(0)), [accept(B, t(0))]);
    assert!(bench.is_settled());
}

#[test]
fn both_phones_want_something_at_once() {
    // Before sound has made our offer.
    let mut bench = Bench::talking();
    bench.offers(A, t(1), Some("hold"));
    assert_eq!(bench.offers(B, t(0), Some("hold as well")), []);
    let out = bench.ours(B, u(1));
    assert_eq!(out, [withdraw(B, u(1)), make_answer(A, t(1), B)]);
    // Nothing is due while its offer waits.
    assert_eq!(bench.wait(0), []);
    second_offer(&mut bench);

    // Our offer was under way to signalling, which has theirs. Or the phone has turned ours away,
    // and then its own comes.
    for theirs_is_first in [true, false] {
        let mut bench = Bench::told("hold");
        if theirs_is_first {
            assert_eq!(bench.offers(B, t(0), Some("hold as well")), []);
        }
        let out = bench.rejects(B, u(1), crossed(3000));
        assert_eq!(out, [withdraw(B, u(1)), make_answer(A, t(1), B)]);
        if !theirs_is_first {
            assert_eq!(bench.offers(B, t(0), Some("hold as well")), []);
        }
        second_offer(&mut bench);
    }
}

/// The first phone was told nothing of it, and its answer goes by what was agreed before. So it has
/// to hear of it before the other one has its answer.
#[test]
fn a_phone_holds_while_the_other_one_gives_up_a_codec() {
    let mut bench = Bench::talking();
    bench.offers(A, t(1), Some("hold"));
    assert_eq!(bench.offers(B, t(0), Some("one codec")), []);
    assert_eq!(bench.no_news(B, u(1)), [make_answer(A, t(1), B)]);
    let expected = [
        accept(A, t(1)),
        take_offer(B, t(0), "one codec"),
        make_offer(A, u(0), B),
    ];
    assert_eq!(bench.ours(A, t(1)), expected);
    assert_eq!(bench.ours(A, u(0)), [offer(A, u(0))]);
    let out = bench.accepts(A, u(0), "that codec");
    let expected = [take_answer(A, u(0), "that codec"), make_answer(B, t(0), A)];
    assert_eq!(out, expected);
    assert_eq!(bench.ours(B, t(0)), [accept(B, t(0))]);
    assert!(bench.is_settled());
}

#[test]
fn an_offer_of_ours_that_has_crossed_one_is_made_again() {
    let mut bench = Bench::told("hold");
    // Signalling has refused theirs, so we do not hear of it. The first phone need not wait.
    let out = bench.rejects(B, u(1), crossed(2100));
    assert_eq!(out, [withdraw(B, u(1)), make_answer(A, t(1), B)]);
    assert_eq!(bench.ours(A, t(1)), [accept(A, t(1))]);
    assert!(!bench.is_settled());
    let due = bench.now + Duration::from_millis(2100);
    assert_eq!(bench.exchange.next_due(), Some(due));
    assert_eq!(bench.wait(2), []);
    assert_eq!(bench.wait(1), [make_offer(B, u(2), A)]);
    assert_eq!(bench.ours(B, u(2)), [offer(B, u(2))]);
    // The first phone has its answer already, so it does not know this one yet.
    let out = bench.accepts(B, u(2), "one codec");
    let expected = [take_answer(B, u(2), "one codec"), make_offer(A, u(0), B)];
    assert_eq!(out, expected);
    assert_eq!(bench.ours(A, u(0)), [offer(A, u(0))]);
    // That goes back and forth no more.
    let out = bench.accepts(A, u(0), "that codec");
    assert_eq!(out, [take_answer(A, u(0), "that codec")]);
    assert!(bench.is_settled());

    // Its answer changes nothing for the first phone.
    let mut bench = Bench::told("hold");
    bench.rejects(B, u(1), crossed(1000));
    bench.ours(A, t(1));
    assert_eq!(bench.wait(1), [make_offer(B, u(2), A)]);
    bench.ours(B, u(2));
    let out = bench.accepts(B, u(2), "fine");
    assert_eq!(out, [take_answer(B, u(2), "fine"), make_offer(A, u(0), B)]);
    assert_eq!(bench.no_news(A, u(0)), []);
    assert!(bench.is_settled());

    // Its own offer comes before ours again. Then it hears everything in our answer.
    let mut bench = Bench::told("hold");
    bench.rejects(B, u(1), crossed(4000));
    bench.ours(A, t(1));
    let out = bench.offers(B, t(0), Some("hold as well"));
    let expected = [take_offer(B, t(0), "hold as well"), make_offer(A, u(0), B)];
    assert_eq!(out, expected);
    bench.ours(A, u(0));
    bench.accepts(A, u(0), "still on hold");
    bench.ours(B, t(0));
    assert!(bench.is_settled());
}

#[test]
fn we_do_not_try_for_ever() {
    let mut bench = Bench::told("hold");
    for n in 1..5 {
        bench.rejects(B, u(n), crossed(1000));
        bench.ours(A, t(1));
        assert_eq!(bench.wait(1), [make_offer(B, u(n + 1), A)]);
        assert_eq!(bench.ours(B, u(n + 1)), [offer(B, u(n + 1))]);
    }
    assert_eq!(bench.rejects(B, u(5), crossed(1000)), [withdraw(B, u(5))]);
    assert!(bench.is_settled());

    // Something new gets as many tries as before.
    bench.offers(A, t(2), Some("go on"));
    bench.ours(B, u(6));
    bench.rejects(B, u(6), crossed(1000));
    bench.ours(A, t(2));
    assert_eq!(bench.wait(1), [make_offer(B, u(7), A)]);
}

#[test]
fn something_newer_is_told_and_not_the_old() {
    let mut bench = Bench::told("hold");
    assert_eq!(
        bench.rejects(A, t(1), Rejection::NoReply),
        [withdraw(A, t(1))]
    );
    bench.offers(A, t(2), Some("go on"));
    // The other phone has the first offer still, and only one can be open.
    let out = bench.accepts(B, u(1), "fine");
    let expected = [take_answer(B, u(1), "fine"), make_offer(B, u(2), A)];
    assert_eq!(out, expected);
    bench.ours(B, u(2));
    let out = bench.accepts(B, u(2), "fine");
    let expected = [take_answer(B, u(2), "fine"), make_answer(A, t(2), B)];
    assert_eq!(out, expected);
    bench.ours(A, t(2));
    assert!(bench.is_settled());
}

/// The phone that waits with its offer cannot get ours. It is asked all the same, or the other one
/// would never have its answer.
#[test]
fn something_newer_while_an_offer_waits() {
    for is_news in [true, false] {
        let mut bench = Bench::told("hold");
        bench.rejects(A, t(1), Rejection::NoReply);
        let out = bench.offers(A, t(2), Some("go on"));
        assert_eq!(out, [take_offer(A, t(2), "go on")]);
        assert_eq!(bench.offers(B, t(0), Some("hold as well")), []);
        let out = bench.rejects(B, u(1), crossed(3000));
        assert_eq!(out, [withdraw(B, u(1)), make_offer(B, u(2), A)]);
        let answer = make_answer(A, t(2), B);
        if is_news {
            assert_eq!(bench.ours(B, u(2)), [withdraw(B, u(2)), answer]);
        } else {
            assert_eq!(bench.no_news(B, u(2)), [answer]);
        }
        let expected = [
            accept(A, t(2)),
            take_offer(B, t(0), "hold as well"),
            make_offer(A, u(0), B),
        ];
        assert_eq!(bench.ours(A, t(2)), expected);
    }
}

/// The other phone wants something before we hear that this one did not get our answer. So sound
/// has our next round open already, and has to know which one it can go back to.
#[test]
fn an_offer_that_is_taken_back_during_the_next_round() {
    let why = Rejection::NoReply;
    let begun = || {
        let mut bench = Bench::told("one codec");
        bench.accepts(B, u(1), "fine");
        assert_eq!(bench.ours(A, t(1)), [accept(A, t(1))]);
        let out = bench.offers(B, t(0), Some("both"));
        let expected = [take_offer(B, t(0), "both"), make_offer(A, u(0), B)];
        assert_eq!(out, expected);
        bench
    };
    // The other phone hears in its answer that all is as before.
    let ends = |bench: &mut Bench| {
        assert_eq!(bench.ours(B, t(0)), [accept(B, t(0))]);
        assert!(bench.is_settled());
    };
    for agrees in [true, false] {
        let mut bench = begun();
        assert_eq!(bench.ours(A, u(0)), [offer(A, u(0))]);
        assert_eq!(bench.rejects(A, t(1), why), [withdraw(A, t(1))]);
        assert_eq!(bench.rejects(A, t(1), why), []);
        let (out, first) = if agrees {
            (bench.accepts(A, u(0), "fine"), take_answer(A, u(0), "fine"))
        } else {
            (bench.rejects(A, u(0), REFUSED), withdraw(A, u(0)))
        };
        assert_eq!(out, [first, make_answer(B, t(0), A)]);
        ends(&mut bench);
    }

    // What sound says to our next offer goes by what does not count any more. Without that, the
    // phone may well have to know what the other one wants.
    for is_news in [true, false] {
        let mut bench = begun();
        assert_eq!(bench.rejects(A, t(1), why), [withdraw(A, t(1))]);
        let again = make_offer(A, u(1), B);
        if is_news {
            assert_eq!(bench.ours(A, u(0)), [withdraw(A, u(0)), again]);
        } else {
            assert_eq!(bench.no_news(A, u(0)), [again]);
        }
        assert_eq!(bench.ours(A, u(1)), [offer(A, u(1))]);
        let out = bench.accepts(A, u(1), "fine");
        let expected = [take_answer(A, u(1), "fine"), make_answer(B, t(0), A)];
        assert_eq!(out, expected);
        ends(&mut bench);
    }

    // The other phone does not want it any more either, so ours does not even go out.
    let mut bench = begun();
    assert_eq!(bench.rejects(B, t(0), why), [withdraw(B, t(0))]);
    assert_eq!(bench.ours(A, u(0)), [withdraw(A, u(0))]);
    let out = bench.rejects(A, t(1), why);
    let expected = [
        withdraw(A, t(1)),
        make_offer(A, u(1), B),
        make_offer(B, u(2), A),
    ];
    assert_eq!(out, expected);
    assert_eq!(bench.no_news(B, u(2)), []);
    assert_eq!(bench.no_news(A, u(1)), []);
    assert!(bench.is_settled());
}

#[test]
fn a_phone_takes_back_its_offer() {
    let why = Rejection::NoReply;
    // While the other one is asked.
    let mut bench = Bench::talking();
    bench.offers(A, t(1), Some("hold"));
    assert_eq!(bench.rejects(A, t(1), why), [withdraw(A, t(1))]);
    assert_eq!(bench.ours(B, u(1)), [withdraw(B, u(1))]);
    assert!(bench.is_settled());

    // While sound makes the answer. The other phone has to hear that all is as before.
    let mut bench = Bench::told("hold");
    bench.accepts(B, u(1), "fine");
    let both_again = [
        withdraw(A, t(1)),
        // It would have heard in our answer what the other one has said.
        make_offer(A, u(0), B),
        make_offer(B, u(2), A),
    ];
    assert_eq!(bench.rejects(A, t(1), why), both_again);
    assert_eq!(bench.ours(A, t(1)), []);

    // While our answer is under way.
    let mut bench = Bench::told("hold");
    bench.accepts(B, u(1), "fine");
    bench.ours(A, t(1));
    assert_eq!(bench.rejects(A, t(1), why), both_again);
    assert_eq!(bench.no_news(A, u(0)), []);
    bench.ours(B, u(2));
    let out = bench.accepts(B, u(2), "fine");
    assert_eq!(out, [take_answer(B, u(2), "fine"), make_offer(A, u(1), B)]);
    assert_eq!(bench.no_news(A, u(1)), []);
    assert!(bench.is_settled());

    // While it waits for its turn.
    let mut bench = Bench::told("hold");
    bench.offers(B, t(0), Some("hold as well"));
    assert_eq!(bench.rejects(B, t(0), why), []);
    let out = bench.accepts(B, u(1), "fine");
    assert_eq!(out, [take_answer(B, u(1), "fine"), make_answer(A, t(1), B)]);
    bench.ours(A, t(1));
    assert!(bench.is_settled());
}

/// The other phone was never asked. But this one does not know our answer, so that round counts no
/// more than any other one.
#[test]
fn a_phone_takes_back_an_offer_that_changed_nothing() {
    type Begin = fn() -> Bench;
    let why = Rejection::NoReply;
    let lanes: [(Begin, LegId, LegId); 2] =
        [(Bench::talking, A, B), (emergency, urgent(A), urgent(B))];
    for (talking, one, other) in lanes {
        for (leg, theirs, like, ours) in [(one, 1, other, 1), (other, 0, one, 0)] {
            let mut bench = talking();
            for n in 0..3 {
                let (id, ours) = (t(theirs + n), ours + 2 * n);
                let out = bench.offers(leg, id, Some("hold"));
                let expected = [take_offer(leg, id, "hold"), make_offer(like, u(ours), leg)];
                assert_eq!(out, expected);
                let out = bench.no_news(like, u(ours));
                assert_eq!(out, [make_answer(leg, id, like)]);
                // Sound is faster than the news that the phone has taken it back.
                assert_eq!(bench.ours(leg, id), [accept(leg, id)]);
                let out = bench.rejects(leg, id, why);
                let expected = [withdraw(leg, id), make_offer(like, u(ours + 1), leg)];
                assert_eq!(out, expected);
                assert_eq!(bench.rejects(leg, id, why), []);
                assert_eq!(bench.no_news(like, u(ours + 1)), []);
                assert!(bench.is_settled());
            }
        }
    }
}

/// Our answer would have said it.
#[test]
fn a_phone_that_did_not_get_our_answer_is_told_again() {
    let mut bench = Bench::talking();
    bench.offers(B, t(0), None);
    bench.ours(B, t(0));
    let out = bench.accepts(B, t(0), "one codec");
    let expected = [take_answer(B, t(0), "one codec"), make_offer(A, u(0), B)];
    assert_eq!(out, expected);
    assert_eq!(bench.offers(A, t(1), Some("hold")), []);
    let expected = [
        withdraw(A, u(0)),
        take_offer(A, t(1), "hold"),
        make_offer(B, u(1), A),
    ];
    assert_eq!(bench.ours(A, u(0)), expected);
    bench.no_news(B, u(1));
    assert_eq!(bench.ours(A, t(1)), [accept(A, t(1))]);
    assert!(bench.is_settled());

    let expected = [
        withdraw(A, t(1)),
        make_offer(A, u(1), B),
        make_offer(B, u(2), A),
    ];
    assert_eq!(bench.rejects(A, t(1), Rejection::NoReply), expected);
    assert_eq!(bench.ours(A, u(1)), [offer(A, u(1))]);
}

#[test]
fn a_phone_wants_our_offer_during_a_call() {
    for (leg, first, other, ours) in [(A, 1, B, 1), (B, 0, A, 0)] {
        let mut bench = Bench::talking();
        let (id, next) = (t(first), t(first + 1));
        assert_eq!(bench.offers(leg, id, None), [make_offer(leg, id, other)]);
        assert_eq!(bench.ours(leg, id), [accept(leg, id)]);
        // What it answers changes nothing for the other phone.
        let out = bench.accepts(leg, id, "hold");
        let expected = [
            take_answer(leg, id, "hold"),
            make_offer(other, u(ours), leg),
        ];
        assert_eq!(out, expected);
        assert_eq!(bench.no_news(other, u(ours)), []);
        assert!(bench.is_settled());

        bench.offers(leg, next, None);
        bench.ours(leg, next);
        let out = bench.accepts(leg, next, "one codec");
        let news = u(ours + 1);
        let expected = [
            take_answer(leg, next, "one codec"),
            make_offer(other, news, leg),
        ];
        assert_eq!(out, expected);
        bench.ours(other, news);
        let out = bench.accepts(other, news, "fine");
        let expected = [
            take_answer(other, news, "fine"),
            // It has got its answer before, so it has to hear of this one.
            make_offer(leg, u(1 - ours), other),
        ];
        assert_eq!(out, expected);
        bench.ours(leg, u(1 - ours));
        let out = bench.accepts(leg, u(1 - ours), "that codec");
        assert_eq!(out, [take_answer(leg, u(1 - ours), "that codec")]);
        assert!(bench.is_settled());
    }

    // It gets none, or does not answer it.
    let mut bench = Bench::talking();
    bench.offers(A, t(1), None);
    assert_eq!(bench.unusable(A, t(1)), [reject(A, t(1), REFUSED)]);
    assert!(bench.is_settled());
    bench.offers(A, t(2), None);
    bench.ours(A, t(2));
    assert_eq!(bench.rejects(A, t(2), REFUSED), [withdraw(A, t(2))]);
    assert!(bench.is_settled());
    // What it answers is of no use.
    bench.offers(A, t(3), None);
    bench.ours(A, t(3));
    bench.accepts(A, t(3), "nonsense");
    assert_eq!(bench.unusable(A, t(3)), []);
    assert_eq!(bench.ours(B, u(1)), [withdraw(B, u(1))]);
    assert!(bench.is_settled());
}

/// One at a time, so that nobody has to think about two.
#[test]
fn an_offer_waits_until_the_other_phone_has_answered_ours() {
    let mut bench = Bench::talking();
    bench.offers(A, t(1), None);
    bench.ours(A, t(1));
    assert_eq!(bench.offers(B, t(0), Some("hold")), []);
    let out = bench.accepts(A, t(1), "one codec");
    let expected = [
        take_answer(A, t(1), "one codec"),
        take_offer(B, t(0), "hold"),
        make_offer(A, u(0), B),
    ];
    assert_eq!(out, expected);
    bench.ours(A, u(0));
    bench.accepts(A, u(0), "one codec");
    assert_eq!(bench.ours(B, t(0)), [accept(B, t(0))]);
    assert!(bench.is_settled());
}

/// 101 has called 102 or 103 without saying anything about its sound, and the phones ring.
fn late(number: &str) -> Bench {
    let mut bench = Bench::new();
    let out = orders(bench.signal(SignalEvent::Called {
        leg: A,
        record: record_of(A),
        from: Caller::Device(device("101", 1)),
        address: Where::Direct(place("101", 1).address),
        is_at_home: true,
        dialled: Dialled::parse(number).unwrap(),
        unknown: None,
        shown: None,
        sdp: None,
    }));
    assert_eq!(out[0], open(A, place("101", 1).address));
    assert_eq!(out[1], open(B, place(number, 1).address));
    assert_eq!(out[2], make_offer(B, U0, A));
    for leg in [B, C, D] {
        bench.ours(leg, U0);
    }
    bench
}

#[test]
fn a_phone_calls_and_wants_our_offer() {
    let mut bench = late("102");
    let out = bench.answer(B);
    let expected = [take_answer(B, U0, "their answer"), make_offer(A, T0, B)];
    assert_eq!(out, expected);
    assert_eq!(bench.ours(A, T0), [join(A, B), answer(A)]);
    assert_eq!(bench.signal(SignalEvent::Confirmed { leg: A }), []);
    // The other phone does not know yet what this one can do.
    let out = bench.accepts(A, T0, "what I can do");
    let expected = [take_answer(A, T0, "what I can do"), make_offer(B, u(1), A)];
    assert_eq!(out, expected);
    bench.ours(B, u(1));
    let out = bench.accepts(B, u(1), "fine");
    assert_eq!(out, [take_answer(B, u(1), "fine"), make_offer(A, u(0), B)]);
    assert_eq!(bench.no_news(A, u(0)), []);
    assert!(bench.is_settled());
    let out = bench.offers(A, t(1), Some("hold"));
    let expected = [take_offer(A, t(1), "hold"), make_offer(B, u(2), A)];
    assert_eq!(out, expected);

    // Without an answer in the end, or with a bad one, nobody can hear anybody.
    let over = [
        end(A, Cause::NoCodec),
        close(A),
        end(B, Cause::NoCodec),
        close(B),
    ];
    // Its last message has come, and had no answer in it.
    let mut bench = late("102");
    bench.answer(B);
    bench.ours(A, T0);
    assert_eq!(bench.signal(SignalEvent::Confirmed { leg: A }), []);
    let out = orders(bench.rejects(A, T0, REFUSED));
    assert_eq!(out[0], withdraw(A, T0));
    assert_eq!(out[1..], over);
    assert!(bench.is_empty());

    let mut bench = late("102");
    bench.answer(B);
    bench.ours(A, T0);
    bench.accepts(A, T0, "nonsense");
    assert_eq!(orders(bench.unusable(A, T0)), over);
    assert!(bench.is_empty());
}

#[test]
fn an_offer_that_nobody_has_ordered_is_not_used() {
    let mut bench = late("102");
    assert_eq!(bench.ours(A, T0), []);
    let out = bench.answer(B);
    let expected = [take_answer(B, U0, "their answer"), make_offer(A, T0, B)];
    assert_eq!(out, expected);
}

/// Sound makes one offer in a round. So the next phone has to do with what was made for the first.
#[test]
fn a_phone_that_wants_our_offer_calls_several_and_one_is_of_no_use() {
    let mut bench = late("103");
    bench.answer(C);
    let expected = [end(C, Cause::NoCodec), close(C)];
    assert_eq!(bench.unusable(C, U0), expected);
    assert_eq!(bench.ours(A, T0), []);
    let out = bench.answer(D);
    let expected = [
        take_answer(D, U0, "their answer"),
        join(A, D),
        answer(A),
        end(B, Cause::AnsweredElsewhere),
        close(B),
    ];
    assert_eq!(out, expected);
    let out = bench.accepts(A, T0, "what I can do");
    let expected = [
        take_answer(A, T0, "what I can do"),
        // It has not heard what the phone can do that talks now.
        make_offer(A, u(0), D),
        make_offer(D, u(1), A),
    ];
    assert_eq!(out, expected);
    bench.ours(A, u(0));
    bench.ours(D, u(1));
    let out = bench.accepts(D, u(1), "their answer");
    assert_eq!(out, [take_answer(D, u(1), "their answer")]);
    let out = bench.accepts(A, u(0), "what I can do");
    let expected = [
        take_answer(A, u(0), "what I can do"),
        make_offer(A, u(1), D),
    ];
    assert_eq!(out, expected);
    assert_eq!(bench.no_news(A, u(1)), []);
    assert!(bench.is_settled());
}

#[test]
fn a_phone_wants_something_before_the_caller_knows_that_it_has_answered() {
    let mut bench = Bench::ringing("102");
    bench.answer(B);
    assert_eq!(bench.offers(B, t(0), Some("hold")), []);
    let expected = [
        join(A, B),
        answer(A),
        take_offer(B, t(0), "hold"),
        make_offer(A, u(0), B),
    ];
    assert_eq!(bench.ours(A, T0), expected);
}

#[test]
fn a_round_without_an_answer_comes_to_an_end() {
    // Sound never makes our offer.
    let mut bench = Bench::talking();
    bench.offers(A, t(1), Some("hold"));
    assert_eq!(bench.wait(99), []);
    let out = bench.wait(1);
    let expected = [
        withdraw(A, t(1)),
        reject(A, t(1), Rejection::NoReply),
        withdraw(B, u(1)),
        make_offer(B, u(2), A),
    ];
    assert_eq!(out, expected);
    assert_eq!(bench.wait(100), [withdraw(B, u(2))]);
    assert!(bench.is_settled());

    // The phone never answers it, and signalling does not say so.
    let mut bench = Bench::told("hold");
    bench.wait(50);
    // The offer of the other phone waits all that time.
    assert_eq!(bench.offers(B, t(0), Some("hold as well")), []);
    let out = bench.wait(50);
    let expected = [
        withdraw(A, t(1)),
        reject(A, t(1), Rejection::NoReply),
        withdraw(B, u(1)),
        take_offer(B, t(0), "hold as well"),
        make_offer(A, u(0), B),
    ];
    assert_eq!(out, expected);

    // The phone never answers the offer that it wanted.
    let mut bench = Bench::talking();
    bench.offers(A, t(1), None);
    bench.ours(A, t(1));
    assert_eq!(bench.wait(100), [withdraw(A, t(1))]);
    assert!(bench.is_settled());
    // What comes later is not taken any more.
    assert_eq!(bench.accepts(A, t(1), "hold"), []);
    assert_eq!(bench.rejects(A, t(1), REFUSED), []);

    // The same in its first round.
    let mut bench = late("102");
    bench.answer(B);
    bench.ours(A, T0);
    let out = bench.wait(100);
    assert_eq!(bench.record(&out).3, Cause::NoCodec);
    assert!(bench.is_empty());
}

#[test]
fn a_call_that_ends_during_a_round_leaves_nothing() {
    for leg in [A, B] {
        let mut bench = Bench::told("hold");
        bench.offers(B, t(0), Some("hold as well"));
        let out = orders(bench.gone(leg, Gone::HungUp));
        assert_eq!(out.len(), 3, "{out:?}");
        assert!(bench.is_empty());
        assert_eq!(bench.accepts(B, u(1), "fine"), []);
        assert_eq!(bench.rejects(B, u(1), REFUSED), []);
        assert_eq!(bench.ours(A, t(1)), []);
        assert_eq!(bench.unusable(A, t(1)), []);
        assert_eq!(bench.no_news(B, u(1)), []);
        assert_eq!(bench.offers(A, t(2), Some("go on")), []);
    }
}

#[test]
fn a_phone_with_two_offers_at_once_gets_one() {
    let mut bench = Bench::told("hold");
    bench.offers(B, t(0), Some("hold as well"));
    let out = bench.offers(B, t(1), Some("and again"));
    assert_eq!(out, [reject(B, t(1), Rejection::TooOften)]);
}

#[test]
fn what_belongs_to_no_round_changes_nothing() {
    let mut bench = Bench::told("hold");
    for (leg, id) in [
        (A, t(0)),
        (A, t(2)),
        (A, u(0)),
        (B, t(0)),
        (B, u(0)),
        (B, u(2)),
    ] {
        assert_eq!(bench.ours(leg, id), []);
        assert_eq!(bench.no_news(leg, id), []);
        assert_eq!(bench.accepts(leg, id, "fine"), []);
        assert_eq!(bench.rejects(leg, id, REFUSED), []);
    }
    // Sound has made it already, and nobody has asked for the other one yet.
    for (leg, id) in [(B, u(1)), (A, t(1))] {
        assert_eq!(bench.ours(leg, id), []);
        assert_eq!(bench.no_news(leg, id), []);
    }
    assert_eq!(bench.accepts(A, t(1), "fine"), []);
    let out = bench.accepts(B, u(1), "fine");
    assert_eq!(out, [take_answer(B, u(1), "fine"), make_answer(A, t(1), B)]);
    assert_eq!(bench.accepts(B, u(1), "fine"), []);
}

const fn urgent(leg: LegId) -> LegId {
    let LegId { maker, n, .. } = leg;
    let lane = Lane::Emergency;
    LegId { maker, lane, n }
}

/// 101 talks with 102 in the lane for emergency calls, as it will be with a call to 000.
fn emergency() -> Bench {
    let (a, b) = (urgent(A), urgent(B));
    let mut bench = Bench::new();
    bench.call_from(a, Caller::Device(device("101", 1)), "102");
    bench.ours(b, U0);
    bench.answer(b);
    bench.ours(a, T0);
    bench
}

/// When a step breaks in signalling, a call for help that is connected stays, and all we hear is a
/// no.
#[test]
fn a_no_does_not_end_a_call_for_help_that_is_connected() {
    let (a, b) = (urgent(A), urgent(B));
    let whys = [
        REFUSED,
        Rejection::NoReply,
        Rejection::TooOften,
        crossed(10),
    ];
    for why in whys {
        let is_up = |bench: &Bench, out: Vec<Output>| {
            let is_end = |out: &Output| matches!(out, Output::Signal(SignalOrder::End { .. }));
            !out.iter().any(is_end) && bench.exchange.legs.len() == 2
        };
        // To what began the call.
        let mut bench = emergency();
        for (leg, id) in [(a, T0), (b, U0)] {
            assert_eq!(bench.rejects(leg, id, why), []);
        }
        assert!(bench.is_settled());

        // To what the phone wants, and what we tell the other one, before that has an answer and
        // after it, and more than once.
        for n in 1..4 {
            bench.offers(a, t(n), Some("hold"));
            let out = bench.rejects(a, t(n), why);
            assert!(is_up(&bench, out), "{why:?}");
        }
        for n in 4..7 {
            bench.offers(a, t(n), Some("go on"));
            for ours in 0..10 {
                bench.ours(b, u(ours));
                let out = bench.rejects(b, u(ours), why);
                assert!(is_up(&bench, out), "{why:?}");
                bench.now += Duration::from_millis(10);
                bench.handle(Input::Due);
            }
            bench.ours(a, t(n));
            for _ in 0..2 {
                let out = bench.rejects(a, t(n), why);
                assert!(is_up(&bench, out), "{why:?}");
            }
        }
        assert_eq!(orders(bench.gone(a, Gone::HungUp)).len(), 3);
        assert!(bench.is_empty());
    }
}

/// RFC 3261, 14.1: the call of that phone is over. But a call for help stays, and the phone that
/// wanted something gets an answer, as after any other no.
#[test]
fn a_phone_that_does_not_reply_any_more() {
    let why = Rejection::NoReply;
    let mut bench = Bench::told("hold");
    let all = |why| [end(A, why), close(A), end(B, why), close(B)];
    assert_eq!(orders(bench.rejects(B, u(1), why)), all(Cause::Broken));
    assert!(bench.is_empty());

    let (a, b) = (urgent(A), urgent(B));
    let mut bench = emergency();
    bench.offers(a, t(1), Some("hold"));
    bench.ours(b, u(1));
    let out = bench.rejects(b, u(1), why);
    assert_eq!(out, [withdraw(b, u(1)), make_answer(a, t(1), b)]);
    assert_eq!(bench.ours(a, t(1)), [accept(a, t(1))]);
    assert!(bench.is_settled());
}

#[test]
fn an_emergency_call_that_breaks_during_a_round() {
    let (a, b) = (urgent(A), urgent(B));
    let talking = emergency;
    // The offer itself breaks it. The phone gets an answer, and keeps what it had.
    for place in 0..4 {
        let mut bench = talking();
        bench.exchange.fuse = Some(place);
        let out = bench.offers(a, t(1), Some("hold"));
        assert_eq!(out, [reject(a, t(1), REFUSED)]);
        assert_eq!(bench.exchange.legs.len(), 2);
        assert_eq!(bench.offers(b, t(0), None), [reject(b, t(0), REFUSED)]);
    }
    // The phone takes its offer back, and that breaks it. Then nobody waits for an answer.
    let mut bench = talking();
    bench.offers(a, t(1), None);
    bench.exchange.fuse = Some(0);
    let out = bench.rejects(a, t(1), Rejection::NoReply);
    assert_eq!(out, [withdraw(a, t(1))]);
    // Something later does. Sound has both rounds open.
    let mut bench = talking();
    bench.offers(a, t(1), Some("hold"));
    bench.exchange.fuse = Some(0);
    let out = bench.ours(b, u(1));
    let expected = [
        reject(a, t(1), REFUSED),
        withdraw(a, t(1)),
        withdraw(b, u(1)),
    ];
    assert_eq!(out, expected);
    assert_eq!(bench.accepts(b, u(1), "fine"), []);
    assert_eq!(orders(bench.gone(a, Gone::HungUp)).len(), 3);
    assert!(bench.is_empty());
}

#[test]
fn a_thousand_rounds() {
    let mut bench = Bench::talking();
    for n in 0..1000 {
        let text = if n % 2 == 0 { "hold" } else { "go on" };
        for (one, first, other, ours) in [(A, 1, B, 1), (B, 0, A, 0)] {
            let (theirs, ours) = (t(first + n), u(ours + n));
            bench.offers(one, theirs, Some(text));
            assert_eq!(bench.ours(other, ours), [offer(other, ours)]);
            bench.accepts(other, ours, "fine");
            assert_eq!(bench.ours(one, theirs), [accept(one, theirs)]);
        }
    }
    assert!(bench.is_settled());
    assert_eq!(orders(bench.gone(A, Gone::HungUp)).len(), 3);
    assert!(bench.is_empty());
}
