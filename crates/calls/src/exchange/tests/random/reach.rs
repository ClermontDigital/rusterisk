//! A call for help whose ends come and go at any moment.

use super::{
    super::reach::{Ends, Is, Sends, Stage, is},
    *,
};

fn how() -> impl Strategy<Value = Is> {
    let sends = prop_oneof![
        4 => Just(Sends::Nothing),
        1 => Just(Sends::Reports),
        1 => Just(Sends::Sound),
    ];
    let says = prop_oneof![
        3 => Just(Presence::Mute),
        3 => Just(Presence::Gone),
        1 => Just(Presence::Replied),
        1 => Just(Presence::Outside),
    ];
    (sends, says).prop_map(|(sends, says)| is(sends, says))
}

proptest! {
    #![proptest_config(at_least(300))]

    /// `Ends` looks after every step whether somebody was there.
    #[test]
    fn a_call_for_help_ends_by_itself_if_nobody_could_be_reached_and_only_then(
        stage in prop::sample::select(vec![
            Stage::Rings,
            Stage::Talks,
            Stage::TalksToNobody,
            Stage::HasBroken,
        ]),
        times in prop::collection::vec((any::<Index>(), how(), 0..500_000_u64), 1..40),
    ) {
        let mut ends = Ends::new(stage);
        for (end, how, milliseconds) in times {
            ends.becomes(end.index(ends.count()), how);
            ends.pass(Duration::from_millis(milliseconds));
            if ends.is_over() {
                break;
            }
        }
    }
}
