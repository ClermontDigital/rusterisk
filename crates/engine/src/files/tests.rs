use std::{
    fs::{self, Permissions},
    os::unix::fs::{PermissionsExt, symlink},
    process::Command,
};

use tempfile::TempDir;
use types::Repeatable;

use super::{made_up::MadeUp, *};

const FILE: &str = "sites/1/current.json";
const MOST: usize = 100;

fn folder() -> (TempDir, Folder) {
    let place = TempDir::new().unwrap();
    // As Docker makes it.
    fs::set_permissions(place.path(), Permissions::from_mode(0o755)).unwrap();
    let folder = Folder::open(place.path()).unwrap();
    (place, folder)
}

fn mode(path: impl AsRef<Path>) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

/// Whether something is left of an attempt.
fn has_remains(files: &MadeUp) -> bool {
    files.all().iter().any(|path| path.ends_with(".new"))
}

/// The power fails before each step in turn, many times each.
#[test]
fn a_power_cut_leaves_the_old_content_or_the_new_one() {
    let mut random = Repeatable::new(1);
    for old in [None, Some(&b"old"[..])] {
        let begin = || {
            let files = MadeUp::default();
            if let Some(old) = old {
                replace(&files, FILE, old).unwrap();
            }
            files
        };
        let files = begin();
        let before = files.steps();
        replace(&files, FILE, b"the new one").unwrap();
        let steps = files.steps() - before;
        let (mut had_old, mut had_new) = (0, 0);
        for step in 0..=steps {
            for _ in 0..100 {
                let files = begin();
                files.fail(step..usize::MAX);
                let result = replace(&files, FILE, b"the new one");
                assert_eq!(result.is_ok(), step == steps);

                let files = files.power_cut(&mut random);
                let found = read(&files, FILE, MOST).unwrap();
                if found.as_deref() == Some(b"the new one") {
                    had_new += 1;
                } else {
                    assert_eq!(found.as_deref(), old, "after step {step}");
                    assert_ne!(step, steps, "it said that it was saved");
                    had_old += 1;
                }
                // Whatever the attempt has left behind, the next one works.
                replace(&files, FILE, b"the next one").unwrap();
                let files = files.power_cut(&mut random);
                let found = read(&files, FILE, MOST).unwrap();
                assert_eq!(found.as_deref(), Some(&b"the next one"[..]));
                assert!(!has_remains(&files), "{:?}", files.all());
            }
        }
        assert!(had_old > 100 && had_new > 100, "{had_old} {had_new}");
    }
}

/// Such as one that has no space left for a moment.
#[test]
fn a_step_that_fails_leaves_nothing_behind() {
    let files = MadeUp::default();
    replace(&files, FILE, b"old").unwrap();
    let before = files.steps();
    replace(&files, FILE, b"old").unwrap();
    let steps = files.steps() - before;
    for step in 0..steps {
        replace(&files, FILE, b"old").unwrap();
        files.fail(step..step + 1);
        assert!(replace(&files, FILE, b"new").is_err());
        let found = read(&files, FILE, MOST).unwrap().unwrap();
        assert!([&b"old"[..], b"new"].contains(&&found[..]), "{found:?}");
        assert!(!has_remains(&files), "{:?}", files.all());
    }
    assert_eq!(files.names("sites").unwrap(), ["1"]);
    assert_eq!(files.names("sites/1").unwrap(), ["current.json"]);
}

#[test]
fn what_has_changed_since_is_not_read() {
    let changes: [fn(&mut Vec<u8>); 6] = [
        |bytes| bytes[70] ^= 1,
        |bytes| bytes[0] ^= 1,
        |bytes| bytes[64] = b' ',
        |bytes| bytes.truncate(66),
        |bytes| bytes.push(b' '),
        Vec::clear,
    ];
    for change in changes {
        let files = MadeUp::default();
        assert!(read(&files, FILE, MOST).unwrap().is_none());
        replace(&files, FILE, b"\"content\"").unwrap();
        let found: Option<String> = read_json(&files, FILE, MOST).unwrap();
        assert_eq!(found.as_deref(), Some("content"));
        files.damage(FILE, change);
        let error = read(&files, FILE, MOST).unwrap_err();
        assert_eq!(error.to_string(), "it is damaged");
    }
    let files = MadeUp::default();
    replace_json(&files, FILE, &"secret").unwrap();
    let error = read_json::<u8>(&files, FILE, MOST).unwrap_err().to_string();
    assert!(
        error.contains("line 1") && !error.contains("secret"),
        "{error}"
    );
}

