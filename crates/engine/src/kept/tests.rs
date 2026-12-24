use std::time::Instant;

use tempfile::TempDir;
use types::Repeatable;

use super::*;
use crate::{
    files::{Folder, made_up::MadeUp},
    test_support::{LONG, site},
};

const CURRENT: &str = "sites/1/current.json";
const PREVIOUS: &str = "sites/1/previous.json";
const DAY: u64 = 24 * 60 * 60;

fn at(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// The first office shows the revision as well, also in the small one.
fn numbered(revision: u64) -> Arc<Site> {
    let mut site = site();
    site.revision = revision;
    site.offices[0].name = types::DisplayName::parse(&format!("Office {revision}")).unwrap();
    Arc::new(site)
}

/// With what the last engine has left on this disk.
fn start(files: &MadeUp) -> (Kept<MadeUp>, Option<Arc<Site>>) {
    let mut kept = Kept::open(files.clone());
    let site = kept.choose();
    (kept, site)
}

/// What the next start would find: a revision, or the one that the small site was made of.
fn found(files: &MadeUp) -> Option<(u64, String)> {
    let site = start(files).1?;
    Some((site.revision, site.offices[0].name.to_string()))
}

fn whole(revision: u64) -> Option<(u64, String)> {
    Some((revision, format!("Office {revision}")))
}

fn only_small(revision: u64) -> Option<(u64, String)> {
    Some((0, format!("Office {revision}")))
}

/// Twice is broken as well.
fn break_file(files: &MadeUp, path: &str) {
    files.damage(path, |bytes| bytes.push(b' '));
}

#[test]
fn a_site_is_there_after_a_restart() {
    let files = MadeUp::default();
    let (mut kept, site) = start(&files);
    assert!(site.is_none() && kept.saved().is_none());
    let new = numbered(3);
    kept.uses(at(5), Arc::clone(&new));
    assert!(Arc::ptr_eq(kept.saved().unwrap(), &new));

    let (kept, site) = start(&files);
    let site = site.unwrap();
    assert_eq!(site, new);
    assert!(Arc::ptr_eq(kept.saved().unwrap(), &site));
}

/// Two changes at once must not leave two bad ones.
#[test]
fn only_a_site_that_has_run_for_a_minute_becomes_the_previous_one() {
    let files = MadeUp::default();
    let previous = |files: &MadeUp| {
        let files = files.power_cut(&mut Repeatable::new(1));
        assert_ne!(found(&files), None);
        break_file(&files, CURRENT);
        found(&files)
    };
    let (mut kept, _) = start(&files);
    kept.uses(at(5), numbered(1));
    kept.uses(at(10), numbered(2));
    // There is none before it, only the small one of the first.
    assert_eq!(previous(&files), only_small(1));
    assert_eq!(kept.next_due(), Some(at(70)));
    kept.due(at(69));
    kept.uses(at(69), numbered(3));
    assert_eq!(previous(&files), only_small(1));
    kept.due(at(129));
    kept.uses(at(130), numbered(4));
    assert_eq!(previous(&files), whole(3));
    kept.uses(at(140), numbered(5));
    kept.uses(at(150), numbered(6));
    assert_eq!(found(&files), whole(6));
    assert_eq!(previous(&files), whole(3));

    // The next engine knows which one was good.
    kept.due(at(210));
    let (mut kept, _) = start(&files);
    kept.uses(at(1), numbered(7));
    assert_eq!(previous(&files), whole(6));
    // The same one again must not push out the one before it.
    kept.due(at(61));
    kept.uses(at(70), numbered(7));
    assert_eq!(previous(&files), whole(6));

    // What was in use after a fault is a good one as well.
    break_file(&files, CURRENT);
    let (mut kept, _) = start(&files);
    kept.due(at(60));
    kept.uses(at(70), numbered(8));
    assert_eq!(found(&files), whole(8));
    assert_eq!(previous(&files), whole(6));
}

/// It must not have the fault of a site that nobody has tried for long.
#[test]
fn the_small_site_is_made_of_one_that_has_run_for_a_minute() {
    let files = MadeUp::default();
    let small = |files: &MadeUp| {
        let files = files.power_cut(&mut Repeatable::new(1));
        for path in [CURRENT, PREVIOUS] {
            if files.all().iter().any(|file| file == path) {
                break_file(&files, path);
            }
        }
        let (kept, site) = start(&files);
        // The next start would find it again.
        assert_eq!(kept.saved(), site.as_ref());
        assert!(site.is_none_or(|site| site.extensions.iter().all(|it| it.devices.is_empty())));
        found(&files)
    };
    let (mut kept, _) = start(&files);
    let mut without_lines = site();
    without_lines.trunks.clear();
    without_lines.numbers.clear();
    without_lines.emergency.clear();
    without_lines
        .extensions
        .iter_mut()
        .for_each(|it| it.shows = None);
    let without_lines = Arc::new(without_lines);
    kept.uses(at(0), Arc::clone(&without_lines));
    kept.due(at(60));
    assert_eq!(small(&files), None);
    // Any is better than none.
    kept.uses(at(100), numbered(2));
    assert_eq!(small(&files), only_small(2));
    kept.uses(at(110), numbered(3));
    kept.due(at(169));
    assert_eq!(small(&files), only_small(2));
    kept.due(at(170));
    assert_eq!(small(&files), only_small(3));
    // An old way to help is better than none.
    kept.uses(at(200), without_lines);
    kept.due(at(260));
    assert_eq!(small(&files), only_small(3));

    // One that cannot be read is none.
    break_file(&files, EMERGENCY);
    kept.uses(at(300), numbered(4));
    assert_eq!(small(&files), only_small(4));

    // While it is itself in use, no smaller one is made of it, and it takes the place of no site.
    for path in [CURRENT, PREVIOUS] {
        break_file(&files, path);
    }
    let (mut kept, site) = start(&files);
    assert_eq!(site.unwrap().revision, 0);
    let steps = files.steps();
    kept.due(at(60));
    assert_eq!(files.steps(), steps);
    kept.uses(at(70), numbered(5));
    assert_eq!(found(&files), whole(5));
    assert_eq!(small(&files), only_small(4));
}

/// The power fails before each step in turn.
#[test]
fn after_a_power_cut_there_is_always_a_whole_site() {
    let mut random = Repeatable::new(2);
    let begin = || {
        let files = MadeUp::default();
        let (mut kept, _) = start(&files);
        kept.uses(at(0), numbered(1));
        kept.due(at(60));
        (files, kept)
    };
    let (files, mut kept) = begin();
    let before = files.steps();
    kept.uses(at(100), numbered(2));
    let steps = files.steps() - before;
    let mut had = [0; 2];
    for step in 0..=steps {
        for _ in 0..50 {
            let (files, mut kept) = begin();
            files.fail(step..usize::MAX);
            kept.uses(at(100), numbered(2));
            let is_saved = kept.saved().is_some();

            let files = files.power_cut(&mut random);
            let (mut kept, site) = start(&files);
            let revision = site.unwrap().revision;
            assert!([1, 2].contains(&revision), "{revision}");
            assert!(revision == 2 || !is_saved, "it said that it was saved");
            had[usize::from(revision == 2)] += 1;
            // Of the two, the good one is always there.
            if files.all().iter().any(|path| path == CURRENT) {
                break_file(&files, CURRENT);
            }
            let small = if revision == 2 {
                whole(1)
            } else {
                only_small(1)
            };
            assert!([small, whole(1)].contains(&found(&files)));

            kept.uses(at(5), numbered(3));
            assert!(kept.saved().is_some());
            assert_eq!(found(&files.power_cut(&mut random)), whole(3));
        }
    }
    assert!(had.iter().all(|times| *times > 50), "{had:?}");
}

/// It says that nothing is saved, goes on, and does it later.
#[test]
fn a_disk_that_is_full_for_a_while_gets_everything_afterwards() {
    let files = MadeUp::default();
    let (mut kept, _) = start(&files);
    kept.uses(at(0), numbered(1));
    kept.due(at(60));
    files.fail(0..usize::MAX);
    kept.uses(at(100), numbered(2));
    assert!(kept.saved().is_none());
    assert_eq!(found(&files), whole(1));
    assert_eq!(kept.next_due(), Some(at(110)));
    let steps = files.steps();
    kept.due(at(109));
    assert_eq!(files.steps(), steps);
    for time in [110, 120, 160, 170] {
        kept.due(at(time));
        assert!(kept.saved().is_none());
        assert_eq!(kept.next_due(), Some(at(time + 10)));
    }
    files.fail(0..0);
    kept.due(at(180));
    assert_eq!(kept.saved(), Some(&numbered(2)));
    // By then it had run for a minute.
    kept.uses(at(190), numbered(3));
    break_file(&files, CURRENT);
    assert_eq!(found(&files), whole(2));
}

/// Such as one that a newer check does not allow any more.
#[test]
fn a_site_that_breaks_a_rule_is_not_used() {
    let files = MadeUp::default();
    let (mut kept, _) = start(&files);
    kept.uses(at(0), numbered(1));
    kept.due(at(60));
    let mut broken = site();
    broken.emergency[0].trunk = types::TrunkId(9);
    files::replace_json(&files, CURRENT, &broken).unwrap();
    assert_eq!(found(&files), only_small(1));
    files::replace(&files, CURRENT, b"{}").unwrap();
    assert_eq!(found(&files), only_small(1));
    files::replace(&files, RECORD, b"\"nonsense\"").unwrap();
    files::replace_json(&files, CURRENT, &*numbered(2)).unwrap();
    assert_eq!(found(&files), whole(2));
}

/// As much of everything as the rules allow, on a real disk.
#[test]
fn the_largest_site_is_saved_and_found_again() {
    let folder = TempDir::new().unwrap();
    let open = || Kept::open(Folder::open(folder.path()).unwrap());
    let largest = ::link::sample::largest();
    let mut before = largest.clone();
    before.revision -= 1;
    let largest = Arc::new(largest);

    let mut kept = open();
    kept.uses(at(0), Arc::new(before));
    kept.due(at(60));
    let start = Instant::now();
    kept.uses(at(70), Arc::clone(&largest));
    let to_save = start.elapsed();
    kept.due(at(130));
    drop(kept);

    let mut kept = open();
    let start = Instant::now();
    assert_eq!(kept.choose(), Some(largest));
    let to_find = start.elapsed();
    let sizes = [CURRENT, PREVIOUS, EMERGENCY].map(|path| {
        let file = std::fs::metadata(folder.path().join(path)).unwrap();
        usize::try_from(file.len()).unwrap()
    });
    println!("{sizes:?} bytes, saved in {to_save:?}, found in {to_find:?}");
    assert!(sizes.into_iter().all(|size| size < limits::APPLY_BYTES));
    assert!(to_save.max(to_find) < LONG);
}

/// Until then, an older engine can come back and find its own.
#[test]
fn sites_of_another_format_go_after_a_day() {
    let files = MadeUp::default();
    let theirs = [
        "sites/0/current.json",
        "sites/2/current.json",
        "sites/2/previous.json.new",
        "sites/3/notes.txt",
        "sites/3/previous.json",
        "sites/copy/current.json",
    ];
    for path in theirs {
        files::replace(&files, path, b"theirs").unwrap();
    }
    let has = |path: &str| files.all().iter().any(|file| file == path);
    let (mut kept, _) = start(&files);
    // Without a site of this format, they are all there is.
    kept.due(at(2 * DAY));
    kept.uses(at(3 * DAY), numbered(1));
    kept.due(at(4 * DAY - 1));
    assert!(theirs.into_iter().all(has));
    assert_eq!(kept.next_due(), Some(at(4 * DAY)));
    kept.due(at(4 * DAY));
    assert_eq!(kept.next_due(), None);
    for gone in ["sites/0", "sites/2", "sites/3/previous.json"] {
        assert!(!has(gone), "{gone}");
    }
    // Nobody deletes what we did not write.
    for stays in ["sites/3/notes.txt", "sites/copy/current.json", CURRENT] {
        assert!(has(stays), "{stays}");
    }
}
