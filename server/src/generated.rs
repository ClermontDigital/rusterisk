//! What each generated file contains, and when it is written.

use std::{io, path::PathBuf};

use thiserror::Error;

use crate::{
    conf::{ConfFile, Part, Refused, Template},
    db::{Device, Extension},
    files,
    types::{DeviceKind, ExtensionNumber},
};

pub const AMI_USER: &str = "rusterisk";

const FILE_MODE: u32 = 0o640;
/// The group is Asterisk's. The extra bit gives new files that group too.
const DIR_MODE: u32 = 0o2750;

#[derive(Debug, Error)]
pub enum WriteError {
    #[error("cannot write {file}: {source}")]
    Io {
        file: &'static str,
        source: io::Error,
    },
    #[error("refused to write {file}: {source}")]
    Refused { file: &'static str, source: Refused },
}

#[derive(Debug, Clone)]
pub struct GeneratedFiles {
    dir: PathBuf,
}

impl GeneratedFiles {
    pub fn new(dir: PathBuf) -> io::Result<Self> {
        files::ensure_dir(&dir, DIR_MODE)?;
        Ok(Self { dir })
    }

    pub fn write_manager_users(&self, secret: &str) -> Result<(), WriteError> {
        self.write("manager_users.conf", manager_users(secret))
    }

    /// Writes both files that depend on the database.
    pub fn write_extensions(&self, extensions: &[Extension]) -> Result<(), WriteError> {
        self.write("pjsip_devices.conf", pjsip_devices(extensions))?;
        self.write("directory.conf", directory(extensions))
    }

    fn write(&self, file: &'static str, text: Result<String, Refused>) -> Result<(), WriteError> {
        let text = text.map_err(|source| WriteError::Refused { file, source })?;
        files::write_atomic(&self.dir.join(file), &text, FILE_MODE)
            .map_err(|source| WriteError::Io { file, source })
    }
}

fn manager_users(secret: &str) -> Result<String, Refused> {
    let mut file = ConfFile::new();
    file.section(AMI_USER, None)?;
    file.set("secret", &[Part::Text(secret)])?;
    // Reading "system" and "user" shows registrations and the dialplan's own events. Writing
    // "system" allows a reload. Neither may change files or place calls.
    file.set("read", &[Part::Fixed("system,user")])?;
    file.set("write", &[Part::Fixed("system")])?;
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
    file.set("realm", &[Part::Text(device.realm.as_str())])?;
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
    Ok(file.finish())
}

fn directory_entry(
    file: &mut ConfFile,
    number: &ExtensionNumber,
    name: &str,
    devices: &[Device],
) -> Result<(), Refused> {
    file.section(number.as_str(), None)?;
    file.set("name", &[Part::Text(name)])?;
    let mut dial = Vec::with_capacity(devices.len() * 2);
    for device in devices {
        dial.push(Part::Fixed(if dial.is_empty() {
            "PJSIP/"
        } else {
            "&PJSIP/"
        }));
        dial.push(Part::Text(device.username.as_str()));
    }
    file.set("devices", &dial)
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt};

    use proptest::prelude::*;

    use super::*;
    use crate::{
        conf::reader::{Section, read},
        types::{DeviceName, DeviceUsername, DisplayName, Platform, Realm, SipDigest},
    };

    fn device(username: &str, kind: DeviceKind) -> Device {
        Device {
            username: DeviceUsername::parse(username).unwrap(),
            kind,
            name: (kind == DeviceKind::Mobile).then(|| DeviceName::parse("x;[y]").unwrap()),
            platform: (kind == DeviceKind::Mobile).then_some(Platform::Ios),
            realm: Realm::default(),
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
        let empty = Extension {
            number: ExtensionNumber::parse("102").unwrap(),
            devices: Vec::new(),
            ..reception()
        };
        let text = directory(&[reception(), empty]).unwrap();
        assert!(
            text.ends_with(
                "
[101]
name=Reception
devices=PJSIP/d3f9c2a81b7e4d605&PJSIP/d0011223344556677

[102]
name=Reception
devices=
"
            ),
            "{text}"
        );
    }

    #[test]
    fn the_control_user_cannot_change_files_or_place_calls() {
        let secret = "ab".repeat(32);
        let sections = read(&manager_users(&secret).unwrap());
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].name, "rusterisk");
        assert_eq!(sections[0].get("secret"), secret);
        assert_eq!(sections[0].get("write"), "system");
    }

    #[test]
    fn files_are_written_with_the_mode_in_the_contract() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("generated");
        let files = GeneratedFiles::new(dir.clone()).unwrap();
        files.write_manager_users(&"ab".repeat(32)).unwrap();
        files.write_extensions(&[reception()]).unwrap();
        let mut names = Vec::new();
        for entry in fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            assert_eq!(entry.metadata().unwrap().permissions().mode() & 0o777, 0o640);
            names.push(entry.file_name().into_string().unwrap());
        }
        names.sort();
        assert_eq!(
            names,
            ["directory.conf", "manager_users.conf", "pjsip_devices.conf"]
        );
        let mode = fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o750);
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
            for (sections, (extension, device)) in devices.chunks(3).zip(all) {
                prop_assert!(sections.iter().all(|s: &Section| s.name == device.username.as_str()));
                let caller = format!("\"{}\" <{}>", extension.name, extension.number);
                prop_assert_eq!(sections[0].get("callerid"), caller);
            }
            prop_assert_eq!(entries.len(), extensions.len());
            for (entry, extension) in entries.iter().zip(&extensions) {
                prop_assert_eq!(&entry.name, extension.number.as_str());
                prop_assert_eq!(entry.get("name"), extension.name.as_str());
                prop_assert_eq!(entry.values.len(), 2);
            }
        }
    }
}