#[test]
fn only_the_owner_can_read_what_is_kept() {
    let (place, folder) = folder();
    let at = |path: &str| place.path().join(path);
    replace(&folder, FILE, b"first").unwrap();
    replace(&folder, FILE, b"second").unwrap();
    folder.create("sites/log").unwrap();
    folder.append("sites/log", b"one ").unwrap();
    folder.append("sites/log", b"two").unwrap();
    folder.save("sites/log").unwrap();

    assert_eq!(read(&folder, FILE, 6).unwrap().unwrap(), b"second");
    assert_eq!(fs::read(at("sites/log")).unwrap(), b"one two");
    for path in ["", "sites", "sites/1"] {
        assert_eq!(mode(at(path)), 0o700, "{path}");
    }
    for path in ["lock", FILE, "sites/log"] {
        assert_eq!(mode(at(path)), 0o600, "{path}");
    }
    let mut names = folder.names("sites").unwrap();
    names.sort();
    assert_eq!(names, ["1", "log"]);
    assert_eq!(folder.names("sites/1").unwrap(), ["current.json"]);
    assert_eq!(folder.names("no/where").unwrap(), Vec::<String>::new());

    assert!(folder.create("sites/log").is_err());
    folder.remove("sites/log").unwrap();
    folder.remove("sites/log").unwrap();
    assert!(folder.read("sites/log", MOST).unwrap().is_none());
    assert!(folder.append("sites/log", b"three").is_err());
}

/// Messages are for the server as well. The group is handed down by the folder of whoever has made
/// it, so the engine leaves the rights of that one alone.
#[test]
fn the_group_can_read_what_is_for_it() {
    let place = TempDir::new().unwrap();
    fs::set_permissions(place.path(), Permissions::from_mode(0o2750)).unwrap();
    let folder = Folder::open_for_group(place.path());
    folder.make_folder("box").unwrap();
    folder.make_folder("box").unwrap();
    folder.create("box/message.part").unwrap();
    folder.append("box/message.part", b"0000 sound").unwrap();
    folder.write_over("box/message.part", b"head").unwrap();
    folder.save("box/message.part").unwrap();
    folder
        .rename("box/message.part", "box/message.wav")
        .unwrap();

    let at = |path: &str| place.path().join(path);
    assert_eq!(fs::read(at("box/message.wav")).unwrap(), b"head sound");
    assert_eq!(mode(place.path()), 0o2750);
    assert_eq!(mode(at("box")) & 0o777, 0o750);
    assert_eq!(mode(at("box/message.wav")), 0o640);
    assert_eq!(folder.names("").unwrap(), ["box"]);

    assert_eq!(folder.size("box/message.wav").unwrap(), Some(10));
    symlink(at("box/message.wav"), at("box/link")).unwrap();
    for other in ["box", "box/link", "box/none", "no/where"] {
        assert_eq!(folder.size(other).unwrap(), None, "{other}");
    }
    assert!(folder.write_over("box/none", b"head").is_err());
    assert!(folder.write_over("box/link", b"head").is_err());

    assert!(folder.remove_folder("box").is_err());
    folder.remove("box/link").unwrap();
    folder.remove("box/message.wav").unwrap();
    folder.remove_folder("box").unwrap();
    folder.remove_folder("box").unwrap();
    assert!(!at("box").exists());
    assert!(folder.free().unwrap() > 0);
}

#[test]
fn a_file_that_is_too_long_is_not_read() {
    let (place, folder) = folder();
    fs::write(place.path().join("log"), "12345").unwrap();
    assert_eq!(folder.read("log", 5).unwrap().unwrap(), b"12345");
    let error = folder.read("log", 4).unwrap_err().to_string();
    assert_eq!(error, "it is longer than 4 bytes");
    // It takes no space on the disk, and would take all of the memory.
    let file = File::create(place.path().join("huge")).unwrap();
    file.set_len(1 << 40).unwrap();
    assert!(folder.read("huge", MOST).is_err());
}

