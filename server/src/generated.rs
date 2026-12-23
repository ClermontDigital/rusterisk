//! What each generated file contains, and keeping the files on disk that way.

use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use thiserror::Error;

use crate::{
    conf::{ConfFile, Part, Refused, Template},
    db::{Device, Extension},
    files,
    types::{DeviceKind, ExtensionNumber, REALM},
};

pub const AMI_USER: &str = "rusterisk";

const MANAGER_USERS: &str = "manager_users.conf";
const DEVICES: &str = "pjsip_devices.conf";
const DIRECTORY: &str = "directory.conf";

const FILE_MODE: u32 = 0o640;
/// The group is Asterisk's. The extra bit gives new files that group too.
const DIR_MODE: u32 = 0o2750;

#[derive(Debug, Error)]
pub enum WriteError {
    #[error("cannot write {file}: {source}")]
    Io {
        file: &'static str,
        source: io::Error,
        /// Asterisk has no older version of the file to carry on with.
        missing: bool,
    },
    #[error("refused to write {file}: {source}")]
    Refused { file: &'static str, source: Refused },
}

#[derive(Debug, Clone)]
pub struct GeneratedFiles {
    dir: PathBuf,
}

/// What all the files should contain. They are made and checked together, so that they always
/// describe the same moment.
#[derive(Debug, Clone)]
pub struct FileSet([(&'static str, String); 3]);

impl FileSet {
    pub fn new(ami_secret: &str, extensions: &[Extension]) -> Result<Self, WriteError> {
        let of = |file, text: Result<String, Refused>| {
            text.map(|text| (file, text))
                .map_err(|source| WriteError::Refused { file, source })
        };
        Ok(Self([
            // First, because it counts from the moment it is written: Asterisk reads it on every
            // call, and a removed phone can no longer call anyone.
            of(DIRECTORY, directory(extensions))?,
            of(DEVICES, pjsip_devices(extensions))?,
            of(MANAGER_USERS, manager_users(ami_secret))?,
        ]))
    }
}

impl GeneratedFiles {
    pub fn new(dir: PathBuf) -> io::Result<Self> {
        files::ensure_dir(&dir, DIR_MODE)?;
        Ok(Self { dir })
    }

    /// Whether files from an earlier run describe any phone or extension. Changes nothing.
    pub fn describe_anything(dir: &Path) -> io::Result<bool> {
        for file in [DEVICES, DIRECTORY] {
            match fs::read_to_string(dir.join(file)) {
                Ok(text) if text.lines().any(|line| line.trim_start().starts_with('[')) => {
                    return Ok(true);
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Ok(false)
    }

    /// Writes the files that are missing or different, and says whether there were any. A file
    /// that cannot be written does not keep the others from being right.
    pub fn restore(&self, set: &FileSet) -> Result<bool, WriteError> {
        let mut changed = false;
        let mut failure: Option<WriteError> = None;
        for (file, text) in &set.0 {
            let path = self.dir.join(file);
            if is_as_written(&path, text) {
                continue;
            }
            match files::write_atomic(&path, text, FILE_MODE) {
                Ok(()) => changed = true,
                Err(source) => {
                    let missing = !path.exists();
                    // One that is missing matters more than one that is out of date.
                    if missing || failure.is_none() {
                        failure = Some(WriteError::Io {
                            file,
                            source,
                            missing,
                        });
                    }
                }
            }
        }
        failure.map_or(Ok(changed), Err)
    }
}

fn is_as_written(path: &Path, text: &str) -> bool {
    let mode = fs::metadata(path).map(|data| data.permissions().mode() & 0o777);
    mode.is_ok_and(|mode| mode == FILE_MODE)
        && fs::read(path).is_ok_and(|found| found == text.as_bytes())
}

fn manager_users(secret: &str) -> Result<String, Refused> {
    let mut file = ConfFile::new();
    file.section(AMI_USER, None)?;
    file.set("secret", &[Part::Text(secret)])?;
    // Enough to reload. Signing in and a ping need no permission. "system" would also allow a
    // reload, but with it loading modules, adding dialplan and hanging up calls.
    file.set("write", &[Part::Fixed("config")])?;
    // Nobody may connect from anywhere. Asterisk's entrypoint adds the network it listens on:
    // only it knows that network at every start, and a stale one here would lock us out.
    file.set("deny", &[Part::Fixed("0.0.0.0/0")])?;
    file.set("deny", &[Part::Fixed("::/0")])?;
    Ok(file.finish())
}

fn pjsip_devices(extensions: &[Extension]) -> Result<String, Refused> {
    let mut file = ConfFile::new();
    for extension in extensions {
        for device in &extension.devices {
            pjsip_device(&mut file, extension, device)?;
        }
    }
    Ok(file.finish())
}

fn pjsip_device(
    file: &mut ConfFile,
    extension: &Extension,
    device: &Device,
) -> Result<(), Refused> {
    let username = device.username.as_str();
    let template = match device.kind {
        DeviceKind::Desk => Template::EndpointDesk,
        DeviceKind::Mobile => Template::EndpointMobile,
    };
    file.section(username, Some(template))?;
    file.set("type", &[Part::Fixed("endpoint")])?;
    file.set("auth", &[Part::Text(username)])?;
    file.set("aors", &[Part::Text(username)])?;
    file.set(
        "callerid",
        &[
            Part::Fixed("\""),
            Part::Text(extension.name.as_str()),
            Part::Fixed("\" <"),
            Part::Text(extension.number.as_str()),
            Part::Fixed(">"),
        ],
    )?;

    file.section(username, Some(Template::AuthBase))?;
    file.set("type", &[Part::Fixed("auth")])?;
    file.set("username", &[Part::Text(username)])?;
    file.set("realm", &[Part::Fixed(REALM)])?;
    file.set(
        "password_digest",
        &[Part::Fixed("MD5:"), Part::Text(device.digest.expose())],
    )?;

    file.section(username, Some(Template::AorBase))?;
    file.set("type", &[Part::Fixed("aor")])
}

fn directory(extensions: &[Extension]) -> Result<String, Refused> {
    let mut file = ConfFile::new();
    for Extension {
        number,
        name,
        devices,
    } in extensions
    {
        directory_entry(&mut file, number, name.as_str(), devices)?;
    }
    // The way back, from a phone to its extension. A phone without an entry can only reach
    // emergency numbers.
    for extension in extensions {
        for device in &extension.devices {
            file.section(device.username.as_str(), None)?;
            file.set("extension", &[Part::Text(extension.number.as_str())])?;
        }
    }
    Ok(file.finish())
}

fn directory_entry(
    file: &mut ConfFile,
    number: &ExtensionNumber,
    name: &str,
    devices: &[Device],
) -> Result<(), Refused> {
    file.section(number.as_str(), None)?;
    // Always there: it is how the dialplan knows that the extension exists.
    file.set("name", &[Part::Text(name)])?;
    for (key, kind) in [("desk", DeviceKind::Desk), ("mobile", DeviceKind::Mobile)] {
        let mut list = Vec::new();
        for device in devices.iter().filter(|device| device.kind == kind) {
            list.push(Part::Fixed(if list.is_empty() {
                "PJSIP/"
            } else {
                "&PJSIP/"
            }));
            list.push(Part::Text(device.username.as_str()));
        }
        if !list.is_empty() {
            file.set(key, &list)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::{
        conf::reader::{Section, read},
        types::{DeviceName, DeviceUsername, DisplayName, Platform, SipDigest},
    };

    fn device(username: &str, kind: DeviceKind) -> Device {
        Device {
            username: DeviceUsername::parse(username).unwrap(),
            kind,
            name: (kind == DeviceKind::Mobile).then(|| DeviceName::parse("x;[y]").unwrap()),
            platform: (kind == DeviceKind::Mobile).then_some(Platform::Ios),
            created_at: std::time::UNIX_EPOCH,
            digest: SipDigest::parse("0123456789abcdef0123456789abcdef").unwrap(),
        }
    }

    fn reception() -> Extension {
        Extension {
            number: ExtensionNumber::parse("101").unwrap(),
            name: DisplayName::parse("Reception").unwrap(),
            devices: vec![
                device("d3f9c2a81b7e4d605", DeviceKind::Desk),
                device("d0011223344556677", DeviceKind::Mobile),
            ],
        }
    }

    #[test]
    fn devices_look_like_the_contract() {
        let text = pjsip_devices(&[reception()]).unwrap();
        assert!(
            text.contains(
                "
[d3f9c2a81b7e4d605](endpoint-desk)
type=endpoint
auth=d3f9c2a81b7e4d605
aors=d3f9c2a81b7e4d605
callerid=\"Reception\" <101>

[d3f9c2a81b7e4d605](auth-base)
type=auth
username=d3f9c2a81b7e4d605
realm=rusterisk
password_digest=MD5:0123456789abcdef0123456789abcdef

[d3f9c2a81b7e4d605](aor-base)
type=aor

[d0011223344556677](endpoint-mobile)
"
            ),
            "{text}"
        );
    }

    #[test]
    fn directory_looks_like_the_contract() {
        let with = |number: &str, devices| Extension {
            number: ExtensionNumber::parse(number).unwrap(),
            devices,
            ..reception()
        };
        let text = directory(&[
            reception(),
            with(
                "102",
                vec![
                    device("d1111111111111111", DeviceKind::Mobile),
                    device("d1111111111111112", DeviceKind::Mobile),
                ],
            ),
            with(
                "103",
                vec![
                    device("d2222222222222222", DeviceKind::Desk),
                    device("d2222222222222223", DeviceKind::Desk),
                ],
            ),
            with("104", Vec::new()),
        ])
        .unwrap();
        let (_, sections) = text.split_once("\n\n").unwrap();
        assert_eq!(
            sections,
            "\
[101]
name=Reception
desk=PJSIP/d3f9c2a81b7e4d605
mobile=PJSIP/d0011223344556677

[102]
name=Reception
mobile=PJSIP/d1111111111111111&PJSIP/d1111111111111112

[103]
name=Reception
desk=PJSIP/d2222222222222222&PJSIP/d2222222222222223

[104]
name=Reception

[d3f9c2a81b7e4d605]
extension=101

[d0011223344556677]
extension=101

[d1111111111111111]
extension=102

[d1111111111111112]
extension=102

[d2222222222222222]
extension=103

[d2222222222222223]
extension=103
"
        );
    }

    #[test]
    fn the_control_user_may_do_little_and_from_nowhere() {
        let secret = "ab".repeat(32);
        let sections = read(&manager_users(&secret).unwrap());
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].name, "rusterisk");
        let values: Vec<(&str, &str)> = sections[0]
            .values
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        assert_eq!(
            values,
            [
                ("secret", secret.as_str()),
                ("write", "config"),
                ("deny", "0.0.0.0/0"),
                ("deny", "::/0"),
            ]
        );
    }

    const SECRET: &str = "abababababababababababababababab";

    fn set(extensions: &[Extension]) -> FileSet {
        FileSet::new(SECRET, extensions).unwrap()
    }

    fn setup() -> (tempfile::TempDir, PathBuf, GeneratedFiles) {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("generated");
        let files = GeneratedFiles::new(dir.clone()).unwrap();
        (root, dir, files)
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn files_are_written_with_the_mode_in_the_contract() {
        let (_root, dir, files) = setup();
        assert!(files.restore(&set(&[reception()])).unwrap());
        let mut names = Vec::new();
        for entry in fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            assert_eq!(mode(&entry.path()), 0o640);
            names.push(entry.file_name().into_string().unwrap());
        }
        names.sort();
        assert_eq!(names, [DIRECTORY, MANAGER_USERS, DEVICES]);
        assert_eq!(mode(&dir), 0o750);
    }

    #[test]
    fn only_what_is_missing_or_different_is_written() {
        let (_root, dir, files) = setup();
        let set = set(&[reception()]);
        files.restore(&set).unwrap();
        assert!(!files.restore(&set).unwrap());

        let written = |name| fs::metadata(dir.join(name)).unwrap().modified().unwrap();
        let untouched = written(MANAGER_USERS);
        let good = fs::read(dir.join(DIRECTORY)).unwrap();
        fs::remove_file(dir.join(DIRECTORY)).unwrap();
        fs::write(dir.join(DEVICES), "[someone](endpoint-desk)\n").unwrap();
        assert!(files.restore(&set).unwrap());
        assert_eq!(fs::read(dir.join(DIRECTORY)).unwrap(), good);
        let devices = fs::read_to_string(dir.join(DEVICES)).unwrap();
        assert!(!devices.contains("someone"));
        assert_eq!(written(MANAGER_USERS), untouched);

        fs::set_permissions(dir.join(DEVICES), fs::Permissions::from_mode(0o600)).unwrap();
        assert!(files.restore(&set).unwrap());
        assert_eq!(mode(&dir.join(DEVICES)), 0o640);
    }

    #[test]
    fn one_file_that_cannot_be_written_does_not_hold_up_the_others() {
        // A directory in the way makes the write fail. The file counts as there: something is.
        for (blocked, fine) in [(DEVICES, DIRECTORY), (DIRECTORY, DEVICES)] {
            let (_root, dir, files) = setup();
            fs::create_dir(dir.join(blocked)).unwrap();
            let error = files.restore(&set(&[reception()])).unwrap_err();
            let WriteError::Io { file, missing, .. } = error else {
                panic!("{error}");
            };
            assert_eq!((file, missing), (blocked, false));
            let text = fs::read_to_string(dir.join(fine)).unwrap();
            assert!(text.contains("d3f9c2a81b7e4d605"));
        }
        let (_root, dir, files) = setup();
        fs::remove_dir(&dir).unwrap();
        let error = files.restore(&set(&[])).unwrap_err();
        assert!(matches!(error, WriteError::Io { missing: true, .. }));
    }

    #[test]
    fn earlier_files_are_recognised() {
        let (_root, dir, files) = setup();
        let anything = |dir: &Path| GeneratedFiles::describe_anything(dir).unwrap();
        assert!(!anything(&dir));
        assert!(!anything(&dir.join("missing")));
        files.restore(&set(&[])).unwrap();
        assert!(!anything(&dir));
        files.restore(&set(&[reception()])).unwrap();
        assert!(anything(&dir));
        // An extension without phones is worth keeping too.
        let extension = Extension {
            devices: Vec::new(),
            ..reception()
        };
        files.restore(&set(&[extension])).unwrap();
        assert!(anything(&dir));
    }

    #[test]
    fn a_full_extension_fits_on_one_line() {
        let extension = Extension {
            devices: vec![
                device("d0011223344556677", DeviceKind::Mobile);
                usize::try_from(crate::db::MAX_DEVICES_PER_EXTENSION).unwrap()
            ],
            ..reception()
        };
        let text = directory(&[extension]).unwrap();
        // Asterisk also holds the looked up value in a 4096 byte variable.
        assert!(text.lines().all(|line| line.len() < 1024));
    }

    fn any_extension() -> impl Strategy<Value = Extension> {
        let device = ("d[0-9a-f]{16}", any::<bool>()).prop_map(|(username, mobile)| {
            device(
                &username,
                if mobile {
                    DeviceKind::Mobile
                } else {
                    DeviceKind::Desk
                },
            )
        });
        (
            "[1-9][0-9]{1,5}".prop_filter_map("a number", |n| ExtensionNumber::parse(&n).ok()),
            proptest::collection::vec(any::<char>(), 1..80).prop_filter_map("a name", |chars| {
                let allowed = |c: &char| DisplayName::parse(&format!("a{c}a")).is_ok();
                let name: String = chars.into_iter().filter(allowed).collect();
                DisplayName::parse(&name).ok()
            }),
            proptest::collection::vec(device, 0..4),
        )
            .prop_map(|(number, name, devices)| Extension {
                number,
                name,
                devices,
            })
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            failure_persistence: None,
            max_local_rejects: 1_000_000,
            ..ProptestConfig::default()
        })]

        /// Asterisk lets a device without `auth=` call without signing in.
        #[test]
        fn every_device_must_sign_in(
            extensions in proptest::collection::vec(any_extension(), 0..4),
        ) {
            let sections = read(&pjsip_devices(&extensions).unwrap());
            let of_type = |kind| sections.iter().filter(move |s| s.get("type") == kind);
            let devices: usize = extensions.iter().map(|e| e.devices.len()).sum();
            prop_assert_eq!(of_type("endpoint").count(), devices);
            for endpoint in of_type("endpoint") {
                // `get` fails the test when the line is missing or there twice.
                prop_assert_eq!(endpoint.get("auth"), endpoint.name.as_str());
                let auth = of_type("auth").find(|auth| auth.name == endpoint.name);
                let auth = auth.expect("the section that auth= refers to");
                prop_assert_eq!(auth.get("username"), endpoint.name.as_str());
                prop_assert_eq!(auth.get("realm"), REALM);
                let digest = auth.get("password_digest").strip_prefix("MD5:");
                prop_assert!(digest.is_some_and(|d| crate::types::is_lower_hex(d, 32)));
            }
            // Nothing in the file is of a kind this test does not know.
            prop_assert_eq!(sections.len(), devices * 3);
        }

        /// No name that passes the rules can change what else is in the files.
        #[test]
        fn every_valid_name_survives(extensions in proptest::collection::vec(any_extension(), 0..4)) {
            let devices = read(&pjsip_devices(&extensions).unwrap());
            let entries = read(&directory(&extensions).unwrap());
            let all: Vec<(&Extension, &Device)> = extensions
                .iter()
                .flat_map(|e| e.devices.iter().map(move |d| (e, d)))
                .collect();
            prop_assert_eq!(devices.len(), all.len() * 3);
            for (sections, (extension, device)) in devices.chunks(3).zip(&all) {
                prop_assert!(sections.iter().all(|s: &Section| s.name == device.username.as_str()));
                let caller = format!("\"{}\" <{}>", extension.name, extension.number);
                prop_assert_eq!(sections[0].get("callerid"), caller);
            }
            prop_assert_eq!(entries.len(), extensions.len() + all.len());
            for (entry, (extension, device)) in entries[extensions.len()..].iter().zip(&all) {
                prop_assert_eq!(&entry.name, device.username.as_str());
                prop_assert_eq!(entry.get("extension"), extension.number.as_str());
            }
            for (entry, extension) in entries.iter().zip(&extensions) {
                prop_assert_eq!(&entry.name, extension.number.as_str());
                prop_assert_eq!(entry.get("name"), extension.name.as_str());
                for (key, kind) in [("desk", DeviceKind::Desk), ("mobile", DeviceKind::Mobile)] {
                    let expected: Vec<String> = extension
                        .devices
                        .iter()
                        .filter(|d| d.kind == kind)
                        .map(|d| format!("PJSIP/{}", d.username))
                        .collect();
                    let found = entry.values.iter().find(|(name, _)| name == key);
                    let found = found.map(|(_, value)| value.clone());
                    prop_assert_eq!(found, (!expected.is_empty()).then(|| expected.join("&")));
                }
            }
        }
    }
}
