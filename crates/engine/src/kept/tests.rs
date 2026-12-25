use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Instant,
};

use tempfile::TempDir;
use types::{Registration, Repeatable};

use super::*;
use crate::{
    files::{
        Folder,
        made_up::{MadeUp, any},
    },
    test_support::{LONG, RELEASE, log_of, sent, site},
};

const CURRENT: &str = "sites/1/current.json";
const PREVIOUS: &str = "sites/1/previous.json";
const EMERGENCY: &str = "sites/1/emergency.json";
const DAY: u64 = 24 * 60 * 60;

impl Kept<MadeUp> {
    fn has_no_list(&self) -> bool {
        self.in_use.as_ref().is_some_and(|it| it.has_no_list)
    }
}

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

/// The server has just sent it.
fn new_site(revision: u64) -> Chosen {
    sent(numbered(revision))
}

/// With what the last engine has left on this disk. The machine has started again as well, so
/// nobody can blame that engine for anything.
fn start(files: &MadeUp) -> (Kept<MadeUp>, Option<Arc<Site>>) {
    static MACHINES: AtomicUsize = AtomicUsize::new(0);
    let machine = MACHINES.fetch_add(1, Ordering::Relaxed);
    start_on(&format!("another {machine}"), files)
}

/// On the same machine, the last engine has failed, unless it was asked to end or has run for a
/// minute.
fn start_on(machine: &str, files: &MadeUp) -> (Kept<MadeUp>, Option<Arc<Site>>) {
    let mut kept = Kept::open(files.clone(), Some(machine.into()), RELEASE, now(0));
    let site = kept.choose();
    (kept, site)
}

/// Starts again and again, and fails each time, until this is so.
fn fail_until(
    files: &MadeUp,
    is_so: impl Fn(&Kept<MadeUp>, Option<&Site>) -> bool,
) -> Kept<MadeUp> {
    let mut starts = (0..20).map(|_| start_on("this", files));
    let start = starts.find(|(kept, site)| is_so(kept, site.as_deref()));
    start.expect("it never comes to that").0
}

/// Another disk with the same on it.
fn copy(files: &MadeUp) -> MadeUp {
    files.power_cut(&mut Repeatable::new(1))
}

/// How much there is of a site, and the revision of the one that it was made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Told {
    Whole(u64),
    Cut(u64),
    Small(u64),
}

fn told(site: Option<Arc<Site>>) -> Option<Told> {
    let site = site?;
    let name = site.offices[0].name.to_string();
    let made_of = name.strip_prefix("Office ").unwrap().parse().unwrap();
    // It says so itself.
    let is_whole = site.revision != 0;
    assert!(!is_whole || site.revision == made_of);
    let mut devices = site.extensions.iter().flat_map(|it| &it.devices);
    let has_apps = devices.any(|it| it.kind != types::DeviceKind::Desk);
    assert_eq!(has_apps, is_whole);
    Some(match is_whole {
        true => Told::Whole(made_of),
        false if is_small(&site) => Told::Small(made_of),
        false => Told::Cut(made_of),
    })
}

fn is_small(site: &Site) -> bool {
    site.groups.is_empty()
}

fn told_of(chosen: Option<&Chosen>) -> Option<Told> {
    told(chosen.map(|it| Arc::clone(it.site())))
}

/// What the next start would find.
fn found(files: &MadeUp) -> Option<Told> {
    told(start(&copy(files)).1)
}

fn whole(revision: u64) -> Option<Told> {
    Some(Told::Whole(revision))
}

fn cut(revision: u64) -> Option<Told> {
    Some(Told::Cut(revision))
}

fn only_small(revision: u64) -> Option<Told> {
    Some(Told::Small(revision))
}

