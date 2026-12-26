//! What the front is told from outside: the environment, read once at the start.

use std::{
    env,
    error::Error,
    fmt::{self, Display, Formatter},
    io,
    net::{Ipv4Addr, SocketAddrV4},
    path::PathBuf,
};

use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use rustls::pki_types::ServerName;

use crate::limits::{self, Numbers};

const FRONT: &str = "RUSTERISK_FRONT";
const NAME: &str = "RUSTERISK_NAME";
const PHONES_NAME: &str = "RUSTERISK_PHONES_NAME";
// Only for tests.
const LISTEN: &str = "RUSTERISK_TEST_LISTEN";
const SOCKET: &str = "RUSTERISK_TEST_SOCKET";
const APPS_SOCKET: &str = "RUSTERISK_TEST_APPS_SOCKET";
const TLS: &str = "RUSTERISK_TEST_TLS";
const PROBLEM: &str = "RUSTERISK_TEST_PROBLEM";

/// Where the certificates of this front lie: `current.pem`, `previous.pem`, and for desk phones
/// `roots.pem`, for pages `proof.pem` while a name is being proved.
const TLS_FOLDER: &str = "/tls";
/// Where the front writes the one file that it writes.
const PROBLEM_FOLDER: &str = "/problem";

/// The front runs twice, and this says as which.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// TLS for desk phones. Passes them on to the engine.
    Phones,
    /// TLS for pages. Passes them on to the server.
    Web,
}

impl Role {
    pub fn numbers(self) -> &'static Numbers {
        match self {
            Self::Phones => &limits::PHONES,
            Self::Web => &limits::WEB,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Phones => "phones",
            Self::Web => "web",
        }
    }

    /// The port inside the container. Pages are published as 443.
    fn port(self) -> u16 {
        match self {
            Self::Phones => 5061,
            Self::Web => 8443,
        }
    }

    /// The socket of the engine or of the server. Its folder is a volume that both have.
    fn socket(self) -> &'static str {
        match self {
            Self::Phones => "/run/phones/phones.sock",
            Self::Web => "/run/web/web.sock",
        }
    }

    /// Where the engine takes apps and pages that want to be phones. They come to the port for
    /// pages, so only that front has it.
    fn apps_socket(self) -> Option<&'static str> {
        match self {
            Self::Phones => None,
            Self::Web => Some("/run/apps/ws.sock"),
        }
    }
}

/// Why the front cannot start, for the person who has to do something about it.
#[derive(Debug)]
pub enum StartError {
    Setting { name: &'static str, reason: String },
    Port { at: SocketAddrV4, error: io::Error },
    OpenFiles { allowed: u64 },
    System(io::Error),
}

impl Display for StartError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Setting { name, reason } => write!(f, "{name}: {reason}"),
            Self::Port { at, error } => {
                let (address, port) = (at.ip(), at.port());
                write!(f, "TCP port {port} on {address} cannot be opened: {error}")
            }
            Self::OpenFiles { allowed } => {
                let needed = limits::OPEN_FILES;
                write!(
                    f,
                    "the system allows this program {allowed} open files, and it needs {needed}"
                )
            }
            Self::System(error) => write!(f, "the system does not give what is needed: {error}"),
        }
    }
}

impl Error for StartError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub role: Role,
    /// The name that clients have to ask for, in small letters.
    pub name: String,
    /// For pages, the name of the desk phones if the site has one, because a proof can be for
    /// either.
    pub other_name: Option<String>,
    pub listen: SocketAddrV4,
    pub socket: PathBuf,
    /// The socket of the engine for apps and pages, for the front that has one.
    pub apps: Option<PathBuf>,
    pub tls: PathBuf,
    pub problem: PathBuf,
    /// Whether one of the settings is set that are only for tests. No installed front has
    /// one, so a front that has says so.
    pub for_tests: bool,
}

fn wrong(name: &'static str, reason: impl Display) -> StartError {
    let reason = reason.to_string();
    StartError::Setting { name, reason }
}

/// A name as clients send it: small letters, and never an address.
pub fn client_name(setting: &'static str, value: &str) -> Result<String, StartError> {
    let name = value.to_ascii_lowercase();
    let is_name = matches!(
        ServerName::try_from(name.as_str()),
        Ok(ServerName::DnsName(_))
    );
    if !is_name || name.ends_with('.') {
        let reason = format!("has to be a name such as pbx.example, not {value:?}");
        return Err(wrong(setting, reason));
    }
    Ok(name)
}