/// Whoever restores a volume may bring anything along.
#[test]
fn what_is_no_file_of_ours_is_neither_followed_nor_waited_for() {
    let elsewhere = TempDir::new().unwrap();
    let theirs = elsewhere.path().join("current.json");
    fs::write(&theirs, "theirs").unwrap();
    let (place, folder) = folder();
    let at = |path: &str| place.path().join(path);

    symlink(&theirs, at("link.json")).unwrap();
    assert!(folder.read("link.json", MOST).is_err());
    assert!(folder.append("link.json", b"ours").is_err());
    // It is replaced itself, and so is one with the name of the next attempt.
    symlink(&theirs, at("link.json.new")).unwrap();
    replace(&folder, "link.json", b"ours").unwrap();
    assert_eq!(read(&folder, "link.json", MOST).unwrap().unwrap(), b"ours");
    assert!(fs::symlink_metadata(at("link.json")).unwrap().is_file());

    symlink(elsewhere.path(), at("sites")).unwrap();
    assert!(folder.read("sites/current.json", MOST).is_err());
    assert!(folder.names("sites").is_err());
    assert!(replace(&folder, "sites/current.json", b"ours").is_err());
    assert!(folder.remove("sites/current.json").is_err());
    assert_eq!(fs::read(&theirs).unwrap(), b"theirs");
    assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 1);

    let made = Command::new("mkfifo").arg(at("pipe")).status().unwrap();
    assert!(made.success());
    let error = folder.read("pipe", MOST).unwrap_err().to_string();
    assert_eq!(error, "it is not a file");
    assert!(folder.read("lock", MOST).unwrap().unwrap().is_empty());
    fs::create_dir(at("folder")).unwrap();
    assert!(folder.read("folder", MOST).is_err());
    assert!(folder.remove("folder").is_err());
}

#[test]
fn only_one_engine_can_have_it() {
    let (place, folder) = folder();
    assert!(Folder::open(place.path()).is_err());
    drop(folder);
    let again = Folder::open(place.path()).unwrap();
    assert!(Folder::open(place.path()).is_err());
    drop(again);
    // A disk that can only be read has the lock of an earlier time.
    let lock = place.path().join("lock");
    fs::set_permissions(lock, Permissions::from_mode(0o400)).unwrap();
    let read_only = Folder::open(place.path()).unwrap();
    assert!(Folder::open(place.path()).is_err());
    drop(read_only);
}

#[test]
fn only_one_engine_can_open_a_socket() {
    let place = TempDir::new().unwrap();
    let at = |name: &str| place.path().join(name);
    let first = lock_beside(&at("engine.sock")).unwrap();
    assert!(first.is_some());
    assert!(lock_beside(&at("engine.sock")).is_err());
    assert!(lock_beside(&at("other.sock")).unwrap().is_some());
    // Whoever can open it can lock it, so nobody else can.
    let lock = fs::metadata(at("engine.sock.lock")).unwrap();
    assert_eq!(lock.permissions().mode() & 0o777, 0o600);
    drop(first);
    assert!(lock_beside(&at("engine.sock")).unwrap().is_some());
    // Without its folder there is no socket either, and calls go on.
    assert!(lock_beside(&at("nowhere/engine.sock")).unwrap().is_none());
}

/// Calls matter more than what is kept of them.
#[test]
fn without_a_folder_everything_says_why_it_fails() {
    let place = TempDir::new().unwrap();
    fs::write(place.path().join("file"), "").unwrap();
    symlink(place.path(), place.path().join("link")).unwrap();
    for (name, why) in [
        ("nowhere", "No such file"),
        ("file", "Not a directory"),
        ("link", ""),
    ] {
        let folder = Folder::open(&place.path().join(name)).unwrap();
        let error = replace(&folder, FILE, b"content").unwrap_err().to_string();
        assert!(error.contains(why), "{error}");
        assert!(folder.save("").is_err());
        assert!(folder.free().is_err());
    }
}
