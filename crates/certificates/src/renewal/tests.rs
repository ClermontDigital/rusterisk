use std::{
    cell::{Cell, RefCell},
    fs,
    os::unix::fs::PermissionsExt,
    time::Instant,
};

use base64::prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD, Engine};
use front::PROOF;
use rustls::{
    RootCertStore,
    pki_types::{CertificateDer, pem::PemObject},
};
use tempfile::TempDir;
use tokio::runtime;

use super::*;
use crate::{
    order::Patience,
    stand_in::{DETAIL, For, Instead, StandIn, now},
};

const NAME: &str = "pbx.example";
const MINUTE: Duration = Duration::from_secs(60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// A site with its folders, an authority of its own, and a clock that only the test moves.
struct Site {
    folder: TempDir,
    authority: StandIn,
    clock: Cell<Timestamp>,
    said: RefCell<Vec<String>>,
    patience: Patience,
}

impl Site {
    fn new() -> Self {
        let folder = TempDir::new().unwrap();
        for name in ["front", "account", "state"] {
            fs::create_dir(folder.path().join(name)).unwrap();
        }
        let at = |name: &str| folder.path().join(name);
        let authority = StandIn::new(NAME, at("front").join(PROOF), at("state").join(STATE));
        let start = i64::try_from(now()).unwrap();
        Self {
            folder,
            authority,
            clock: Cell::new(Timestamp::from_second(start).unwrap()),
            said: RefCell::default(),
            patience: Patience {
                order: Duration::from_secs(60),
                question: Duration::from_secs(5),
                shown: Duration::ZERO,
                again: Duration::from_millis(1),
                done: Duration::from_millis(500),
            },
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn text(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.path(name)).ok()
    }

    /// The names in a folder.
    fn names(&self, folder: &str) -> Vec<String> {
        let entries = fs::read_dir(self.path(folder)).unwrap();
        let mut names: Vec<_> = entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn mode(&self, name: &str) -> u32 {
        let about = fs::metadata(self.path(name)).unwrap();
        about.permissions().mode() & 0o7777
    }

    /// One look of a program that has just started, so nothing here rests on what an earlier one
    /// has in its memory.
    fn look(&self) -> Duration {
        let mut roots = RootCertStore::empty();
        let root = CertificateDer::from_pem_slice(self.authority.root.as_bytes()).unwrap();
        roots.add(root).unwrap();
        let clock = || self.clock.get();
        let say = |line: &dyn Display| self.said.borrow_mut().push(line.to_string());
        let renewal = Renewal {
            name: NAME.to_owned(),
            front: self.path("front"),
            account: self.path("account"),
            state: self.path("state"),
            authority: Authority {
                directory: self.authority.directory.clone(),
                roots,
                patience: self.patience,
            },
            clock: &clock,
            say: &say,
        };
        let runtime = runtime::Builder::new_current_thread().enable_all().build();
        runtime.unwrap().block_on(renewal.look())
    }

    fn pass(&self, time: Duration) {
        self.clock.set(self.clock.get() + time);
    }

    fn orders(&self) -> usize {
        self.authority.seen().orders.len()
    }

    fn state(&self) -> serde_json::Value {
        serde_json::from_str(&self.text("state/state.json").unwrap()).unwrap()
    }

    /// The last line of the log.
    fn last(&self) -> String {
        self.said.borrow().last().cloned().unwrap()
    }

    /// The next certificate lives for so long, from an hour ago.
    fn lives(&self, life: Duration) {
        let mut how = self.authority.how();
        how.begins = seconds(self.clock.get()) - 3600;
        how.ends = how.begins + life.as_secs();
    }

    /// A site with a certificate that is in use.
    fn with_certificate() -> Self {
        let site = Self::new();
        site.lives(90 * DAY);
        site.look();
        assert_eq!(
            (site.orders(), site.names("front")),
            (1, vec![CURRENT.to_owned()])
        );
        site
    }
}

#[test]
fn a_site_without_a_certificate_gets_one() {
    let site = Site::new();
    assert_eq!(site.look(), DAY);

    // The key and then the chain, as the authority gave it. The front takes it.
    let file = site.text("front/current.pem").unwrap();
    let key = file.strip_suffix(&site.authority.seen().given[0]).unwrap();
    assert!(read_key(key.as_bytes()).is_some());
    let at = seconds(site.clock.get());
    assert!(check_current(Role::Web, NAME, &site.path("front"), at).is_ok());
    // The proof has gone, and so has everything that was only on its way.
    assert_eq!(site.names("front"), [CURRENT]);
    assert_eq!(site.names("account"), [ACCOUNT]);
    assert_eq!(site.names("state"), [STATE]);
    // The front reads the first as its group, nobody else reads the second, and the server is
    // somebody else.
    assert_eq!(site.mode("front/current.pem"), 0o640);
    assert_eq!(site.mode("account/account.pem"), 0o600);
    assert_eq!(site.mode("state/state.json"), 0o644);

    let state = site.state();
    assert_eq!(
        (&state["web"]["name"], &state["web"]["tries"]),
        (&NAME.into(), &0.into())
    );
    assert_eq!(state["phones"]["name"], serde_json::Value::Null);
    let seen = site.authority.seen();
    let wanted = serde_json::json!({
        "identifiers": [{"type": "dns", "value": NAME}],
        "profile": "classic",
    });
    assert_eq!(seen.orders, [wanted]);
    // The stand-in has looked at the proof itself.
    assert_eq!(seen.proofs.len(), 1);
    assert!(site.last().contains("is in use"), "{}", site.last());
}

#[test]
fn a_third_of_its_life_later_the_next_one_takes_its_place() {
    // As long as they live in 2026, 2027 and 2028.
    for days in [90, 64, 45] {
        let site = Site::new();
        site.lives(days * DAY);
        site.look();
        let first = site.text("front/current.pem").unwrap();
        let account = site.text("account/account.pem");
        // It has lived for an hour.
        let left = days * DAY / 3 - 60 * MINUTE;
        assert_eq!(site.look(), left, "{days}");
        site.pass(left - Duration::from_secs(1));
        assert_eq!(site.look(), Duration::from_secs(1), "{days}");
        assert_eq!(site.orders(), 1, "{days}");

        site.pass(Duration::from_secs(1));
        site.lives(days * DAY);
        site.look();
        assert_eq!(site.orders(), 2, "{days}");
        assert_eq!(site.text("front/previous.pem").unwrap(), first, "{days}");
        let second = site.text("front/current.pem").unwrap();
        assert!(second != first && second.ends_with(&site.authority.seen().given[1]));
        // The key is a new one as well.
        assert_ne!(second.lines().nth(1), first.lines().nth(1));
        assert_eq!(site.look(), left, "{days}");
        assert_eq!(site.orders(), 2, "{days}");
        // And the account is the same.
        assert_eq!(site.text("account/account.pem"), account, "{days}");
    }
}

#[test]
fn after_a_failure_it_waits_1_10_and_100_minutes_and_then_a_day() {
    let site = Site::new();
    site.authority
        .instead("order", StandIn::problem("rateLimited"));
    let tries = || {
        let doors = &site.authority.seen().doors;
        doors.iter().filter(|door| *door == "order").count()
    };
    for (number, pause) in [MINUTE, 10 * MINUTE, 100 * MINUTE, DAY, DAY, DAY]
        .into_iter()
        .enumerate()
    {
        assert_eq!(site.look(), pause, "{number}");
        assert_eq!(tries(), number + 1);
        // However often it is started meanwhile, there is no other order.
        assert_eq!(site.look(), pause, "{number}");
        site.pass(pause - Duration::from_secs(1));
        assert_eq!(site.look(), Duration::from_secs(1), "{number}");
        assert_eq!(tries(), number + 1);
        site.pass(Duration::from_secs(1));
    }
    assert_eq!(site.state()["web"]["tries"], 6);
    // When it works again, nothing of that is left.
    site.authority.how().instead.clear();
    site.look();
    assert_eq!(site.names("front"), [CURRENT]);
    let web = &site.state()["web"];
    assert_eq!(
        (&web["tries"], &web["trying_since"]),
        (&0.into(), &serde_json::Value::Null)
    );
}

/// A program that ends in the middle of each order would use up in minutes what there is for a week.
#[test]
fn the_try_is_on_the_disk_before_the_order_is_made() {
    let site = Site::new();
    site.look();
    let seen = site.authority.seen();
    let saved = seen.at_orders[0].as_ref().unwrap();
    let saved: serde_json::Value = serde_json::from_str(saved).unwrap();
    assert_eq!(
        (&saved["web"]["name"], &saved["web"]["tries"]),
        (&NAME.into(), &1.into())
    );
}

/// On a disk that is full at that moment. Whoever reads the state would otherwise take the order
/// for one that has failed ever since, for most of the life of the certificate.
#[test]
fn an_order_that_worked_and_was_not_written_down_is_written_down_later() {
    let site = Site::with_certificate();
    let written = site.text("state/state.json").unwrap();
    // As the disk has it when nothing could be saved after the order.
    let at_order = site.authority.seen().at_orders[0].clone().unwrap();
    fs::write(site.path("state/state.json"), at_order).unwrap();
    assert_eq!(site.state()["web"]["tries"], 1);
    assert!(!site.state()["web"]["trying_since"].is_null());

    site.pass(DAY);
    assert!(site.look() > 20 * DAY);
    assert_eq!(site.orders(), 1);
    let state = site.state();
    assert_eq!(state["web"]["tries"], 0);
    assert!(state["web"]["trying_since"].is_null(), "{state}");
    assert_eq!(state["web"]["name"], NAME);
    assert!(
        site.last().starts_with("has written down"),
        "{}",
        site.last()
    );
    // One that says what is so is left as it is.
    fs::write(site.path("state/state.json"), &written).unwrap();
    let said = site.said.borrow().len();
    site.look();
    assert_eq!(site.text("state/state.json").unwrap(), written);
    assert_eq!(site.said.borrow().len(), said);
}

#[test]
fn without_a_place_for_the_try_there_is_no_order() {
    let site = Site::new();
    // Nothing can take the place of a folder that has something in it.
    fs::create_dir_all(site.path("state/state.json/in")).unwrap();
    for _ in 0..3 {
        assert_eq!(site.look(), limits::LOOK);
        assert!(site.last().starts_with("makes no order"), "{}", site.last());
        site.pass(DAY);
    }
    assert_eq!(site.authority.seen().doors, Vec::<String>::new());
    assert_eq!(site.names("state"), [STATE]);
    fs::remove_dir_all(site.path("state/state.json")).unwrap();
    site.look();
    assert_eq!(site.orders(), 1);
}

#[test]
fn what_a_front_would_refuse_is_never_written() {
    let site = Site::with_certificate();
    let first = site.text("front/current.pem");
    let mut pauses = [MINUTE, 10 * MINUTE, 100 * MINUTE, DAY, DAY, DAY].into_iter();
    site.pass(40 * DAY);
    let mut refused = |what: &str, why: &str, change: &dyn Fn()| {
        site.lives(90 * DAY);
        {
            let mut how = site.authority.how();
            (how.key, how.after, how.length) = (For::TheRequest, String::new(), 0);
        }
        change();
        let pause = pauses.next().unwrap();
        assert_eq!(site.look(), pause, "{what}");
        site.pass(pause);
        let said = site.last();
        assert!(
            said.contains("is not used") && said.contains(why),
            "{what}: {said}"
        );
        assert_eq!(site.text("front/current.pem"), first, "{what}");
        assert_eq!(site.names("front"), [CURRENT], "{what}");
    };
    let how = || site.authority.how();
    let ago = seconds(site.clock.get()) - 60;
    refused("ended", "has expired", &|| how().ends = ago);
    refused("somebody's key", "does not fit", &|| {
        how().key = For::Somebody
    });
    let key = new_key().unwrap().serialize_pem();
    refused("a second key", "more than one key", &|| {
        how().after = key.clone()
    });
    let half = "-----BEGIN CERTIFICATE-----\n";
    refused("half", "is cut off", &|| how().after = half.to_owned());
    // Whole and right, and with its key larger than what a front reads.
    refused("too large", "is larger than", &|| {
        how().length = limits::ANSWER
    });
    // The proof is looked at by the name as well, so here the authority remembers the last one.
    refused("another name", "is for another name", &|| {
        let mut how = how();
        (how.name, how.remembers) = ("other.example".to_owned(), true);
    });
    assert_eq!(site.orders(), 7);
}

/// It would be the only one that is left if the new one turns out to be bad.
#[test]
fn one_that_is_no_good_never_takes_the_place_of_the_one_before() {
    let site = Site::with_certificate();
    let good = site.text("front/current.pem").unwrap();
    fs::rename(
        site.path("front/current.pem"),
        site.path("front/previous.pem"),
    )
    .unwrap();
    for bad in ["nothing of the kind", ""] {
        site.pass(DAY);
        fs::write(site.path("front/current.pem"), bad).unwrap();
        site.lives(90 * DAY);
        site.look();
        assert!(
            site.text("front/current.pem")
                .unwrap()
                .contains("CERTIFICATE")
        );
        assert_eq!(site.text("front/previous.pem").as_ref(), Some(&good));
    }
    assert_eq!(site.orders(), 3);
}

#[test]
fn an_authority_that_says_no_or_nothing_leaves_everything_as_it_was() {
    let problem = StandIn::problem;
    let text = |text: &str| Instead::Says(200, String::new(), text.to_owned());
    let unclear = "something that this program does not understand";
    let without = serde_json::json!({
        "identifier": {"type": "dns", "value": NAME}, "status": "pending", "challenges": [],
    });
    for (door, instead, why) in [
        ("directory", problem("serverInternal"), unclear),
        ("directory", text("{}"), unclear),
        ("directory", Instead::NoEnd, "larger than any"),
        (
            "account",
            problem("userActionRequired"),
            "agree to its new terms",
        ),
        (
            "order",
            problem("rejectedIdentifier"),
            "no certificate for this name",
        ),
        ("order", problem("caa"), "a CAA record"),
        ("order", problem("somethingNew"), "does not know"),
        ("order", problem("badNonce"), "several times in a row"),
        ("order", text("<html>"), unclear),
        ("name", text(&"[".repeat(60_000)), unclear),
        (
            "name",
            text(&without.to_string()),
            "takes no proof over port 443",
        ),
        ("ready", problem("malformed"), "does not know"),
        ("state", problem("serverInternal"), "a fault of its own"),
        ("finish", problem("badCSR"), "does not know"),
        ("certificate", Instead::NoEnd, "larger than any"),
        ("certificate", text(""), "has no certificate"),
    ] {
        let site = Site::with_certificate();
        let before = site.text("front/current.pem");
        site.pass(40 * DAY);
        site.lives(90 * DAY);
        site.authority.instead(door, instead);
        assert_eq!(site.look(), MINUTE, "{door}: {why}");
        assert!(site.last().contains(why), "{door}: {}", site.last());
        assert_eq!(site.text("front/current.pem"), before, "{door}: {why}");
        // The proof has gone as well.
        assert_eq!(site.names("front"), [CURRENT], "{door}: {why}");
        assert_eq!(site.state()["web"]["tries"], 1, "{door}: {why}");
    }
}

/// What was wrong stands at the proof, and the order says only that it is over.
#[test]
fn a_proof_that_is_not_taken_says_why() {
    let site = Site::new();
    for (kind, why) in [
        ("connection", "could not reach port 443"),
        ("dns", "in the DNS"),
        ("unauthorized", "did not find our proof"),
    ] {
        site.authority.how().refuses = Some(kind);
        site.look();
        assert!(site.last().contains(why), "{kind}: {}", site.last());
        assert_eq!(site.names("front"), Vec::<String>::new());
        site.pass(DAY);
    }
    // Nothing was asked for after that.
    let seen = site.authority.seen();
    assert_eq!((seen.orders.len(), seen.proofs.len()), (3, 3));
    assert!(!seen.doors.contains(&"finish".to_owned()));
}

#[test]
fn an_authority_that_remembers_a_proof_is_shown_none() {
    let site = Site::new();
    site.authority.how().remembers = true;
    site.look();
    assert_eq!(site.names("front"), [CURRENT]);
    assert!(site.authority.seen().proofs.is_empty());
}

/// The front looks at its files once a second.
#[test]
fn the_authority_looks_only_when_the_front_has_seen_the_proof() {
    let mut site = Site::new();
    site.patience.shown = Duration::from_millis(400);
    site.look();
    let ages = &site.authority.seen().ages;
    assert_eq!(ages.len(), 1);
    assert!(ages[0] >= Duration::from_millis(400), "{ages:?}");
    assert_eq!(Patience::default().shown, limits::SHOWN);
}

#[test]
fn an_order_that_never_ends_is_given_up() {
    let mut site = Site::new();
    // It says that it is still at work, however often it is asked.
    let state = serde_json::json!({
        "status": "processing", "authorizations": [], "finalize": "",
    });
    let state = Instead::Says(200, String::new(), state.to_string());
    let start = Instant::now();
    for (instead, pause) in [(state, MINUTE), (Instead::Nothing, 10 * MINUTE)] {
        site.authority.instead("state", instead);
        assert_eq!(site.look(), pause);
        assert!(site.last().contains("not done in time"), "{}", site.last());
        assert_eq!(site.names("front"), Vec::<String>::new());
        site.pass(pause);
        // And now it says nothing at all, and each question could take for ever.
        site.patience.question = Duration::from_secs(60 * 60);
        site.patience.order = Duration::from_millis(500);
    }
    assert!(start.elapsed() < Duration::from_secs(10));
}

/// Whatever goes well or wrong, a reader of the log finds no key there, and no word that somebody
/// else has chosen.
#[test]
fn no_secret_and_no_word_of_the_authority_gets_into_the_log_or_the_state() {
    let site = Site::new();
    let mut states = Vec::new();
    let mut look = || {
        site.look();
        states.push(site.text("state/state.json").unwrap());
        site.pass(DAY);
    };
    let strange = Instead::Says(200, String::new(), format!(r#"{{"status": "{DETAIL}"}}"#));
    for door in [
        "directory",
        "account",
        "order",
        "name",
        "ready",
        "state",
        "finish",
    ] {
        for instead in [StandIn::problem("caa"), strange.clone()] {
            site.authority.instead(door, instead);
            look();
            site.authority.how().instead.clear();
        }
    }
    site.authority.how().refuses = Some("dns");
    look();
    site.authority.how().refuses = None;
    site.authority.how().after = new_key().unwrap().serialize_pem();
    look();
    site.authority.how().after = String::new();
    fs::write(site.path("state/state.json"), DETAIL).unwrap();
    site.lives(90 * DAY);
    look();
    assert_eq!(site.names("front"), [CURRENT]);

    let seen = site.authority.seen();
    let account = site.text("account/account.pem").unwrap();
    let mut secrets = vec![
        DETAIL.to_owned(),
        "PRIVATE".to_owned(),
        seen.account.clone(),
    ];
    let mut keys = vec![account, site.text("front/current.pem").unwrap()];
    keys.extend(seen.proofs.clone());
    for key in keys {
        // The end of a line, because each of them begins with the same words. And the same as the
        // library would write it.
        let line = key.lines().nth(1).unwrap();
        secrets.push(line[44..].to_owned());
        let bytes = BASE64_STANDARD.decode(line).unwrap();
        secrets.push(BASE64_URL_SAFE_NO_PAD.encode(bytes)[44..].to_owned());
    }
    let said = site.said.borrow().join("\n");
    for secret in secrets {
        assert!(!said.contains(&secret), "{secret} is in {said}");
        for state in &states {
            assert!(!state.contains(&secret), "{secret} is in {state}");
        }
    }
    // The address of the account is no secret, and nobody needs it either.
    assert!(!said.contains("localhost") && !states.concat().contains("localhost"));
}

/// The clock of the machine was wrong, and somebody has put it right.
#[test]
fn a_clock_that_was_wrong_uses_up_nothing_and_holds_up_nothing() {
    let site = Site::with_certificate();
    let right = site.clock.get();
    // Before the certificate began, nobody orders another one.
    site.clock
        .set(Timestamp::from_second(1_000_000_000).unwrap());
    assert!(site.look() > DAY);
    site.clock.set(Timestamp::UNIX_EPOCH - DAY);
    assert!(site.look() > DAY);
    assert_eq!(site.orders(), 1);
    // Long after its end, the authority has none that would be good then.
    site.clock.set(right + 4000 * DAY);
    assert_eq!(site.look(), MINUTE);
    site.clock.set(right);
    assert!(site.look() > DAY);
    assert_eq!(site.orders(), 2);
    assert_eq!(site.names("front"), [CURRENT]);
}

#[test]
fn files_that_nobody_can_read_are_made_anew() {
    let site = Site::with_certificate();
    let account = site.text("account/account.pem").unwrap();
    let other = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P384_SHA384).unwrap();
    for bad in ["", "nothing of the kind", &other.serialize_pem()] {
        site.pass(40 * DAY);
        site.lives(90 * DAY);
        fs::write(site.path("account/account.pem"), bad).unwrap();
        fs::write(site.path("state/state.json"), "x".repeat(5000)).unwrap();
        site.look();
        let new = site.text("account/account.pem").unwrap();
        assert!(read_key(new.as_bytes()).is_some() && new != account);
        assert_eq!(site.mode("account/account.pem"), 0o600);
        assert_eq!(site.state()["web"]["tries"], 0);
    }
    assert_eq!(site.orders(), 4);
    let said = site.said.borrow().join("\n");
    assert!(said.contains("forgets how the orders went, because state.json is too large"));
    assert!(said.contains("makes a new account, because account.pem has no key of the right kind"));
}

#[test]
fn numbers_that_make_no_sense_are_no_fault() {
    let life = |begins, ends| is_due_at(Life { begins, ends });
    assert_eq!(life(300, 600), 400);
    assert_eq!(life(600, 300), 600);
    assert_eq!(life(u64::MAX, u64::MAX), u64::MAX);
    assert_eq!(life(0, u64::MAX), u64::MAX / 3);
    assert_eq!(seconds(Timestamp::MIN), 0);
    assert!(seconds(Timestamp::MAX) > 0);
}