type Lookup<'a> = &'a dyn Fn(&'static str) -> Result<Option<String>, StartError>;

/// An empty variable counts as not set, which is how Compose passes one that is not set.
fn get(lookup: Lookup<'_>, name: &'static str) -> Result<Option<String>, StartError> {
    Ok(lookup(name)?.filter(|value| !value.is_empty()))
}

fn needed(lookup: Lookup<'_>, name: &'static str) -> Result<String, StartError> {
    get(lookup, name)?.ok_or_else(|| wrong(name, "is not set, and this front needs it"))
}

fn folder(lookup: Lookup<'_>, name: &'static str, usual: &str) -> Result<PathBuf, StartError> {
    let set = get(lookup, name)?;
    Ok(set.map_or_else(|| PathBuf::from(usual), PathBuf::from))
}

impl Settings {
    pub fn from_env() -> Result<Self, StartError> {
        Self::from_lookup(&|name| match env::var(name) {
            Ok(value) => Ok(Some(value)),
            Err(env::VarError::NotPresent) => Ok(None),
            Err(env::VarError::NotUnicode(_)) => Err(wrong(name, "is not UTF-8")),
        })
    }

    fn from_lookup(lookup: Lookup<'_>) -> Result<Self, StartError> {
        let role = match needed(lookup, FRONT)?.as_str() {
            "phones" => Role::Phones,
            "web" => Role::Web,
            other => {
                let reason = format!("has to be phones or web, not {other:?}");
                return Err(wrong(FRONT, reason));
            }
        };
        let phones_name = match get(lookup, PHONES_NAME)? {
            Some(value) => Some(client_name(PHONES_NAME, &value)?),
            None => None,
        };
        let (name, other_name) = match role {
            Role::Phones => {
                let missing = || wrong(PHONES_NAME, "is not set, and this front needs it");
                (phones_name.ok_or_else(missing)?, None)
            }
            Role::Web => (client_name(NAME, &needed(lookup, NAME)?)?, phones_name),
        };
        if other_name.as_ref() == Some(&name) {
            // The certificate of one would be good for the other.
            let reason = format!("has to be another name than {NAME}");
            return Err(wrong(PHONES_NAME, reason));
        }
        let listen = match get(lookup, LISTEN)? {
            Some(value) => {
                let parsed: Result<SocketAddrV4, _> = value.parse();
                let reason = format!("is no address and port: {value:?}");
                parsed.map_err(|_| wrong(LISTEN, reason))?
            }
            None => SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, role.port()),
        };
        let mut for_tests = false;
        for only in [LISTEN, SOCKET, APPS_SOCKET, TLS, PROBLEM] {
            for_tests |= get(lookup, only)?.is_some();
        }
        let apps = match role.apps_socket() {
            Some(usual) => Some(folder(lookup, APPS_SOCKET, usual)?),
            None => None,
        };
        Ok(Self {
            role,
            name,
            other_name,
            listen,
            socket: folder(lookup, SOCKET, role.socket())?,
            apps,
            tls: folder(lookup, TLS, TLS_FOLDER)?,
            problem: folder(lookup, PROBLEM, PROBLEM_FOLDER)?,
            for_tests,
        })
    }
}

