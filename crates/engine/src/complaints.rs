//! Keeps a flood of problems from becoming a flood of log lines, or a line that nobody can read or
//! that says too much.

use std::{
    fmt::{self, Debug, Display},
    time::Duration,
};

use types::DeviceId;

const COMPLAIN_EVERY: Duration = Duration::from_secs(10);
/// So many names are in one line at most.
const NAMES: usize = 10;

/// For one kind of problem.
#[derive(Debug, Default)]
pub struct Complaints {
    last: Option<Duration>,
    unsaid: u64,
}

impl Complaints {
    /// Counts one more. If it is time to say it, gives how many were not said since the last time.
    pub fn add(&mut self, since_start: Duration) -> Option<u64> {
        let is_early = |last: Duration| since_start.saturating_sub(last) < COMPLAIN_EVERY;
        if self.last.is_some_and(is_early) {
            self.unsaid = self.unsaid.saturating_add(1);
            return None;
        }
        self.last = Some(since_start);
        Some(std::mem::take(&mut self.unsaid))
    }
}

/// The first ones of these, and how many more there are.
pub fn first_names(names: impl IntoIterator<Item = impl Display>) -> String {
    first_few(NAMES, names)
}

/// The same for names that are long.
pub fn first_few(most: usize, names: impl IntoIterator<Item = impl Display>) -> String {
    let mut names = names.into_iter();
    let first = names.by_ref().take(most).map(|name| name.to_string());
    let mut text = first.collect::<Vec<_>>().join(", ");
    let more = names.count();
    if more > 0 {
        text.push_str(&format!(" and {more} more"));
    }
    text
}

/// Whatever this is, shown with only the beginning of each name of a phone. That is half a secret,
/// and whoever reads the log need not know it. It goes by the form, because the phone can be gone.
pub struct Discreet<T>(pub T);

impl<T: Debug> Debug for Discreet<T> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_cut(&format!("{:?}", self.0), out)
    }
}

impl<T: Display> Display for Discreet<T> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_cut(&self.0.to_string(), out)
    }
}

fn write_cut(text: &str, out: &mut fmt::Formatter<'_>) -> fmt::Result {
    for piece in text.split_inclusive(|c: char| !c.is_ascii_alphanumeric()) {
        let word = piece.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
        match piece.split_at_checked(4) {
            Some((beginning, _)) if DeviceId::parse(word).is_ok() => {
                let rest = piece.strip_prefix(word).unwrap_or_default();
                write!(out, "{beginning}...{rest}")?;
            }
            _ => out.write_str(piece)?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn of_the_name_of_a_phone_only_the_beginning_is_shown() {
        let show = |text: &str| {
            let shown = format!("{:?}", Discreet(text));
            shown.trim_matches('"').to_owned()
        };
        let phone = "d3f9c2a81b7e4d605";
        assert_eq!(show(phone), "d3f9...");
        assert_eq!(show(&format!("{phone}, {phone}")), "d3f9..., d3f9...");
        let uri = format!("<sip:{phone}@192.168.1.5:5060>é{phone}é");
        assert_eq!(show(&uri), "<sip:d3f9...@192.168.1.5:5060>éd3f9...é");
        // Whatever else is as long as that or longer, such as the name of a record.
        let others = ["", "é", "d3f9", "5f0c6d1e2b3a4978", "e3f9c2a81b7e4d605"];
        for other in others {
            assert_eq!(show(other), other);
        }
        for other in [format!("{phone}0"), format!("5f0c{phone}")] {
            assert_eq!(show(&other), other);
        }
        let phone = DeviceId::parse(phone).unwrap();
        assert_eq!(format!("{:?}", Discreet(&phone)), r#"DeviceId("d3f9...")"#);
        let row = format!("device {phone}: Wrong.");
        assert_eq!(Discreet(row).to_string(), "device d3f9...: Wrong.");
    }

    #[test]
    fn a_line_has_room_for_ten_names() {
        assert_eq!(first_names([0; 0]), "");
        assert_eq!(first_names([201]), "201");
        assert_eq!(first_names(1..=10), "1, 2, 3, 4, 5, 6, 7, 8, 9, 10");
        assert_eq!(
            first_names(1..=500),
            "1, 2, 3, 4, 5, 6, 7, 8, 9, 10 and 490 more"
        );
        assert_eq!(first_few(2, ["one", "two"]), "one, two");
        assert_eq!(first_few(2, ["one", "two", "three"]), "one, two and 1 more");
    }

    #[test]
    fn says_the_first_and_then_one_in_ten_seconds_with_a_count() {
        let mut complaints = Complaints::default();
        let mut at = |milliseconds| complaints.add(Duration::from_millis(milliseconds));
        assert_eq!(at(5), Some(0));
        assert_eq!(at(6), None);
        assert_eq!(at(10_004), None);
        assert_eq!(at(10_005), Some(2));
        assert_eq!(at(20_005), Some(0));
    }
}
