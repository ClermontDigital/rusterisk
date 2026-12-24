//! The images of the front, as `crates/front/Dockerfile` builds them. Needs Docker.

use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, PoisonError},
    time::Duration,
};

/// The root of the repository, which is what a build is given.
const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/Dockerfile");
/// One build at a time. The second finds done what the first did.
static BUILD: Mutex<()> = Mutex::new(());

pub fn docker(args: &[&str]) -> (bool, String) {
    let output = Command::new("docker").args(args).output().unwrap();
    let said = [output.stdout, output.stderr].concat();
    let said = String::from_utf8_lossy(&said).trim().to_owned();
    (output.status.success(), said)
}

pub fn well(args: &[&str]) -> String {
    let (is_well, said) = docker(args);
    assert!(is_well, "{args:?}: {said}");
    said
}

/// Builds the image of `phones` or of `web`, and gives its name.
pub fn image(role: &str) -> String {
    let name = format!("rusterisk-front-test-{role}");
    let _one = BUILD.lock().unwrap_or_else(PoisonError::into_inner);
    let how = ["--quiet", "--file", FILE, "--target", role, "--tag", &name];
    let build = [&["build"][..], &how, &[ROOT]].concat();
    // Docker Hub sometimes refuses one of GitHub's machines for a moment.
    if !docker(&build).0 {
        std::thread::sleep(Duration::from_secs(60));
        well(&build);
    }
    name
}

/// A container of that image that has not started, by its name. Whoever asks removes it.
pub fn created(image: &str, purpose: &str) -> String {
    let name = format!("{image}-{purpose}-{}", std::process::id());
    well(&["create", "--name", &name, image]);
    name
}

/// The program as it is in the image, taken out of it. Both images hold the same.
pub fn program() -> PathBuf {
    let to = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rusterisk-front");
    let container = created(&image("phones"), "program");
    let from = format!("{container}:/rusterisk-front");
    let copied = docker(&["cp", &from, to.to_str().unwrap()]);
    well(&["rm", &container]);
    assert!(copied.0, "{}", copied.1);
    to
}

/// Something in a container: a file, a folder or a link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// The user and the group that it belongs to.
    pub owner: (u32, u32),
    pub bytes: usize,
}

/// How many bytes everything in a container has together, and what is in it.
pub fn contents(container: &str) -> (usize, Vec<Entry>) {
    let exported = Command::new("docker")
        .args(["export", container])
        .output()
        .unwrap();
    assert!(exported.status.success());
    let text = |field: &[u8]| {
        let end = field.iter().position(|byte| *byte == 0);
        let field = &field[..end.unwrap_or(field.len())];
        String::from_utf8_lossy(field).trim().to_owned()
    };
    let number = |field: &[u8]| usize::from_str_radix(&text(field), 8).unwrap();
    let mut entries = Vec::new();
    // An archive of tar: a head of 512 bytes with the name, the owner and the size, then the
    // content in pieces of 512 bytes. It ends with heads that are empty.
    let mut rest = &exported.stdout[..];
    while rest.len() >= 512 && rest[0] != 0 {
        let (head, after) = rest.split_at(512);
        let bytes = number(&head[124..136]);
        // Not a note of the archive about the entry that follows.
        if ![b'x', b'g'].contains(&head[156]) {
            let owner = (number(&head[108..116]), number(&head[116..124]));
            entries.push(Entry {
                name: text(&head[..100]),
                owner: (owner.0 as u32, owner.1 as u32),
                bytes,
            });
        }
        rest = &after[bytes.div_ceil(512) * 512..];
    }
    (exported.stdout.len(), entries)
}