/// Every connection is two open files. Some systems allow a program few, unless it asks.
pub fn allow_open_files() -> Result<(), StartError> {
    let needed = limits::OPEN_FILES;
    let Rlimit { current, maximum } = getrlimit(Resource::Nofile);
    if current.is_none_or(|current| current >= needed) {
        return Ok(());
    }
    if let Some(allowed) = maximum.filter(|maximum| *maximum < needed) {
        return Err(StartError::OpenFiles { allowed });
    }
    let current = Some(needed);
    setrlimit(Resource::Nofile, Rlimit { current, maximum })
        .map_err(|error| StartError::System(error.into()))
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
    fn each_front_has_its_port_its_socket_and_its_name() {
        let phones = settings(&[(FRONT, "phones"), (PHONES_NAME, "Phones.PBX.example")]).unwrap();
        assert_eq!(phones.role, Role::Phones);
        assert_eq!(phones.name, "phones.pbx.example");
        assert_eq!(phones.other_name, None);
        assert_eq!(phones.listen.to_string(), "0.0.0.0:5061");
        assert_eq!(phones.socket, PathBuf::from("/run/phones/phones.sock"));
        assert_eq!(phones.apps, None);
        assert_eq!(phones.tls, PathBuf::from("/tls"));
        assert_eq!(phones.problem, PathBuf::from("/problem"));
        assert!(!phones.for_tests);

        let web = settings(&[(FRONT, "web"), (NAME, "pbx.example")]).unwrap();
        assert_eq!(web.role, Role::Web);
        assert_eq!(web.name, "pbx.example");
        assert_eq!(web.other_name, None);
        assert_eq!(web.listen.to_string(), "0.0.0.0:8443");
        assert_eq!(web.socket, PathBuf::from("/run/web/web.sock"));
        assert_eq!(web.apps, Some(PathBuf::from("/run/apps/ws.sock")));

        // The name of the desk phones is for a proof, and the name of the pages is nothing to the
        // front of the desk phones.
        let both = [(NAME, "pbx.example"), (PHONES_NAME, "phones.pbx.example")];
        let web = settings(&[&[(FRONT, "web")][..], &both].concat()).unwrap();
        assert_eq!(web.name, "pbx.example");
        assert_eq!(web.other_name.as_deref(), Some("phones.pbx.example"));
        let phones = settings(&[&[(FRONT, "phones")][..], &both].concat()).unwrap();
        assert_eq!(phones.name, "phones.pbx.example");
        assert_eq!(phones.other_name, None);
    }

    #[test]
    fn what_is_wrong_is_said_with_its_name() {
        let cases: [(&[(&str, &str)], &str); 9] = [
            (&[], "RUSTERISK_FRONT: is not set"),
            (&[(FRONT, "")], "RUSTERISK_FRONT: is not set"),
            (
                &[(FRONT, "both")],
                "RUSTERISK_FRONT: has to be phones or web, not \"both\"",
            ),
            (&[(FRONT, "phones")], "RUSTERISK_PHONES_NAME: is not set"),
            (
                &[(FRONT, "phones"), (NAME, "pbx.example")],
                "RUSTERISK_PHONES_NAME: is not set",
            ),
            (
                &[(FRONT, "web"), (PHONES_NAME, "p.example")],
                "RUSTERISK_NAME: is not set",
            ),
            (
                &[(FRONT, "web"), (NAME, "192.0.2.1")],
                "RUSTERISK_NAME: has to be a name such as pbx.example, not \"192.0.2.1\"",
            ),
            (
                &[(FRONT, "phones"), (PHONES_NAME, "pbx.example.")],
                "RUSTERISK_PHONES_NAME: has to be a name",
            ),
            (
                &[
                    (FRONT, "web"),
                    (NAME, "pbx.example"),
                    (PHONES_NAME, "PBX.example"),
                ],
                "RUSTERISK_PHONES_NAME: has to be another name than RUSTERISK_NAME",
            ),
        ];
        for (set, expected) in cases {
            let error = settings(set).unwrap_err();
            assert!(error.starts_with(expected), "{error}");
        }
        for bad in ["a b", "", " pbx.example", "pbx..example", "-"] {
            let set = [(FRONT, "phones"), (PHONES_NAME, bad)];
            assert!(settings(&set).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_test_can_put_everything_somewhere_else() {
        let set = [
            (FRONT, "web"),
            (NAME, "pbx.example"),
            (LISTEN, "127.0.0.1:0"),
            (SOCKET, "/tmp/a/web.sock"),
            (APPS_SOCKET, "/tmp/a/ws.sock"),
            (TLS, "/tmp/a/tls"),
            (PROBLEM, "/tmp/a/problem"),
        ];
        let web = settings(&set).unwrap();
        assert_eq!(web.listen, SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0));
        assert_eq!(web.socket, PathBuf::from("/tmp/a/web.sock"));
        assert_eq!(web.apps, Some(PathBuf::from("/tmp/a/ws.sock")));
        assert_eq!(web.tls, PathBuf::from("/tmp/a/tls"));
        assert_eq!(web.problem, PathBuf::from("/tmp/a/problem"));
        // Each of them is known as one that no installed front has.
        for only in [LISTEN, SOCKET, APPS_SOCKET, TLS, PROBLEM] {
            let value = if only == LISTEN { "0.0.0.0:1" } else { "/a" };
            let set = [(FRONT, "web"), (NAME, "pbx.example"), (only, value)];
            assert!(settings(&set).unwrap().for_tests, "{only}");
        }
        let error = settings(&[(FRONT, "web"), (NAME, "pbx.example"), (LISTEN, "here")]);
        assert!(
            error
                .unwrap_err()
                .starts_with("RUSTERISK_TEST_LISTEN: is no address")
        );
    }

    #[test]
    fn the_system_allows_enough_open_files() {
        allow_open_files().unwrap();
        let now = getrlimit(Resource::Nofile).current;
        assert!(now.is_none_or(|now| now >= limits::OPEN_FILES));
    }
}