fn phones_of(site: &Site) -> Vec<String> {
    let devices = site.extensions.iter().flat_map(|it| &it.devices);
    devices.map(|device| device.id.to_string()).collect()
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
    kept.uses(at(5), sent(Arc::clone(&new)));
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
    kept.uses(at(5), new_site(1));
    kept.uses(at(10), new_site(2));
    // There is none before it, only the small one of the first.
    assert_eq!(previous(&files), only_small(1));
    assert_eq!(kept.next_due(), Some(at(70)));
    kept.due(at(69));
    kept.uses(at(69), new_site(3));
    assert_eq!(previous(&files), only_small(1));
    kept.due(at(129));
    kept.uses(at(130), new_site(4));
    assert_eq!(previous(&files), cut(3));
    kept.uses(at(140), new_site(5));
    kept.uses(at(150), new_site(6));
    assert_eq!(found(&files), whole(6));
    assert_eq!(previous(&files), cut(3));

    // The next engine knows which one was good.
    kept.due(at(210));
    let (mut kept, _) = start(&files);
    kept.uses(at(1), new_site(7));
    assert_eq!(previous(&files), cut(6));
    // The same one again must not push out the one before it.
    kept.due(at(61));
    kept.uses(at(70), new_site(7));
    assert_eq!(previous(&files), cut(6));

    // After a fault, the one before is still the way back.
    break_file(&files, CURRENT);
    let (mut kept, _) = start(&files);
    kept.due(at(60));
    kept.uses(at(70), new_site(8));
    assert_eq!(found(&files), whole(8));
    assert_eq!(previous(&files), cut(6));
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
    kept.uses(at(0), sent(Arc::clone(&without_lines)));
    kept.due(at(60));
    assert_eq!(small(&files), None);
    // Any is better than none.
    kept.uses(at(100), new_site(2));
    assert_eq!(small(&files), only_small(2));
    kept.uses(at(110), new_site(3));
    kept.due(at(169));
    assert_eq!(small(&files), only_small(2));
    kept.due(at(170));
    assert_eq!(small(&files), only_small(3));
    // An old way to help is better than none.
    kept.uses(at(200), sent(without_lines));
    kept.due(at(260));
    assert_eq!(small(&files), only_small(3));

    // One that cannot be read is none.
    break_file(&files, EMERGENCY);
    kept.uses(at(300), new_site(4));
    assert_eq!(small(&files), only_small(4));

    // While it is itself in use, no smaller one is made of it, and it takes the place of no site.
    for path in [CURRENT, PREVIOUS] {
        break_file(&files, path);
    }
    let (mut kept, site) = start(&files);
    assert_eq!(site.unwrap().revision, 0);
    kept.due(at(60));
    assert_eq!(found(&files), only_small(4));
    kept.uses(at(70), new_site(5));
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
        kept.uses(at(0), new_site(1));
        kept.due(at(60));
        (files, kept)
    };
    let change = |kept: &mut Kept<MadeUp>| {
        let new = new_site(2);
        kept.announce(new.clone());
        kept.uses(at(100), new);
    };
    let (files, mut kept) = begin();
    let before = files.steps();
    change(&mut kept);
    let steps = files.steps() - before;
    let mut had = [0; 2];
    for step in 0..=steps {
        for _ in 0..50 {
            let (files, mut kept) = begin();
            files.fail(step..usize::MAX);
            change(&mut kept);
            let is_saved = kept.saved().is_some();

            let files = files.power_cut(&mut random);
            let (mut kept, site) = start(&files);
            let found_now = told(site);
            let is_new = found_now == whole(2);
            // As soon as the disk has heard of the new one, the old one is not the newest.
            let is_old = [whole(1), cut(1)].contains(&found_now);
            assert!(is_new || is_old, "{found_now:?}");
            assert!(is_new || !is_saved, "it said that it was saved");
            had[usize::from(is_new)] += 1;
            // Of the two, the good one is always there.
            if files.all().iter().any(|path| path == CURRENT) {
                break_file(&files, CURRENT);
            }
            let least = if is_new { cut(1) } else { only_small(1) };
            assert!([least, cut(1)].contains(&found(&files)));

            kept.uses(at(5), new_site(3));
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
    kept.uses(at(0), new_site(1));
    kept.due(at(60));
    files.fail(0..usize::MAX);
    kept.uses(at(100), new_site(2));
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
    kept.uses(at(190), new_site(3));
    break_file(&files, CURRENT);
    assert_eq!(found(&files), cut(2));
}

#[test]
fn the_log_has_only_the_beginning_of_the_name_of_a_phone_that_breaks_a_rule() {
    let files = MadeUp::default();
    let (mut kept, _) = start(&files);
    let mut broken = site();
    broken.extensions[0].devices[0].digest = None;
    kept.uses(at(0), sent(Arc::new(broken)));
    let mut rule = String::new();
    let said = log_of(|| {
        let (kept, _) = start(&copy(&files));
        rule = kept.breaks().unwrap().into();
    });
    // The status says which one it is.
    assert!(rule.starts_with("device d3f9c2a81b7e4d605: "), "{rule}");
    assert!(said.contains("rule=device d3f9...: "), "{said}");
    assert!(!said.contains("d3f9c2a81b7e4d605"), "{said}");
}

/// Another release has written it. If a new one is stricter, there would be no phones at all until
/// the server has sent a site that follows the new rules.
#[test]
fn a_site_that_breaks_a_rule_is_used_all_the_same() {
    let files = MadeUp::default();
    let (mut kept, _) = start(&files);
    kept.uses(at(0), new_site(1));
    kept.due(at(60));
    let mut broken = site();
    broken.emergency[0].trunk = types::TrunkId(9);
    let broken = Arc::new(broken);
    kept.uses(at(60), sent(Arc::clone(&broken)));
    let (mut kept, site) = start(&copy(&files));
    assert_eq!(site, Some(broken));
    let rule = kept.breaks().unwrap();
    assert!(rule.starts_with("emergency route 1: "), "{rule}");
    kept.uses(at(5), new_site(2));
    assert_eq!(kept.breaks(), None);

    // What makes no sense at all is no site.
    files::replace(&files, CURRENT, b"{}").unwrap();
    assert_eq!(found(&files), cut(1));
    files::replace(&files, RECORD, b"\"nonsense\"").unwrap();
    files::replace_json(&files, CURRENT, &*numbered(2)).unwrap();
    assert_eq!(found(&files), cut(2));
}

/// As much of everything as the rules allow, on a real disk.
#[test]
fn the_largest_site_is_saved_and_found_again() {
    let folder = TempDir::new().unwrap();
    let open = || Kept::open_somewhere(Folder::open(folder.path()).unwrap());
    let largest = ::link::sample::largest();
    let mut before = largest.clone();
    before.revision -= 1;
    before.zone = "UTC".into();
    let largest = Arc::new(largest);

    let mut kept = open();
    kept.uses(at(0), sent(Arc::new(before)));
    kept.due(at(60));
    let start = Instant::now();
    kept.uses(at(70), sent(Arc::clone(&largest)));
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

/// Two good sites, and the small one of the second.
fn two_sites() -> MadeUp {
    let files = MadeUp::default();
    let (mut kept, _) = start_on("this", &files);
    for revision in [1, 2] {
        kept.uses(at(100 * revision), new_site(revision));
        kept.due(at(100 * revision + 60));
    }
    files
}

const PHONES: &str = "registrations.json";

fn phones(count: usize) -> Places {
    let phone = Registration {
        device: types::DeviceId::parse("d0000000000000101").unwrap(),
        contact: "sip:phone@192.168.1.5".into(),
        address: ([192, 168, 1, 5], 5060).into(),
        seconds_left: 3000,
        signed_with: None,
    };
    let (phones, homes) = (vec![phone; count], Vec::new());
    Places {
        phones,
        homes,
        lines: Vec::new(),
    }
}

fn now(seconds: u64) -> Now {
    Now {
        since_start: at(seconds),
        wall: Timestamp::UNIX_EPOCH + at(seconds),
    }
}

/// Whatever it is that the engine fails with right after each start, it gets past it.
#[test]
fn one_failure_after_the_other_leaves_out_more() {
    let files = two_sites();
    let (mut kept, _) = start_on("this", &files);
    kept.set_phones(now(5), phones(2));
    kept.end(at(6));
    let starts = [
        (whole(2), 3, None),
        (whole(2), 3, None),
        (whole(2), 3, None),
        (whole(2), 3, None),
        (cut(1), 1, Some(2)),
        (only_small(2), 1, Some(2)),
        // Maybe it was the list of phones.
        (only_small(2), 0, Some(2)),
        (None, 0, Some(2)),
        (None, 0, Some(2)),
    ];
    let look = |(kept, site): (Kept<MadeUp>, Option<Arc<Site>>)| {
        let devices = site.as_deref().map_or(0, |site| phones_of(site).len());
        (told(site), devices, kept.failed_with())
    };
    for (n, expected) in starts.into_iter().enumerate() {
        let (kept, site) = start_on("this", &files);
        let known = kept.read_phones(now(5).wall).phones.len();
        assert_eq!(known, if n < 3 { 2 } else { 0 }, "{n}");
        assert_eq!(look((kept, site)), expected, "{n}");
        // Nothing more goes when it was the power.
        assert_eq!(look(start(&copy(&files))), expected, "{n}");
    }
    // All of them are still there for a person who wants to look at them.
    let has = |path: &str| files.all().iter().any(|file| file == path);
    for path in [CURRENT, PREVIOUS, EMERGENCY, LIST, PHONES] {
        assert!(!has(path) && has(&path.replace(".json", ".aside.json")));
    }

    // After a minute without a fault, the count begins again.
    let (mut kept, _) = start_on("this", &files);
    kept.due(at(60));
    kept.uses(at(70), new_site(3));
    for _ in 0..3 {
        assert_eq!(told(start_on("this", &files).1), whole(3));
    }
}

#[test]
fn only_a_failure_in_the_first_minute_counts() {
    let is_same_after = |end: &dyn Fn(&mut Kept<MadeUp>), machine: Option<&str>| {
        let files = two_sites();
        for _ in 0..10 {
            let mut kept = Kept::open(files.clone(), machine.map(Into::into), RELEASE, now(0));
            kept.choose();
            end(&mut kept);
        }
        [whole(2), cut(2)].contains(&found(&files))
    };
    assert!(!is_same_after(&|_| {}, Some("this")));
    // If this system does not say which start it is, it can only be a guess.
    assert!(!is_same_after(&|_| {}, None));
    assert!(!is_same_after(&|kept| kept.due(at(59)), Some("this")));
    assert!(is_same_after(&|kept| kept.due(at(60)), Some("this")));
    // Also if it is killed because it takes too long to end.
    assert!(is_same_after(&|kept| kept.end(at(5)), Some("this")));
    let changes_until_the_end = |kept: &mut Kept<MadeUp>| {
        kept.end(at(5));
        kept.uses(at(6), new_site(2));
        kept.announce(new_site(3));
    };
    assert!(is_same_after(&changes_until_the_end, Some("this")));

    // A new site has to show what it is worth, also if the engine has run for days.
    let files = two_sites();
    let (mut kept, _) = start_on("this", &files);
    kept.due(at(60));
    kept.uses(at(DAY), new_site(3));
    for _ in 0..3 {
        assert_eq!(told(start_on("this", &files).1), whole(3));
    }
    assert_eq!(told(start_on("this", &files).1), cut(2));
}

/// The next one of those that were left out, without waiting for the time.
fn next_try(kept: &mut Kept<MadeUp>, after: u64) -> Option<Chosen> {
    kept.due(at(after - 1));
    assert!(!kept.can_try(), "too early");
    assert_eq!(kept.next_due(), Some(at(after)));
    kept.due(at(after));
    assert!(kept.can_try(), "too late");
    kept.try_again(at(after))
}

/// Such as one that takes more stack than there is, which nobody can catch.
fn fails_while_it_reads() -> MadeUp {
    let files = two_sites();
    for _ in 0..4 {
        Kept::open_somewhere(files.clone());
    }
    files
}

#[test]
fn if_it_fails_while_it_reads_it_reads_nothing() {
    let files = fails_while_it_reads();
    let (mut kept, site) = start_on("this", &files);
    assert_eq!(told(site), None);
    // Nobody knows which one it was, so all of them stay where they are. When the machine starts
    // again, that may be the end of it.
    assert_eq!(found(&files), whole(2));
    // Until then, it tries them one after the other, and always knows with which one it fails.
    let small = next_try(&mut kept, 60).unwrap();
    assert_eq!(told_of(Some(&small)), only_small(2));
    // The list of phones can be what it fails with.
    assert!(small.has_no_list && phones_of(small.site()).is_empty());
    let (mut kept, site) = start_on("this", &files);
    assert_eq!(told(site), None);
    // Although it is the last one of the server, in its own place.
    assert_eq!(told_of(next_try(&mut kept, 600).as_ref()), cut(2));
    let (mut kept, site) = start_on("this", &files);
    assert_eq!(told(site), cut(1));
    // This one works, so the other one has to go.
    kept.due(at(60));
    assert_eq!(found(&files), cut(1));
    let (mut kept, site) = start_on("this", &files);
    assert_eq!(told(site), cut(1));
    kept.uses(at(70), new_site(3));
    assert_eq!(found(&files), whole(3));

    // If only the small one works, the next start begins with it at once.
    let files = fails_while_it_reads();
    let (mut kept, _) = start_on("this", &files);
    let small = next_try(&mut kept, 60).unwrap();
    kept.uses(at(61), small);
    kept.due(at(121));
    for _ in 0..3 {
        let (mut kept, site) = start_on("this", &files);
        assert_eq!(told(site), only_small(2));
        kept.due(at(60));
        assert_eq!(kept.next_due(), Some(at(600)));
    }

    // It gets no list from the server either, which waits because the disk has not taken it yet.
    let files = fails_while_it_reads();
    let (mut kept, _) = start_on("this", &files);
    files.fail(0..usize::MAX);
    kept.announce(new_site(3));
    kept.take_back(at(1));
    kept.due(at(60));
    files.fail(0..0);
    let small = kept.try_again(at(60)).unwrap();
    assert_eq!(told_of(Some(&small)), only_small(2));
    assert!(small.has_no_list);
}

/// Without it, nobody can call for help.
#[test]
fn the_small_site_gets_another_try_after_a_minute() {
    let without_any = || {
        let files = two_sites();
        fail_until(&files, |_, site| site.is_none());
        files
    };
    let files = without_any();
    let (mut kept, _) = start_on("this", &files);
    let small = next_try(&mut kept, 60).unwrap();
    assert_eq!(told_of(Some(&small)), only_small(2));
    kept.uses(at(62), small);
    assert!(kept.saved().is_some());
    assert_eq!(found(&files), only_small(2));
    kept.due(at(122));
    assert!(files.all().iter().any(|path| path == EMERGENCY));
    // It stays when the others fail once more.
    assert_eq!(told_of(next_try(&mut kept, 662).as_ref()), cut(2));
    for expected in [cut(1), only_small(2), only_small(2)] {
        assert_eq!(told(start_on("this", &files).1), expected);
    }

    // Without a line there never was one, and then nobody waits for it either.
    let files = MadeUp::default();
    let mut without_line = site();
    without_line.trunks.clear();
    without_line.revision = 1;
    let (mut kept, _) = start(&files);
    kept.uses(at(5), sent(Arc::new(without_line)));
    fail_until(&files, |_, site| site.is_none());
    let (mut kept, _) = start_on("this", &files);
    let again = next_try(&mut kept, 600);
    assert_eq!(again.map(|it| it.named.revision), Some(1));

    // If it is this one that the engine fails with, there is a long time between two failures.
    let files = without_any();
    let all = vec![cut(2), cut(1), only_small(2)];
    for (after, expected) in [
        (60_u64, vec![only_small(2)]),
        (600, all.clone()),
        (3600, all.clone()),
        (3600, all),
    ] {
        let (mut kept, site) = start_on("this", &files);
        assert_eq!(told(site), None);
        kept.due(at((after - 1).min(60)));
        let mut tried = Vec::new();
        let mut next = told_of(next_try(&mut kept, after).as_ref());
        while next.is_some() && tried.len() < 10 {
            tried.push(next);
            next = told(start_on("this", &files).1);
        }
        assert_eq!(tried, expected);
    }
}

/// The engine has begun without a site.
#[test]
fn a_site_that_was_read_too_late_is_used_if_there_is_no_other() {
    let begin = || {
        let files = two_sites();
        let (mut kept, _) = start_on("this", &files);
        kept.came_too_late(at(100));
        assert!(kept.can_try() && kept.saved().is_none());
        (files, kept)
    };
    let (files, mut kept) = begin();
    let late = kept.try_again(at(101)).unwrap();
    assert_eq!(told_of(Some(&late)), whole(2));
    assert!(!kept.can_try());
    // The other threads had too much to do.
    kept.take_back(at(102));
    assert!(kept.can_try());
    let again = kept.try_again(at(103)).unwrap();
    assert_eq!(again.site(), late.site());
    kept.uses(at(104), again);
    assert_eq!((kept.saved(), kept.can_try()), (Some(late.site()), false));
    assert_eq!(kept.next_due(), Some(at(164)));
    // From now on it has the same rights as any other, and no more.
    for expected in [whole(2), whole(2), whole(2), cut(1)] {
        assert_eq!(told(start_on("this", &files).1), expected);
    }

    // The server was faster, and what it has sent stays in use whatever comes after it.
    let (files, mut kept) = begin();
    kept.announce(new_site(3));
    kept.uses(at(101), new_site(3));
    assert!(!kept.can_try() && kept.try_again(at(102)).is_none());
    kept.announce(new_site(4));
    kept.take_back(at(103));
    assert!(!kept.can_try());
    assert_eq!(found(&files), cut(3));

    // There was none.
    let (mut kept, _) = start(&MadeUp::default());
    kept.came_too_late(at(100));
    assert!(!kept.can_try());

    // Nobody can read it a second time, nor the next one.
    let (files, mut kept) = begin();
    for (path, next) in [(CURRENT, cut(1)), (PREVIOUS, only_small(2))] {
        break_file(&files, path);
        assert_eq!(told_of(kept.try_again(at(101)).as_ref()), next);
        assert_eq!(found(&files), next);
        kept.take_back(at(102));
        assert!(kept.can_try());
    }
    break_file(&files, EMERGENCY);
    assert!(kept.try_again(at(103)).is_none());
    kept.take_back(at(104));
    assert!(!kept.can_try());
}

/// As if this release had written everything. Gives the one that has.
fn written_by(files: &MadeUp, release: &str) -> Box<str> {
    let record = files::read_json(files, RECORD, RECORD_BYTES).unwrap();
    let mut record: Record = record.unwrap();
    let before = record.release.replace(release.into());
    files::replace_json(files, RECORD, &record).unwrap();
    before.unwrap()
}

fn update(files: &MadeUp) {
    assert_eq!(&*written_by(files, "another"), RELEASE);
}

/// Fails if the last one of this release did.
fn start_with(release: &str, files: &MadeUp) -> (Kept<MadeUp>, Option<Arc<Site>>) {
    let mut kept = Kept::open(files.clone(), Some("this".into()), release, now(0));
    let site = kept.choose();
    (kept, site)
}

/// Two programs can have the same version, and a program cannot always be read.
#[test]
fn a_release_is_a_version_and_a_program() {
    for (before, now, is_another, after) in [
        ("1 a", "1 a", false, "1 a"),
        ("1 a", "1 b", true, "1 b"),
        ("1 a", "2 a", true, "2 a"),
        ("1 a", "2", true, "2"),
        ("1", "2 a", true, "2 a"),
        // Only the versions are known, and what was known stays.
        ("1 a", "1", false, "1 a"),
        ("1", "1 a", false, "1 a"),
        ("1", "1", false, "1"),
    ] {
        let (files, _, _) = with_a_third();
        written_by(&files, before);
        let (kept, site) = start_with(now, &files);
        // The failure with the third counts only for the release that has failed.
        let expected = (!is_another).then_some(3);
        let found = (told(site), kept.failed_with());
        assert_eq!(found, (cut(2), expected), "{before}, {now}");
        assert_eq!(&*written_by(&files, "?"), after, "{before}, {now}");
    }
}

/// Otherwise no failure would count, and it would fail with the same site for ever.
#[test]
fn a_program_that_can_be_read_only_now_and_then_is_still_the_same() {
    let (version, _) = RELEASE.split_once(' ').unwrap();
    for releases in [[RELEASE, version], [version, RELEASE]] {
        let files = two_sites();
        written_by(&files, releases[1]);
        let starts = releases.into_iter().cycle().take(5);
        let sites = starts.map(|release| told(start_with(release, &files).1));
        let good = whole(2);
        assert_eq!(sites.collect::<Vec<_>>(), [good, good, good, good, cut(1)]);
    }
}

/// The new one may have repaired it, or the old one may never have had the fault.
#[test]
fn another_release_begins_anew() {
    let one_left = || {
        let (files, _) = without_the_last();
        assert_eq!(found(&files), cut(1));
        files
    };
    let files = one_left();
    update(&files);
    let (kept, site) = start_on("this", &files);
    assert_eq!((told(site), kept.failed_with()), (cut(2), Some(2)));
    // It fails with that one as well. The others have all their tries again.
    for _ in 0..4 {
        assert_eq!(told(start_on("this", &files).1), cut(1));
    }
    let (mut kept, site) = start_on("this", &files);
    assert_eq!(told(site), only_small(2));
    // Then the server need not send it, whatever else works with this release.
    let again = next_try(&mut kept, 600).unwrap();
    kept.uses(at(601), again);
    kept.due(at(661));
    assert_eq!(kept.failed_with(), Some(2));

    // What the server has sent since comes first.
    let files = one_left();
    let (mut kept, _) = start_on("this", &files);
    kept.uses(at(5), new_site(3));
    update(&files);
    assert_eq!(told(start_on("this", &files).1), whole(3));

    // This one was never saved. The server sends it again once the engine does not name it any more.
    for files in [two_sites(), one_left()] {
        let (mut kept, _) = start_on("this", &files);
        kept.announce(new_site(3));
        for _ in 0..2 {
            assert_eq!(start_on("this", &files).0.failed_with(), Some(3));
        }
        update(&files);
        let (mut kept, site) = start_on("this", &files);
        assert_eq!((told(site), kept.failed_with()), (cut(2), None));
        kept.announce(new_site(3));
        kept.uses(at(5), new_site(3));
        kept.due(at(65));
        assert!(kept.record.left_out.is_empty());
    }

    // Usually nothing has failed.
    let files = two_sites();
    update(&files);
    let (mut kept, site) = start_on("this", &files);
    assert_eq!((told(site), kept.failed_with()), (whole(2), None));
    kept.due(at(60));
    assert_eq!(kept.next_due(), None);
}

/// Without a note, it would do that at every start, and no failure would ever count.
#[test]
fn another_release_does_not_begin_anew_without_a_note() {
    let (one_aside, mut kept) = without_the_last();
    kept.due(at(60));
    // This one is saved, and only the note about that is missing.
    let (one_marked, mut kept, new) = with_a_third();
    without_the_note(&one_marked, || kept.uses(at(100), new));
    let only_one = MadeUp::default();
    let (mut kept, _) = start_on("this", &only_one);
    kept.announce(new_site(1));
    without_the_note(&only_one, || kept.uses(at(5), new_site(1)));
    only_one.remove(EMERGENCY).unwrap();

    for (files, goes_on, begins_anew) in [
        (one_aside, (cut(1), Some(2)), (cut(2), Some(2))),
        (one_marked, (cut(2), Some(3)), (whole(3), None)),
        (only_one, (whole(1), None), (whole(1), None)),
    ] {
        update(&files);
        files.fail(0..usize::MAX);
        let start = |files: &MadeUp| {
            let (kept, site) = start_on("this", files);
            (told(site), kept.failed_with())
        };
        for _ in 0..3 {
            assert_eq!(start(&files), goes_on);
        }
        assert_eq!(start(&copy(&files)), begins_anew);

        // The disk can also work again while the engine runs. The next start begins anew.
        let (mut kept, _) = start_on("this", &files);
        files.fail(0..0);
        kept.due(at(10));
        assert_eq!(&*written_by(&files, RELEASE), "another");
    }
}

/// Its apps are missing, so only the server can say whether all of it works. It sends the site as
/// soon as the engine does not name it any more.
#[test]
fn what_works_of_a_site_with_another_release_brings_back_the_whole_one() {
    let works = |is_another: bool| {
        let files = with_only_the_small_one();
        let (mut kept, _) = start_on("this", &files);
        let mut time = 600;
        if is_another {
            update(&files);
            // The power fails, and that says nothing about the site.
            start_on("this", &files);
            let (next, site) = start_on("other", &files);
            assert_eq!(told(site), cut(2));
            (kept, time) = (next, 0);
        } else {
            let again = next_try(&mut kept, 600).unwrap();
            kept.uses(at(600), again);
        }
        kept.due(at(time + 59));
        assert_eq!(kept.failed_with(), Some(2));
        kept.due(at(time + 60));
        assert_eq!(found(&files), cut(2));
        (files, kept)
    };
    // With the same release, it would fail again and again.
    let (files, kept) = works(false);
    assert_eq!(kept.failed_with(), Some(2));
    assert_eq!(start(&files).0.failed_with(), Some(2));

    let (files, mut kept) = works(true);
    assert_eq!(kept.failed_with(), None);
    assert_eq!(start(&copy(&files)).0.failed_with(), None);
    // All of it does not work with this release either, and that is enough.
    kept.announce(new_site(2));
    let (mut kept, site) = start_on("other", &files);
    assert_eq!(told(site), only_small(2));
    kept.due(at(60));
    assert_eq!(kept.failed_with(), Some(2));

    let (files, mut kept) = works(true);
    kept.uses(at(100), new_site(2));
    kept.due(at(160));
    assert_eq!((found(&files), kept.failed_with()), (whole(2), None));
    assert!(kept.record.left_out.is_empty());
}

/// How many files were left out and are still there.
fn left(files: &MadeUp) -> usize {
    let all = files.all();
    all.iter().filter(|path| path.contains(".aside.")).count()
}

/// It has failed with the last site, and now it uses the one before.
fn without_the_last() -> (MadeUp, Kept<MadeUp>) {
    let files = two_sites();
    let kept = fail_until(&files, |kept, _| kept.failed_with().is_some());
    (files, kept)
}

/// They hold digests of phones that may have been removed since.
#[test]
fn what_was_left_out_goes_a_day_after_it_was_of_use() {
    let files = two_sites();
    let (mut kept, _) = start_on("this", &files);
    kept.set_phones(now(5), phones(2));
    fail_until(&files, |_, site| site.is_none());
    assert_eq!(left(&files), 5);
    let (mut kept, _) = start_on("this", &files);
    kept.uses(at(100), new_site(3));
    // The list goes at once, because an older one must never count again.
    kept.due(at(160));
    kept.due(at(DAY + 159));
    assert_eq!((left(&files), kept.next_due()), (4, Some(at(DAY + 160))));
    kept.due(at(DAY + 160));
    assert_eq!((left(&files), kept.next_due()), (0, None));
    assert_eq!(found(&files), whole(3));

    // This one may still get another try.
    let (files, mut kept) = without_the_last();
    kept.due(at(60));
    kept.due(at(3 * DAY));
    assert_eq!((left(&files), kept.next_due()), (1, None));

    // The engine puts one aside by itself if only the older one works.
    let files = fails_while_it_reads();
    for after in [60, 600] {
        let (mut kept, _) = start_on("this", &files);
        next_try(&mut kept, after);
    }
    let (mut kept, site) = start_on("this", &files);
    assert_eq!(told(site), cut(1));
    kept.due(at(60));
    // What is left of a site says nothing about the others.
    kept.due(at(3 * DAY));
    assert_eq!((left(&files), kept.next_due()), (1, None));
    kept.uses(at(3 * DAY), new_site(3));
    kept.due(at(3 * DAY + 60));
    kept.due(at(4 * DAY + 59));
    assert_eq!(left(&files), 1);
    kept.due(at(4 * DAY + 60));
    assert_eq!(left(&files), 0);

    // The disk takes the new name only when the engine looks a second time.
    let (files, _) = without_the_last();
    files::rename(&files, &Place::Current.aside(), CURRENT).unwrap();
    files.fail(0..usize::MAX);
    let (mut kept, site) = start(&files);
    assert_eq!((told(site), left(&files)), (cut(1), 0));
    kept.came_too_late(at(10));
    files.fail(0..0);
    break_file(&files, PREVIOUS);
    assert_eq!(told_of(kept.try_again(at(11)).as_ref()), only_small(2));
    kept.uses(at(12), new_site(3));
    kept.due(at(72));
    assert_eq!(left(&files), 1);
    kept.due(at(DAY + 72));
    assert_eq!(left(&files), 0);
}

#[test]
fn a_list_that_was_put_aside_stays_while_there_is_no_other() {
    let goes = |has_another: bool| {
        let files = two_sites();
        files::rename(&files, LIST, LIST_ASIDE).unwrap();
        if has_another {
            let list = files::read(&files, LIST_ASIDE, LIST_BYTES);
            files::replace(&files, LIST, &list.unwrap().unwrap()).unwrap();
        }
        let (mut kept, _) = start(&files);
        kept.due(at(60));
        kept.due(at(DAY + 60));
        assert_eq!(kept.next_due(), None);
        assert_eq!(found(&files), whole(2));
        left(&files) == 0
    };
    assert_eq!([true, false].map(goes), [true, false]);
}

/// Otherwise they stay for ever on an engine that starts every morning.
#[test]
fn a_new_start_does_not_keep_what_was_left_out_any_longer() {
    let start_at = |files: &MadeUp, wall: Timestamp| {
        let now = Now { wall, ..now(0) };
        let mut kept = Kept::open(files.clone(), Some("this".into()), RELEASE, now);
        kept.choose();
        kept
    };
    let with_one = || {
        let (files, mut kept) = without_the_last();
        kept.uses(at(100), new_site(3));
        kept.due(at(160));
        kept.end(at(200));
        assert_eq!(left(&files), 1);
        files
    };
    let files = with_one();
    let mut kept = start_at(&files, now(DAY).wall);
    // Not before the site has worked with this start as well.
    assert_eq!(kept.next_due(), Some(at(60)));
    kept.due(at(60));
    assert_eq!((left(&files), kept.next_due()), (1, Some(at(160))));
    kept.due(at(160));
    assert_eq!(left(&files), 0);

    let files = with_one();
    start_at(&files, now(9 * DAY).wall).due(at(60));
    assert_eq!(left(&files), 0);

    // The clock was wrong when that was written, or it is now. A day is the most in any case.
    let files = with_one();
    let mut kept = start_at(&files, Timestamp::UNIX_EPOCH - at(9 * DAY));
    kept.due(at(60));
    kept.due(at(DAY + 59));
    assert_eq!(left(&files), 1);
    kept.due(at(DAY + 60));
    assert_eq!(left(&files), 0);
}

/// A site that the engine fails with only after an hour is never set aside.
#[test]
fn for_a_day_it_knows_how_often_it_has_failed() {
    let files = MadeUp::default();
    let start_at = |machine: &str, seconds: u64| {
        let now = Now {
            since_start: at(0),
            ..now(seconds)
        };
        let mut kept = Kept::open(files.clone(), Some(machine.into()), RELEASE, now);
        kept.choose();
        kept
    };
    let count = |kept: &Kept<MadeUp>| kept.failed_at().len();
    let mut kept = start_at("this", 0);
    assert_eq!(count(&kept), 0);
    kept.due(at(3600));
    let mut kept = start_at("this", 4000);
    assert_eq!(count(&kept), 1);
    // Whatever comes after that is no fault.
    kept.end(at(5));
    kept.uses(at(6), new_site(3));
    assert_eq!(count(&start_at("this", 5000)), 1);
    // The power has failed.
    assert_eq!(count(&start_at("other", 6000)), 1);
    let mut kept = start_at("other", DAY + 3999);
    assert_eq!(count(&kept), 2);
    kept.end(at(1));
    assert_eq!(count(&start_at("other", DAY + 4000)), 1);

    for _ in 0..200 {
        start_at("other", DAY + 5000);
    }
    assert_eq!(count(&start_at("other", DAY + 5000)), 100);
}

/// Whatever that site does, it says nothing about those on the disk.
#[test]
fn a_site_from_elsewhere_counts_for_nothing_here() {
    let files = two_sites();
    let steps = files.steps();
    for _ in 0..5 {
        let mut kept = Kept::open_uncounted(files.clone(), now(0));
        assert_eq!(kept.next_due(), None);
        kept.due(at(60));
        kept.end(at(61));
    }
    assert_eq!(files.steps(), steps);
    // As soon as the server has sent one, everything is as usual.
    let mut kept = Kept::open_uncounted(files.clone(), now(0));
    kept.announce(new_site(3));
    let (kept, site) = start_on("this", &files);
    assert_eq!((told(site), kept.failed_with()), (cut(2), Some(3)));
}

/// Two good ones, and the other threads are about to use a third.
fn with_a_third() -> (MadeUp, Kept<MadeUp>, Chosen) {
    let files = two_sites();
    let (mut kept, _) = start_on("this", &files);
    kept.due(at(60));
    let new = new_site(3);
    kept.announce(new.clone());
    (files, kept, new)
}

/// The disk takes what this writes, but not the note at its end.
fn without_the_note(files: &MadeUp, writes: impl FnOnce()) {
    let record = files::read(files, RECORD, RECORD_BYTES).unwrap().unwrap();
    writes();
    files::replace(files, RECORD, &record).unwrap();
}

#[test]
fn a_new_site_that_the_engine_fails_with_at_once_is_set_aside() {
    let (files, kept, _) = with_a_third();
    assert_eq!(kept.failed_with(), None);
    let (mut kept, site) = start_on("this", &files);
    assert_eq!((told(site), kept.failed_with()), (cut(2), Some(3)));
    // The one before it is no news.
    kept.due(at(60));
    assert_eq!(kept.failed_with(), Some(3));
    // The next one begins like any other, and the one that was set aside is no way back.
    kept.announce(new_site(4));
    kept.uses(at(70), new_site(4));
    assert_eq!(kept.failed_with(), Some(3));
    let (mut kept, site) = start(&files);
    assert_eq!((told(site), kept.failed_with()), (whole(4), Some(3)));
    kept.due(at(60));
    assert_eq!(kept.failed_with(), None);
    break_file(&files, CURRENT);
    assert_eq!(found(&files), cut(2));

    // The server can also send the same one again, and maybe it works now.
    let (files, ..) = with_a_third();
    let (mut kept, _) = start_on("this", &files);
    assert_eq!(kept.failed_with(), Some(3));
    kept.announce(new_site(3));
    kept.uses(at(10), new_site(3));
    assert_eq!(found(&files), whole(3));
    kept.due(at(70));
    assert_eq!(kept.failed_with(), None);
    // By now it has shown what it is worth, also when another one has come since.
    kept.announce(new_site(4));
    kept.uses(at(80), new_site(4));
    kept.announce(new_site(3));
    assert_eq!(start(&copy(&files)).0.failed_with(), None);
    assert_eq!(start_on("this", &files).0.failed_with(), None);
}

/// Nobody can know whether the site was the reason. The disk stops at any step.
#[test]
fn a_site_that_was_saved_begins_again_although_its_mark_is_still_there() {
    let (files, mut kept, new) = with_a_third();
    let before = files.steps();
    kept.uses(at(100), new);
    let steps = files.steps() - before;
    let mut had = [0; 3];
    for step in 0..=steps {
        let (files, mut kept, new) = with_a_third();
        files.fail(step..usize::MAX);
        kept.uses(at(100), new.clone());
        files.fail(0..0);
        let current = files::read(&files, CURRENT, SITE_BYTES).unwrap().unwrap();
        let is_saved = FileSum::of(&current) == new.named.sum;
        let record = files::read_json(&files, RECORD, RECORD_BYTES).unwrap();
        let record: Record = record.unwrap();
        let has_mark = record.trying == Some(Trying::New(new.named));
        had[usize::from(is_saved) + usize::from(!has_mark)] += 1;
        let (kept, site) = start_on("this", &files);
        let expected = match is_saved {
            true => (whole(3), None),
            false => (cut(2), Some(3)),
        };
        assert_eq!((told(site), kept.failed_with()), expected, "{step}");
        // It counts like any other failure with a site that was saved.
        assert_eq!(kept.record.failures, u32::from(is_saved), "{step}");
    }
    assert!(had.iter().all(|times| *times > 0), "{had:?}");
}

#[test]
fn a_saved_site_that_fails_each_time_goes_after_the_fourth() {
    // Another one can have failed before it.
    for older in [None, Some(3)] {
        let files = two_sites();
        let (mut kept, _) = start_on("this", &files);
        if let Some(older) = older {
            kept.announce(new_site(older));
            (kept, _) = start_on("this", &files);
        }
        kept.due(at(60));
        assert_eq!(kept.failed_with(), older);
        let new = new_site(4);
        kept.announce(new.clone());
        without_the_note(&files, || kept.uses(at(70), new));
        let again = (whole(4), older);
        for (n, expected) in [again, again, again, (cut(2), Some(4))].iter().enumerate() {
            let (kept, site) = start_on("this", &files);
            assert_eq!((told(site), kept.failed_with()), *expected, "{n}");
        }
    }
}

/// Without a count, it would be tried for ever.
#[test]
fn a_saved_site_gets_no_more_starts_when_the_disk_takes_no_count() {
    let (files, mut kept, new) = with_a_third();
    without_the_note(&files, || kept.uses(at(100), new));
    files.fail(0..usize::MAX);
    for _ in 0..3 {
        let (kept, site) = start_on("this", &files);
        assert_eq!((told(site), kept.failed_with()), (cut(2), Some(3)));
    }
    // Nothing has failed when it was the power.
    let (kept, site) = start(&files);
    assert_eq!((told(site), kept.failed_with()), (whole(3), None));
}

/// Without it there would be no phones at all, and the server would not send it again.
#[test]
fn the_only_site_stays_when_the_disk_takes_no_count() {
    let begin = || {
        let files = MadeUp::default();
        let (mut kept, _) = start_on("this", &files);
        kept.announce(new_site(1));
        (files, kept)
    };
    let (files, mut kept) = begin();
    let before = files.steps();
    kept.uses(at(5), new_site(1));
    let steps = files.steps() - before;
    // Not saved, saved, saved with a small one, and that with the note as well.
    let mut had = [0; 4];
    for step in 0..=steps {
        let (files, mut kept) = begin();
        files.fail(step..usize::MAX);
        kept.uses(at(5), new_site(1));
        let is_there = |path| files::read(&files, path, SITE_BYTES).unwrap().is_some();
        let record = files::read_json(&files, RECORD, RECORD_BYTES).unwrap();
        let record: Record = record.unwrap();
        let has_mark = record.trying.is_some();
        let (n, expected) = match (is_there(CURRENT), is_there(EMERGENCY)) {
            (false, _) => (0, (None, None)),
            (true, false) => (1, (whole(1), None)),
            (true, true) if has_mark => (2, (only_small(1), Some(1))),
            (true, true) => (3, (whole(1), None)),
        };
        had[n] += 1;
        for _ in 0..3 {
            let (kept, site) = start_on("this", &files);
            assert_eq!((told(site), kept.failed_with()), expected, "{step}");
        }
    }
    assert!(had.iter().all(|times| *times > 0), "{had:?}");
}

#[test]
fn a_mark_does_not_say_which_site_is_the_newest() {
    let files = two_sites();
    let (mut kept, _) = start_on("this", &files);
    kept.due(at(60));
    // There is room for notes, but not for a site.
    files.limit(files.used() + 2000);
    let new = new_site(3);
    kept.announce(new.clone());
    kept.uses(at(70), new);
    files.fail(0..1);
    kept.announce(new_site(4));
    files.fail(0..1);
    kept.take_back(at(71));
    let record = files::read_json::<Record>(&files, RECORD, RECORD_BYTES);
    let record = record.unwrap().unwrap();
    assert!(matches!(record.trying, Some(Trying::New(it)) if it.revision == 3));
    files.limit(usize::MAX);
    files.fail(0..1);
    without_the_note(&files, || kept.due(at(81)));
    assert_eq!(told(start_on("this", &files).1), cut(3));
}

/// The server sends it again at once when the engine does not name it.
#[test]
fn the_first_site_is_not_given_up_after_one_failure() {
    let files = MadeUp::default();
    let (mut kept, _) = start_on("this", &files);
    for expected in [None, None, None, Some(1), Some(1)] {
        kept.announce(new_site(1));
        let (next, site) = start_on("this", &files);
        assert_eq!((told(site), next.failed_with()), (None, expected));
        // The list of phones is not to blame.
        assert_eq!(left(&files), 0);
        kept = next;
    }

    // It works after all, and the count begins again.
    kept.announce(new_site(1));
    kept.uses(at(5), new_site(1));
    kept.due(at(65));
    assert_eq!((found(&files), kept.failed_with()), (whole(1), None));
    assert_eq!(kept.record.failures, 0);
}

/// The engine has failed again and again with its first site, and has run without one since.
fn a_minute_without_a_site() -> (MadeUp, Kept<MadeUp>) {
    let files = MadeUp::default();
    let (mut kept, _) = start_on("this", &files);
    for _ in 0..4 {
        kept.announce(new_site(1));
        (kept, _) = start_on("this", &files);
    }
    assert_eq!(kept.failed_with(), Some(1));
    kept.due(at(60));
    (files, kept)
}

#[test]
fn after_a_minute_without_a_site_the_next_one_is_not_named_after_one_failure() {
    let (files, mut kept) = a_minute_without_a_site();
    kept.announce(new_site(2));
    let (kept, site) = start_on("this", &files);
    assert_eq!((told(site), kept.failed_with()), (None, Some(1)));
}

#[test]
fn after_a_minute_without_a_site_the_next_one_stays_if_it_is_saved() {
    let (files, mut kept) = a_minute_without_a_site();
    let new = new_site(2);
    kept.announce(new.clone());
    without_the_note(&files, || kept.uses(at(70), new));
    let (kept, site) = start_on("this", &files);
    assert_eq!((told(site), kept.failed_with()), (whole(2), Some(1)));
}

/// With that one, the phones can call each other.
#[test]
fn with_the_small_site_a_new_one_is_still_set_aside_at_once() {
    let files = with_only_the_small_one();
    let (mut kept, site) = start_on("this", &files);
    assert_eq!((told(site), kept.failed_with()), (only_small(2), Some(2)));
    kept.due(at(60));
    kept.announce(new_site(3));
    let (kept, site) = start_on("this", &files);
    assert_eq!((told(site), kept.failed_with()), (only_small(2), Some(3)));
}

/// No start could begin with it.
#[test]
fn a_file_that_cannot_be_read_does_not_count_as_another_site() {
    let all = [CURRENT, PREVIOUS, EMERGENCY];
    for (path, is_damaged) in all.iter().flat_map(|path| [(path, false), (path, true)]) {
        let files = two_sites();
        for other in all.iter().filter(|other| *other != path) {
            files.remove(other).unwrap();
        }
        if is_damaged {
            break_file(&files, path);
        }
        start_on("this", &files).0.announce(new_site(3));
        let (kept, _) = start_on("this", &files);
        let expected = if is_damaged { (None, 1) } else { (Some(3), 0) };
        let found = (kept.failed_with(), kept.record.failures);
        assert_eq!(found, expected, "{path}, {is_damaged}");
    }
}

#[test]
fn a_site_that_is_sent_a_second_time_and_saved_is_not_left_out() {
    let (files, _, new) = with_a_third();
    let (mut kept, _) = start_on("this", &files);
    assert_eq!(kept.failed_with(), Some(3));
    kept.announce(new.clone());
    without_the_note(&files, || kept.uses(at(5), new));
    let (mut kept, site) = start_on("this", &files);
    assert_eq!(told(site), whole(3));
    kept.due(at(60));
    assert_eq!(kept.failed_with(), None);
}

/// The server knows only numbers. After a restore it can give the same one to another site, and it
/// would never send that one if it was said to be set aside.
#[test]
fn another_site_with_the_same_number_is_not_the_one_that_was_set_aside() {
    let files = two_sites();
    let (mut kept, _) = start_on("this", &files);
    let (failed, mut other) = (numbered(3), site());
    other.revision = 3;
    let other = Arc::new(other);
    assert_ne!(failed, other);
    kept.announce(sent(failed));
    let (mut kept, _) = start_on("this", &files);
    assert_eq!(kept.failed_with(), Some(3));

    kept.announce(sent(Arc::clone(&other)));
    // The one before is still in use.
    assert_eq!(kept.failed_with(), Some(3));
    kept.uses(at(5), sent(Arc::clone(&other)));
    assert_eq!(kept.failed_with(), None);
    let (kept, site) = start(&copy(&files));
    assert_eq!((site, kept.failed_with()), (Some(other), None));
    // Without its apps it has the number 0, and the server would send the one that fails.
    let without_list = copy(&files);
    break_file(&without_list, LIST);
    let (kept, site) = start(&without_list);
    assert_eq!((site.unwrap().revision, kept.failed_with()), (0, Some(3)));

    // If the engine fails with that one as well, it is set aside like any other.
    for _ in 0..3 {
        assert_eq!(start_on("this", &files).0.failed_with(), None);
    }
    let (kept, site) = start_on("this", &files);
    assert_eq!((told(site), kept.failed_with()), (cut(2), Some(3)));
}

/// The note must not stay, or a good site is set aside after a fault of next week. This says nothing
/// about whether there is a note when there has to be one. The test after it does.
#[test]
fn a_disk_that_is_full_sets_no_site_aside() {
    // Not even the note has room.
    let files = two_sites();
    let (mut kept, _) = start_on("this", &files);
    kept.due(at(60));
    files.fail(0..usize::MAX);
    kept.announce(new_site(3));
    files.fail(0..0);
    let (kept, site) = start_on("this", &files);
    assert_eq!((told(site), kept.failed_with()), (whole(2), None));

    // The other threads did not take it.
    let files = two_sites();
    let (mut kept, _) = start_on("this", &files);
    kept.announce(new_site(3));
    // The minute is over in the meantime, and that says nothing about the new one.
    assert_eq!(kept.next_due(), None);
    kept.due(at(60));
    assert_eq!(start_on("this", &copy(&files)).0.failed_with(), Some(3));
    kept.take_back(at(100));
    let (kept, site) = start_on("this", &files);
    assert_eq!((told(site), kept.failed_with()), (cut(2), None));
}

/// Otherwise the good one on the disk gets the blame, and nobody ever names the other one.
#[test]
fn a_site_that_could_not_be_saved_is_to_blame_itself() {
    let files = two_sites();
    // There is room for notes, but not for a site.
    let has_little_room = || files.limit(files.used() + 2000);
    for n in 0..6 {
        let (mut kept, site) = start_on("this", &files);
        let expected = match n {
            0 => (whole(2), None),
            _ => (cut(2), Some(3)),
        };
        assert_eq!((told(site), kept.failed_with()), expected, "{n}");
        has_little_room();
        kept.announce(new_site(3));
        kept.uses(at(5), new_site(3));
        kept.due(at(15));
        assert!(kept.saved().is_none());
    }
    // Once it has run for a minute, a fault says nothing about it.
    let (mut kept, _) = start_on("this", &files);
    has_little_room();
    kept.announce(new_site(3));
    kept.uses(at(5), new_site(3));
    kept.due(at(65));
    assert!(kept.saved().is_none());
    let (kept, site) = start_on("this", &files);
    assert_eq!((told(site), kept.failed_with()), (cut(2), None));
}

/// The engine has failed with all the others.
fn with_only_the_small_one() -> MadeUp {
    let files = two_sites();
    fail_until(&files, |_, site| is_small(site.unwrap()));
    files
}

#[test]
fn with_only_a_small_site_it_tries_the_last_ones_again() {
    let files = with_only_the_small_one();
    let (mut kept, site) = start(&files);
    assert_eq!(told(site), only_small(2));
    kept.due(at(599));
    assert!(!kept.can_try() && kept.try_again(at(599)).is_none());
    assert_eq!(kept.next_due(), Some(at(600)));
    kept.due(at(600));
    // There can be a call at that moment, and then it waits.
    assert!(kept.can_try() && kept.next_due().is_none());
    assert_eq!(told_of(kept.try_again(at(900)).as_ref()), cut(2));
    let machine = kept.record.machine.clone().unwrap();
    let next = |files: &MadeUp| start_on(&machine, files);

    // It fails with that one, and then with the one before it. That does not cost the small one.
    for expected in [cut(1), only_small(2), only_small(2), only_small(2)] {
        let (kept, site) = next(&files);
        assert_eq!((told(site), kept.failed_with()), (expected, Some(2)));
    }
    // From now on it has more patience.
    let (mut kept, _) = start(&files);
    kept.due(at(60));
    assert_eq!(kept.next_due(), Some(at(3600)));
    kept.due(at(3600));
    let site = kept.try_again(at(3600)).unwrap();
    kept.uses(at(3601), site);
    assert!(!kept.can_try());
    let machine = kept.record.machine.clone().unwrap();

    // If the machine starts again or someone stops the engine, nobody knows yet how it ends.
    assert_eq!(found(&files), cut(2));
    let stopped = copy(&files);
    let (mut other, site) = start(&stopped);
    assert_eq!(told(site), cut(2));
    other.end(at(5));
    let same = other.record.machine.clone().unwrap();
    assert_eq!(told(start_on(&same, &stopped).1), cut(2));
    assert_eq!(told(start_on(&same, &stopped).1), cut(1));

    // This time it works. Nobody knows whether all of it would, so it stays aside.
    kept.due(at(3661));
    assert_eq!((kept.failed_with(), kept.try_at), (Some(2), None));
    let (kept, site) = start_on(&machine, &files);
    assert_eq!((told(site), kept.failed_with()), (cut(2), Some(2)));
    assert!(!files.all().iter().any(|path| path == CURRENT));
}

/// The small site of the format before.
const BEFORE: &str = "sites/0/emergency.json";

/// An update has brought it, and the server is not there.
#[test]
fn the_first_start_with_a_new_format_takes_the_small_site_of_the_one_before() {
    let of_before = two_sites();
    let read = |files: &MadeUp, path| files::read(files, path, SITE_BYTES).unwrap();
    let files = MadeUp::default();
    for (from, to) in [(EMERGENCY, BEFORE), (LIST, LIST)] {
        let content = read(&of_before, from).unwrap();
        files::replace(&files, to, &content).unwrap();
    }
    let small = read(&files, BEFORE);
    let (_, site) = start(&files);
    let site = site.unwrap();
    assert!(!site.trunks.is_empty() && !site.emergency.is_empty() && has_phones(&site));
    assert_eq!(told(Some(site)), only_small(2));
    // Whoever goes back to the older engine finds it as it was.
    assert_eq!(read(&files, BEFORE), small);

    // One of its own counts more.
    let with_one = copy(&files);
    let (mut kept, _) = start(&with_one);
    kept.uses(at(5), new_site(3));
    kept.due(at(65));
    assert_eq!(found(&with_one), whole(3));
    break_file(&with_one, CURRENT);
    assert_eq!(found(&with_one), only_small(3));

    // The engine can fail with it as well, and then it does not come back at every start.
    fail_until(&files, |_, site| site.is_none());
    assert_eq!(found(&files), None);
    assert_eq!(read(&files, BEFORE), small);
}

/// Somebody has gone back to the older engine for a while, or this format has a site that nobody
/// can read.
#[test]
fn a_line_that_was_taken_away_does_not_come_back_with_the_format_before() {
    let small = files::read(&two_sites(), EMERGENCY, SITE_BYTES).unwrap();
    let add = |files: &MadeUp, path: &str, content: &[u8]| {
        files::replace(files, path, content).unwrap();
    };
    let add_small = |files: &MadeUp| add(files, BEFORE, small.as_ref().unwrap());
    let mut without_line = site();
    without_line.trunks.clear();
    let files = MadeUp::default();
    let (mut kept, _) = start(&files);
    kept.uses(at(5), sent(Arc::new(without_line)));
    add_small(&files);
    break_file(&files, CURRENT);
    assert_eq!(found(&files), None);

    for path in Place::ALL.iter().flat_map(|it| [it.path(), it.aside()]) {
        let files = MadeUp::default();
        add_small(&files);
        assert_eq!(found(&files), only_small(2));
        add(&files, &path, b"{}");
        assert_eq!(found(&files), None, "{path}");
    }

    let files = MadeUp::default();
    add_small(&files);
    files.hide_names();
    assert_eq!(told(start(&files).1), None);
}

#[test]
fn a_site_that_cannot_be_read_again_does_not_hide_the_one_before() {
    let files = with_only_the_small_one();
    break_file(&files, &Place::Current.aside());
    let (mut kept, _) = start(&files);
    assert_eq!(told_of(next_try(&mut kept, 600).as_ref()), cut(1));
}

#[test]
fn the_older_site_that_works_again_stays_in_use() {
    let files = with_only_the_small_one();
    let (mut kept, _) = start_on("later", &files);
    kept.due(at(600));
    kept.try_again(at(600)).unwrap();
    let (mut kept, site) = start_on("later", &files);
    assert_eq!(told(site), cut(1));
    kept.due(at(60));
    // The server has to know that its last one does not work.
    let (mut kept, site) = start_on("later", &files);
    assert_eq!((told(site), kept.failed_with()), (cut(1), Some(2)));
    assert_eq!(kept.try_at, None);
    // It is no way back by itself, only one more try.
    kept.due(at(60));
    kept.uses(at(100), new_site(3));
    break_file(&files, CURRENT);
    let (mut kept, site) = start(&files);
    assert_eq!(told(site), only_small(2));
    break_file(&files, &Place::Current.aside());
    assert_eq!(told_of(next_try(&mut kept, 600).as_ref()), cut(1));
}

/// It would fail with the same site again and again, and no start would know.
#[test]
fn without_a_disk_that_works_nothing_is_tried_again() {
    let files = with_only_the_small_one();
    let (mut kept, _) = start(&files);
    kept.due(at(600));
    files.fail(0..usize::MAX);
    assert!(kept.try_again(at(600)).is_none());
    files.fail(0..0);
    kept.due(at(4200));
    assert!(kept.try_again(at(4200)).is_some());
    // The other threads did not take it, and the engine goes on with the small one.
    kept.take_back(at(4200));
    let machine = kept.record.machine.clone().unwrap();
    assert_eq!(told(start_on(&machine, &files).1), only_small(2));
}

/// Its phones are not those of today, and one of them may have been stolen since.
#[test]
fn a_site_of_long_ago_is_not_tried_again() {
    let files = with_only_the_small_one();
    let (mut kept, _) = start(&files);
    kept.uses(at(5), new_site(3));
    kept.due(at(65));
    break_file(&files, CURRENT);
    let (mut kept, site) = start(&files);
    assert_eq!(told(site), only_small(3));
    kept.due(at(DAY));
    assert!(!kept.can_try());

    // The engine fails with the one after it, and the old one is still there.
    let files = with_only_the_small_one();
    let (mut kept, _) = start(&files);
    kept.uses(at(5), new_site(3));
    kept.due(at(65));
    fail_until(&files, |_, site| is_small(site.unwrap()));
    assert_eq!(left(&files), 2);
    let (mut kept, _) = start(&files);
    assert_eq!(told_of(next_try(&mut kept, 600).as_ref()), cut(3));
    let machine = kept.record.machine.clone().unwrap();
    assert_eq!(told(start_on(&machine, &files).1), only_small(3));
}

/// Otherwise the server would send it again, and the engine would fail with it as often as before.
#[test]
fn no_site_is_put_aside_without_a_note() {
    let begin = || {
        let files = two_sites();
        for _ in 0..4 {
            assert_eq!(told(start_on("this", &files).1), whole(2));
        }
        files
    };
    let files = begin();
    let before = files.steps();
    assert_eq!(told(start_on("this", &files).1), cut(1));
    let steps = files.steps() - before;
    let mut had = [0; 2];
    for step in 0..=steps {
        let files = begin();
        files.fail(step..usize::MAX);
        start_on("this", &files);
        for seed in 0..5 {
            // This is as far as it has come when the power fails.
            let files = files.power_cut(&mut Repeatable::new(seed));
            let (kept, site) = start(&files);
            let found = (told(site), kept.failed_with());
            let is_put_aside = found == (cut(1), Some(2));
            assert!(
                is_put_aside || found == (whole(2), None),
                "{step}: {found:?}"
            );
            had[usize::from(is_put_aside)] += 1;
        }
    }
    assert!(had[0] > 0 && had[1] > 0, "{had:?}");
}

/// Any site from the third one on, in any order: some of them work, with some the engine fails at
/// once, and with others only a while later.
#[test]
fn whatever_the_server_sends_the_engine_goes_on() {
    #[derive(PartialEq)]
    enum Fails {
        Never,
        AtOnce,
        Soon,
    }
    let fails = |revision: u64| match revision % 5 {
        1 => Fails::AtOnce,
        2 => Fails::Soon,
        _ => Fails::Never,
    };
    let made_of = |site| match told(site).unwrap() {
        Told::Whole(revision) | Told::Cut(revision) => revision,
        Told::Small(revision) => panic!("only the small one of {revision}"),
    };
    for seed in 0..100 {
        let mut random = Repeatable::new(seed);
        let mut files = MadeUp::default();
        // Starts it until it goes on.
        let goes_on = |machine: usize, files: &MadeUp| {
            let mut starts = (0..5).map(|_| start_on(&machine.to_string(), files));
            let is_good = |site: &Option<Arc<Site>>| {
                let revision = made_of(site.clone());
                fails(revision) == Fails::Never
            };
            starts.find(|(_, site)| is_good(site)).unwrap().0
        };
        let (mut kept, _) = start_on("0", &files);
        kept.uses(at(0), new_site(3));
        kept.due(at(60));
        let (mut machine, mut now, mut revision) = (0, 60, 3);
        let (mut good, mut set_aside): (u64, Option<u64>) = (3, None);
        for _ in 0..40 {
            match any(&mut random, 6) {
                0 => {
                    files = files.power_cut(&mut random);
                    machine += 1;
                    (kept, now) = (goes_on(machine, &files), 0);
                }
                1 => {
                    kept.end(at(now));
                    (kept, now) = (goes_on(machine, &files), 0);
                }
                2 | 3 => {
                    now += 60;
                    kept.due(at(now));
                    // What is left of one says nothing about all of it.
                    if let Some(Told::Whole(revision)) = told(kept.saved().cloned()) {
                        good = revision;
                        set_aside = set_aside.filter(|it| good < *it);
                    }
                }
                _ => {
                    revision += 1 + any(&mut random, 3) as u64;
                    kept.announce(new_site(revision));
                    if fails(revision) != Fails::AtOnce {
                        kept.uses(at(now), new_site(revision));
                    }
                    if fails(revision) != Fails::Never {
                        set_aside = Some(revision);
                        (kept, now) = (goes_on(machine, &files), 0);
                    }
                }
            }
            let in_use = made_of(kept.saved().cloned());
            assert!(in_use >= good, "seed {seed}: {in_use} instead of {good}");
            assert_eq!(kept.failed_with(), set_aside, "seed {seed}");
        }
    }
}

/// While nobody knows which phones there are, none can sign in. When it works again, they are still
/// where they were.
#[test]
fn an_engine_without_phones_does_not_forget_where_they_are() {
    let known = |files: &MadeUp| start(&copy(files)).0.read_phones(now(5).wall).phones.len();
    let with_two = |files: MadeUp| {
        let mut before = Phones::default();
        before.set(now(5), phones(2), false);
        before.save(&files).unwrap();
        files
    };
    for files in [two_sites(), with_only_the_small_one()] {
        let files = with_two(files);
        // With the list, this site has a phone as well.
        let with_list = copy(&files);
        let (mut kept, _) = start(&with_list);
        kept.set_phones(now(5), phones(1));
        assert_eq!(known(&with_list), 1);

        break_file(&files, LIST);
        let (mut kept, _) = start(&files);
        kept.set_phones(now(5), phones(0));
        kept.end(at(6));
        kept.set_phones(now(7), phones(0));
        assert_eq!(known(&files), 2);
        // A site of the server has phones again, and those that are gone are gone.
        kept.uses(at(10), new_site(3));
        kept.set_phones(now(15), phones(0));
        assert_eq!(known(&files), 0);
    }

    // The disk was so slow that the engine has begun without its site.
    let files = with_two(two_sites());
    let (mut kept, _) = start(&files);
    kept.came_too_late(at(10));
    kept.set_phones(now(15), phones(0));
    assert_eq!(known(&files), 2);
}

#[test]
fn where_the_phones_are_is_written_when_the_disk_has_room_again() {
    let files = two_sites();
    let (mut kept, _) = start(&files);
    files.fail(0..usize::MAX);
    kept.set_phones(now(5), phones(1));
    assert_eq!(kept.next_due(), Some(at(15)));
    // The disk gets its rest although there is news.
    let steps = files.steps();
    kept.set_phones(now(10), phones(2));
    assert_eq!(files.steps(), steps);
    files.fail(0..0);
    kept.due(at(15));
    assert_eq!(
        start(&copy(&files))
            .0
            .read_phones(now(10).wall)
            .phones
            .len(),
        2
    );
}

/// Whoever makes the engine fail again and again must not have new ones, so also an engine that reads
/// as little as it can reads these.
#[test]
fn the_minutes_of_the_last_day_are_there_after_each_start() {
    let used = |left| {
        let minutes = vec![(link::Budget::Site, 9)];
        let left = Duration::from_secs(left);
        vec![UsedUp { left, minutes }]
    };
    let files = fails_while_it_reads();
    let (mut kept, _) = start(&files);
    assert_eq!(kept.read_minutes(now(5).wall), []);
    files.fail(0..usize::MAX);
    kept.set_minutes(now(5), used(4000));
    assert_eq!(kept.next_due(), Some(at(15)));
    let steps = files.steps();
    kept.set_minutes(now(10), used(5000));
    assert_eq!(files.steps(), steps);
    files.fail(0..0);
    kept.due(at(15));
    let (kept, _) = start(&copy(&files));
    assert_eq!(kept.read_minutes(now(10).wall), used(5001));
    assert_eq!(kept.read_minutes(now(11).wall), used(5000));

    let damaged = copy(&files);
    damaged.damage(minutes::FILE, |bytes| bytes.truncate(100));
    let (mut kept, _) = start(&damaged);
    assert_eq!(kept.read_minutes(now(10).wall), []);
    // The next ones take its place.
    kept.set_minutes(now(20), used(60));
    assert_eq!(kept.read_minutes(now(20).wall), used(61));
}

/// The desk phone in each site.
const STAYS: &str = "d3f9c2a81b7e4d605";
const REMOVED: &str = "d0000000000000e0e";

/// The server has just sent it, with one more desk phone.
fn with_another_phone(revision: u64) -> Chosen {
    let mut site = Site::clone(&numbered(revision));
    let mut phone = site.extensions[0].devices[0].clone();
    phone.id = types::DeviceId::parse(REMOVED).unwrap();
    site.extensions[1].devices.push(phone);
    sent(Arc::new(site))
}

/// Two good ones.
fn two_with_another_phone() -> (MadeUp, Kept<MadeUp>) {
    let files = MadeUp::default();
    let (mut kept, _) = start_on("this", &files);
    for revision in [1, 2] {
        kept.uses(at(100 * revision), with_another_phone(revision));
        kept.due(at(100 * revision + 60));
    }
    (files, kept)
}

fn has_removed(site: &Site) -> bool {
    phones_of(site).iter().any(|phone| phone == REMOVED)
}

#[test]
fn a_phone_that_was_removed_stays_out_of_every_site_from_the_disk() {
    let (files, mut kept) = two_with_another_phone();
    assert!(has_removed(&start(&copy(&files)).1.unwrap()));
    kept.announce(new_site(3));
    // The engine fails with the new one, and then with one after the other.
    let mut had = Vec::new();
    let mut look = |site: &Arc<Site>| {
        assert_eq!(phones_of(site), [STAYS]);
        had.push(told(Some(Arc::clone(site))).unwrap());
        had.dedup();
    };
    loop {
        let (kept, site) = start_on("this", &files);
        let site = site.unwrap();
        if kept.has_no_list() {
            break;
        }
        look(&site);
    }
    let (mut kept, _) = start(&files);
    let machine = kept.record.machine.clone().unwrap();
    look(next_try(&mut kept, 600).unwrap().site());
    look(&start_on(&machine, &files).1.unwrap());
    let twice = [Told::Cut(2), Told::Cut(1)];
    assert_eq!(had, [&twice[..], &[Told::Small(2)], &twice].concat());

    // The disk was slow at the start, and the other threads did not take the new one.
    for fails in [0..0, 0..usize::MAX] {
        let (files, _) = two_with_another_phone();
        let (mut kept, _) = start(&files);
        kept.came_too_late(at(100));
        let late = kept.try_again(at(101)).unwrap();
        assert_eq!(told_of(Some(&late)), whole(2));
        files.fail(fails);
        kept.announce(new_site(3));
        kept.take_back(at(102));
        let late = kept.try_again(at(103)).unwrap();
        assert_eq!(told_of(Some(&late)), cut(2));
        assert_eq!(phones_of(late.site()), [STAYS]);
    }

    // The new one works, and is damaged later.
    let (files, mut kept) = two_with_another_phone();
    kept.uses(at(300), new_site(3));
    break_file(&files, CURRENT);
    let site = start(&files).1.unwrap();
    assert_eq!(phones_of(&site), [STAYS]);
    assert_eq!(told(Some(site)), cut(2));
}

/// The engine can fail between any two steps, and the disk can be full. The new list is there
/// before a start names the new site.
#[test]
fn no_site_is_whole_once_the_disk_has_heard_of_a_newer_one() {
    let (files, mut kept) = two_with_another_phone();
    let before = files.steps();
    kept.announce(new_site(3));
    let steps = files.steps() - before;
    let mut had = [0; 3];
    for step in 0..=steps {
        let (files, mut kept) = two_with_another_phone();
        files.fail(step..usize::MAX);
        kept.announce(new_site(3));
        files.fail(0..0);
        for _ in 0..3 {
            let (kept, site) = start_on("this", &files);
            let is_out = !has_removed(site.as_deref().unwrap());
            let is_known = kept.failed_with() == Some(3);
            let expected = if is_out { cut(2) } else { whole(2) };
            assert_eq!(told(site), expected, "{step}");
            assert!(is_out || !is_known);
            had[usize::from(is_known) + usize::from(is_out)] += 1;
        }
    }
    assert!(had.iter().all(|times| *times > 0), "{had:?}");
}

#[test]
fn a_list_that_was_not_saved_is_saved_later() {
    let (files, mut kept) = two_with_another_phone();
    // Only the first step for the list, which comes before the site.
    files.fail(0..1);
    kept.uses(at(300), new_site(3));
    assert!(kept.saved().is_none());
    assert_eq!(kept.next_due(), Some(at(310)));
    let (_, site) = start(&copy(&files));
    let site = site.unwrap();
    assert_eq!(phones_of(&site), [STAYS]);
    assert_eq!(told(Some(site)), cut(3));
    kept.due(at(310));
    assert!(kept.saved().is_some());
    assert_eq!(found(&files), whole(3));
}

/// Whichever site is in use, and whatever the disk did not take before.
#[test]
fn the_list_is_the_one_of_the_last_site_from_the_server() {
    for (is_late, is_taken) in [(false, false), (false, true), (true, false), (true, true)] {
        let (files, mut kept) = two_with_another_phone();
        files.fail(0..1);
        kept.uses(at(300), with_another_phone(3));
        assert_eq!(kept.next_due(), Some(at(310)));
        let new = new_site(4);
        kept.announce(new.clone());
        if is_late {
            kept.due(at(310));
        }
        if is_taken {
            kept.uses(at(311), new);
        } else {
            kept.take_back(at(311));
        }
        assert_eq!(
            (kept.saved().is_some(), kept.is_behind()),
            (is_taken, false)
        );
        let site = start(&files).1.unwrap();
        assert!(!has_removed(&site));
        assert_eq!(told(Some(site)), if is_taken { whole(4) } else { cut(3) });
    }

    // The disk takes it later, when nobody waits for the site any more.
    let (files, mut kept) = two_with_another_phone();
    files.fail(0..usize::MAX);
    kept.announce(new_site(3));
    kept.take_back(at(300));
    files.fail(0..0);
    assert!(kept.is_behind());
    kept.due(at(310));
    assert!(!kept.is_behind());
    let site = start(&files).1.unwrap();
    assert_eq!(phones_of(&site), [STAYS]);
    assert_eq!(told(Some(site)), cut(2));
}

#[test]
fn a_site_is_saved_when_the_next_start_takes_all_of_it() {
    let (files, mut kept) = two_with_another_phone();
    let before = files.steps();
    kept.uses(at(300), new_site(3));
    let steps = files.steps() - before;
    let mut had_only_a_part = 0;
    for step in 0..=steps {
        let (files, mut kept) = two_with_another_phone();
        files.fail(step..usize::MAX);
        kept.uses(at(300), new_site(3));
        let is_saved = kept.saved().is_some();
        assert_eq!(is_saved, step == steps);
        files.fail(0..0);
        let next = found(&copy(&files));
        assert!(!is_saved || next == whole(3));
        had_only_a_part += usize::from(next == cut(3));
        kept.due(at(310));
        assert!(kept.saved().is_some());
        assert_eq!(found(&files), whole(3));
    }
    // The site and the list were there, and the note was not.
    assert!(had_only_a_part > 0);

    // The disk hears of another one, at once or a moment later, and nobody takes that.
    for fails in [0..0, 0..1] {
        kept.uses(at(300), new_site(3));
        assert!(kept.saved().is_some());
        files.fail(fails);
        kept.announce(new_site(4));
        kept.take_back(at(301));
        assert!(kept.saved().is_none());
        assert_eq!(found(&files), cut(3));
    }
    kept.uses(at(302), new_site(5));
    assert!(kept.saved().is_some());

    // The note says the same as before, whatever else is new in it.
    files.fail(0..usize::MAX);
    kept.due(at(362));
    assert!(kept.is_behind() && kept.saved().is_some());
    assert_eq!(found(&files), whole(5));

    // Nobody can say how much of another one is there, and later all of it is.
    let (files, mut kept) = two_with_another_phone();
    let before = files.steps();
    kept.announce(new_site(3));
    let steps = files.steps() - before;
    for step in 0..=steps {
        let (files, mut kept) = two_with_another_phone();
        assert!(kept.saved().is_some());
        files.fail(step..usize::MAX);
        kept.announce(new_site(3));
        kept.take_back(at(300));
        assert!(kept.saved().is_none(), "{step}");
        files.fail(0..0);
        kept.due(at(310));
        assert!(kept.saved().is_none(), "{step}");
        assert_eq!(found(&files), cut(2));
    }
}

/// Two minutes are enough for a whole site to be a good one.
#[test]
fn what_is_left_of_a_site_changes_nothing_on_the_disk() {
    let contents = |files: &MadeUp| {
        let paths = files.all().into_iter();
        let others = paths.filter(|path| ![RECORD, PHONES].contains(&&**path));
        let read = |path: String| {
            let bytes = files.read(&path, usize::MAX).ok()?;
            Some((path, bytes))
        };
        others.filter_map(read).collect::<Vec<_>>()
    };
    let has_no_list = || {
        let files = two_sites();
        files.remove(LIST).unwrap();
        (files, cut(2))
    };
    let was_taken_back = || {
        let files = two_sites();
        start(&files).0.announce(new_site(3));
        (files, cut(2))
    };
    let has_damage = || {
        let files = two_sites();
        break_file(&files, CURRENT);
        (files, cut(1))
    };
    let gets_another_try = || {
        let files = with_only_the_small_one();
        update(&files);
        (files, cut(2))
    };
    for (files, expected) in [
        has_no_list(),
        was_taken_back(),
        has_damage(),
        gets_another_try(),
    ] {
        // It must not make one either.
        files.remove(EMERGENCY).unwrap();
        let before = contents(&files);
        let (mut kept, site) = start(&files);
        assert_eq!(told(site), expected);
        kept.set_phones(now(5), phones(1));
        let good = kept.record.good;
        for seconds in 0..=120 {
            kept.due(at(seconds));
        }
        assert_eq!(kept.record.good, good);
        kept.end(at(121));
        assert!(contents(&files) == before, "{expected:?}");
        assert_eq!(found(&files), expected);
    }
}

#[test]
fn without_a_list_that_can_be_read_no_phone_counts() {
    let look = |files: &MadeUp| {
        let (kept, site) = start(&copy(files));
        let count = phones_of(site.as_deref().unwrap()).len();
        assert_eq!(kept.has_no_list(), count == 0);
        (told(site), count)
    };
    let only_aside = |files: &MadeUp| files::rename(files, LIST, LIST_ASIDE).unwrap();
    let too_long = vec![b' '; LIST_BYTES + 1];
    for (files, with_aside, without) in [
        (two_sites(), (whole(2), 3), cut(2)),
        (with_only_the_small_one(), (only_small(2), 0), only_small(2)),
    ] {
        for content in [&b"{}"[..], &[], &too_long[..]] {
            let files = copy(&files);
            only_aside(&files);
            // The one that was put aside counts if there is no other, and only for a whole site.
            assert_eq!(look(&files), with_aside);
            files::replace(&files, LIST, content).unwrap();
            assert_eq!(look(&files), (without, 0));
        }
        let list = files::read(&files, LIST, LIST_BYTES).unwrap().unwrap();
        let damaged = copy(&files);
        only_aside(&damaged);
        files::replace(&damaged, LIST, &list).unwrap();
        break_file(&damaged, LIST);
        assert_eq!(look(&damaged), (without, 0));

        // The next one from the server ends it.
        let (mut kept, _) = start(&damaged);
        kept.uses(at(5), new_site(3));
        assert!(!kept.has_no_list());
        assert_eq!(found(&damaged), whole(3));
        assert!(!damaged.all().iter().any(|path| path == LIST_ASIDE));
    }
}

/// Then another file may be easier to read.
#[test]
fn a_panic_counts_as_a_file_that_cannot_be_read() {
    for (path, expected) in [(CURRENT, cut(1)), (LIST, cut(2))] {
        let files = two_sites();
        files.panic_at(path);
        let (kept, site) = start(&files);
        assert_eq!(kept.has_no_list(), path == LIST);
        assert_eq!(told(site), expected);
    }
}

/// Somebody may have copied it there in need.
#[test]
fn a_whole_site_in_the_place_of_the_small_one_counts_as_little() {
    let files = with_only_the_small_one();
    let whole = serde_json::to_vec(&*numbered(3)).unwrap();
    files::replace(&files, EMERGENCY, &whole).unwrap();
    let (_, site) = start(&copy(&files));
    let site = site.unwrap();
    assert_eq!(phones_of(&site), [STAYS]);
    assert_eq!(told(Some(site)), only_small(3));
    files.remove(LIST).unwrap();
    let (kept, site) = start(&files);
    assert!(kept.has_no_list());
    assert_eq!(*site.unwrap(), numbered(3).for_emergency());
}

/// Each with the longest name.
#[test]
fn the_list_has_room_for_as_many_phones_as_there_can_be() {
    let files = MadeUp::default();
    let mut site = ::link::sample::largest();
    let office = site.offices[0].id;
    let devices = site.extensions.iter_mut().flat_map(|it| &mut it.devices);
    for device in devices {
        device.kind = types::DeviceKind::Desk;
        device.connection_key = None;
        device.office = Some(office);
    }
    assert_eq!(phones_of(&site).len(), limits::DEVICES);
    let site = Arc::new(site);
    start(&files).0.uses(at(0), sent(Arc::clone(&site)));
    assert_eq!(start(&files).1, Some(site));
    let bytes = files.read(LIST, usize::MAX).unwrap().unwrap().len();
    println!("{bytes} bytes");
    assert!(bytes < LIST_BYTES / 2);
}

/// Then the server must not be told that the engine has all of it.
#[test]
fn what_is_left_of_a_site_never_counts_as_one_of_the_server() {
    assert!(Chosen::new(numbered(0)).is_none());
    let small = numbered(3).for_emergency();
    assert!(Chosen::new(Arc::new(small)).is_none());
}

/// Somebody could switch it every 10 seconds, and no site would ever be a good one.
#[test]
fn who_is_away_does_not_begin_the_minute_anew() {
    let away = |revision: u64| {
        let mut site = Site::clone(&numbered(3));
        site.revision = revision;
        site.extensions[0].away = revision.is_multiple_of(2);
        sent(Arc::new(site))
    };
    let revision_of = |files: &MadeUp| start(&copy(files)).1.unwrap().revision;
    let before = |files: &MadeUp| {
        let files = copy(files);
        break_file(&files, CURRENT);
        found(&files)
    };
    let files = two_sites();
    let (mut kept, _) = start_on("this", &files);
    kept.uses(at(100), new_site(3));
    for n in 1..=5 {
        kept.uses(at(100 + 10 * n), away(3 + n));
        assert_eq!(kept.next_due(), Some(at(160)));
        // They do not push out the one before the first of them.
        assert_eq!((revision_of(&files), before(&files)), (3 + n, cut(2)));
    }
    let last = away(9);
    kept.due(at(160));
    kept.uses(at(200), last.clone());
    assert_eq!(kept.next_due(), None);
    assert_eq!(kept.record.good, Some(last.named.sum));
    assert_eq!((revision_of(&files), before(&files)), (9, cut(2)));

    // Anything else does, and the last one of these is the one before it.
    kept.uses(at(210), new_site(10));
    assert_eq!(kept.next_due(), Some(at(270)));
    assert_eq!((found(&files), before(&files)), (whole(10), cut(3)));

    // Nobody knows yet how the apps do.
    let files = two_sites();
    break_file(&files, LIST);
    let (mut kept, _) = start(&files);
    kept.due(at(60));
    kept.uses(at(100), new_site(2));
    assert_eq!(kept.next_due(), Some(at(160)));

    // The first one of them never came to the disk.
    let files = two_sites();
    let (mut kept, _) = start(&files);
    files.fail(0..usize::MAX);
    kept.uses(at(100), new_site(3));
    files.fail(0..0);
    kept.uses(at(105), away(4));
    kept.uses(at(106), away(5));
    assert_eq!((revision_of(&files), before(&files)), (5, cut(2)));

    // Or the first one did, and the second one did not.
    let files = two_sites();
    let (mut kept, _) = start(&files);
    kept.uses(at(100), new_site(3));
    kept.due(at(160));
    files.fail(0..usize::MAX);
    kept.uses(at(200), away(4));
    files.fail(0..0);
    assert_eq!(revision_of(&files), 3);
    kept.uses(at(201), away(5));
    assert_eq!((revision_of(&files), before(&files)), (5, cut(2)));
}

fn on(machine: &str) -> Machine {
    Machine {
        here: Id::parse(machine),
        confirmed: None,
    }
}

fn without_lines(revision: u64) -> Chosen {
    let mut site = Site::clone(&numbered(revision));
    site.trunks.clear();
    site.numbers.clear();
    site.emergency.clear();
    let shows = site.extensions.iter_mut().map(|it| &mut it.shows);
    shows.for_each(|it| *it = None);
    sent(Arc::new(site))
}

/// Somebody has started a copy of the server, to look at something or after a restore. If both
/// signed in, each of them would take the calls of the other.
#[test]
fn a_copy_never_signs_in_by_itself() {
    let files = MadeUp::default();
    let (mut kept, site) = start(&files);
    assert!(site.is_none());
    assert!(kept.may_sign_in(&on("first")));
    kept.uses(at(0), new_site(1));
    kept.due(at(60));
    kept.end(at(61));

    let copied = copy(&files);
    for revision in 1..4 {
        let (mut kept, site) = start(&copied);
        assert_eq!(told(site), whole(revision));
        let said = log_of(|| assert!(!kept.may_sign_in(&on("second"))));
        let warning = kept.about_machine().unwrap();
        assert!(said.contains(warning), "{said}");
        // Its server brings it a site, and all goes well for an hour.
        kept.uses(at(5), new_site(revision + 1));
        kept.due(at(60 * 60));
        kept.end(at(60 * 60));
    }
    let (mut kept, _) = start(&files);
    let said = log_of(|| assert!(kept.may_sign_in(&on("first"))));
    assert_eq!((kept.about_machine(), said.as_str()), (None, ""));

    // Somebody says that the first one is off for good.
    let (mut kept, _) = start(&copied);
    let confirmed = Machine {
        confirmed: Id::parse("second"),
        ..on("second")
    };
    assert!(kept.may_sign_in(&confirmed));
    let (mut kept, _) = start(&copy(&copied));
    assert!(kept.may_sign_in(&on("second")));
}

/// The engine before this one did not write down for which machine its disk is.
#[test]
fn a_disk_that_names_no_machine_is_right_for_this_one_only_if_it_had_no_line() {
    for (site, expected) in [(without_lines(1), true), (new_site(1), false)] {
        let files = MadeUp::default();
        let (mut kept, _) = start(&files);
        kept.uses(at(0), site);
        kept.end(at(1));
        for _ in 0..2 {
            let (mut kept, site) = start(&files);
            assert!(site.is_some());
            assert_eq!(kept.may_sign_in(&on("this")), expected);
            assert_eq!(kept.about_machine().is_none(), expected);
        }
        let (mut kept, _) = start(&files);
        assert!(!kept.may_sign_in(&on("another")));
    }

    // What there was is damaged, or only a part of it is left. Nobody knows what it had.
    for break_all in [true, false] {
        let files = MadeUp::default();
        let (mut kept, _) = start(&files);
        kept.uses(at(0), new_site(1));
        kept.due(at(60));
        kept.end(at(61));
        let sites = files
            .all()
            .into_iter()
            .filter(|it| it.starts_with("sites/") && it.ends_with(".json"));
        let sites: Vec<_> = sites.filter(|it| break_all || it != EMERGENCY).collect();
        sites.iter().for_each(|site| break_file(&files, site));
        let (mut kept, site) = start(&files);
        assert_eq!(site.is_none(), break_all);
        assert!(!kept.may_sign_in(&on("this")));
    }
}

/// Without lines there is nothing to say, unless they will not work later either.
#[test]
fn the_log_says_what_is_wrong_with_the_machine_only_if_there_are_lines() {
    for (site, is_said) in [(without_lines(1), false), (new_site(1), true)] {
        let files = MadeUp::default();
        let (mut kept, _) = start(&files);
        assert!(kept.may_sign_in(&on("this")));
        kept.uses(at(0), site);
        kept.end(at(1));
        let (mut kept, _) = start(&files);
        // No unit has written which one this is.
        let said = log_of(|| assert!(kept.may_sign_in(&Machine::default())));
        assert_eq!(!said.is_empty(), is_said, "{said}");
        assert!(kept.about_machine().is_some());
        let said = log_of(|| assert!(!kept.may_sign_in(&on("another"))));
        assert!(!said.is_empty());
    }
}

/// Until it is written, a copy of this disk would look like a new one.
#[test]
fn a_disk_that_is_full_hears_later_for_which_machine_it_is() {
    let files = MadeUp::default();
    let (mut kept, _) = start(&files);
    files.fail(0..usize::MAX);
    assert!(kept.may_sign_in(&on("this")));
    assert!(kept.is_behind());
    let is_written = || files.all().iter().any(|file| file == "machine");
    assert!(!is_written());
    files.fail(0..0);
    kept.due(kept.next_due().unwrap());
    assert!(is_written() && !kept.is_behind());
    let (mut kept, _) = start(&files);
    assert!(!kept.may_sign_in(&on("another")));
}
