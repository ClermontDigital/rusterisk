//! What the program is told from outside: the environment, read once at the start.

use std::{
    env,
    fmt::Display,
    path::{Path, PathBuf},
};

use front::{StartError, client_name, read};
use instant_acme::LetsEncrypt;
use rustls::{
    RootCertStore,
    pki_types::{CertificateDer, pem::PemObject},
};

const NAME: &str = "RUSTERISK_NAME";
const PHONES_NAME: &str = "RUSTERISK_PHONES_NAME";
// Only for tests.
const DIRECTORY: &str = "RUSTERISK_TEST_DIRECTORY";
const ROOTS: &str = "RUSTERISK_TEST_ROOTS";
const FOLDER: &str = "RUSTERISK_TEST_FOLDER";

pub struct Settings {
    /// The name of the pages, in small letters.
    pub name: String,
    /// Whether the site has a name for desk phones as well.
    pub has_phones: bool,
    /// Where all other folders are.
    pub folder: PathBuf,
    /// Where the authority says what it can be asked, and by whom it has to be vouched for.
    pub directory: String,
    pub roots: RootCertStore,
    /// Whether one of the settings is set that are only for tests. No installed program has one.
    pub for_tests: bool,
}

fn wrong(name: &'static str, reason: impl Display) -> StartError {
    let reason = reason.to_string();
    StartError::Setting { name, reason }
}

/// The authority of a test has a root of its own.
fn roots(file: &Path) -> Result<RootCertStore, StartError> {
    let bytes = read(file).map_err(|refused| wrong(ROOTS, refused))?;
    let mut roots = RootCertStore::empty();
    for root in CertificateDer::pem_slice_iter(&bytes) {
        let root = root.map_err(|_| wrong(ROOTS, "is not in the form of such a file"))?;
        roots.add(root).map_err(|error| wrong(ROOTS, error))?;
    }
    Ok(roots)
}

impl Settings {
    pub fn from_env() -> Result<Self, StartError> {
        Self::from_lookup(&|name| match env::var(name) {
            Ok(value) => Ok(Some(value)),
            Err(env::VarError::NotPresent) => Ok(None),
            Err(env::VarError::NotUnicode(_)) => Err(wrong(name, "is not UTF-8")),
        })
    }

    fn from_lookup(
        lookup: &dyn Fn(&'static str) -> Result<Option<String>, StartError>,
    ) -> Result<Self, StartError> {
        // An empty variable counts as not set, which is how Compose passes one that is not set.
        let get = |name| lookup(name).map(|value| value.filter(|value| !value.is_empty()));
        let name = get(NAME)?.ok_or_else(|| wrong(NAME, "is not set"))?;
        let (directory, known, folder) = (get(DIRECTORY)?, get(ROOTS)?, get(FOLDER)?);
        Ok(Self {
            name: client_name(NAME, &name)?,
            has_phones: get(PHONES_NAME)?.is_some(),
            for_tests: directory.is_some() || known.is_some() || folder.is_some(),
            folder: folder.unwrap_or_else(|| "/".to_owned()).into(),
            directory: directory.unwrap_or_else(|| LetsEncrypt::Production.url().to_owned()),
            roots: match known {
                Some(file) => roots(Path::new(&file))?,
                // The image has no list of its own.
                None => RootCertStore {
                    roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
                },
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(set: &[(&str, &str)]) -> Result<Settings, String> {
        let find = |name: &'static str| {
            let mut all = set.iter();
            Ok(all.find(|(n, _)| *n == name).map(|(_, v)| (*v).to_owned()))
        };
        Settings::from_lookup(&find).map_err(|error| error.to_string())
    }

    #[test]
    fn an_installed_program_needs_only_the_name() {
        let set = [(NAME, "PBX.example"), (PHONES_NAME, ""), (DIRECTORY, "")];
        let settings = settings(&set).unwrap();
        assert_eq!(settings.name, "pbx.example");
        assert!(!settings.has_phones && !settings.for_tests);
        assert_eq!(settings.folder, PathBuf::from("/"));
        // Not the one for tries, whose certificates nobody takes.
        let directory = "https://acme-v02.api.letsencrypt.org/directory";
        assert_eq!(settings.directory, directory);
        assert!(settings.roots.len() > 50);
    }

    #[test]
    fn a_name_that_no_front_would_take_is_refused() {
        for name in ["", "192.0.2.1", "pbx example", "pbx.example."] {
            let error = settings(&[(NAME, name)]).err().unwrap();
            assert!(error.starts_with("RUSTERISK_NAME: "), "{name}: {error}");
        }
        assert!(settings(&[(PHONES_NAME, "phones.pbx.example")]).is_err());
        let both = [(NAME, "pbx.example"), (PHONES_NAME, "phones.pbx.example")];
        assert!(settings(&both).unwrap().has_phones);
    }

    #[test]
    fn whoever_uses_a_setting_for_tests_is_known() {
        for only in [DIRECTORY, FOLDER] {
            let set = [(NAME, "pbx.example"), (only, "/a")];
            assert!(settings(&set).unwrap().for_tests, "{only}");
        }
        let error = settings(&[(NAME, "pbx.example"), (ROOTS, "/none/roots.pem")]);
        let error = error.err().unwrap();
        assert_eq!(error, "RUSTERISK_TEST_ROOTS: is not there");
    }
}
