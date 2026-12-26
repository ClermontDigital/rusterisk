//! Which certificate the front shows.
//!
//! The certificate program, or a person, puts files into one folder: `current.pem` with a key and
//! its chain, `previous.pem` with the one before it, for desk phones `roots.pem`, and for pages
//! `proof.pem` while a name is being proved to an authority. The front looks at them once a
//! second and writes none of them.
//!
//! A new `current.pem` is used only if its key fits, its name is right and, for desk phones, the
//! chain leads to a root in `roots.pem` at that moment. A phone has few roots and no way to learn
//! one, so a chain that it would refuse is worse than the certificate before it. Browsers know
//! more roots than a file here could say, so pages need the key and the name, and a
//! certificate that has not ended: none of them takes one that has.
//!
//! If a new file is not used, the one in use stays. Only a front that has just started and finds
//! nothing that passes takes what it can get: a certificate that has expired still lets a phone
//! through that does not check, and it may have to call 000.
//!
//! The certificate program asks [`check`] before it writes a `current.pem`, and that is the same
//! check. So it never writes one that a front would refuse.

use std::{
    fmt::{self, Display, Formatter},
    fs::{File, Metadata},
    io::{self, Read},
    ops::Deref,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use rustix::{
    fs::{Mode, OFlags},
    io::Errno,
};
use rustls::{
    RootCertStore,
    client::{verify_server_cert_signed_by_trust_anchor, verify_server_name},
    crypto::{CryptoProvider, aws_lc_rs::default_provider},
    pki_types::{
        CertificateDer, PrivateKeyDer, ServerName, UnixTime,
        pem::{PemObject, SectionKind},
    },
    server::ParsedCertificate,
    sign::CertifiedKey,
};
use zeroize::Zeroize;

use crate::{der, limits, settings::Role, time};

pub const CURRENT: &str = "current.pem";
pub const PREVIOUS: &str = "previous.pem";
const ROOTS: &str = "roots.pem";
pub const PROOF: &str = "proof.pem";

/// Why a file is not used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    Missing,
    NotAFile,
    TooLarge,
    Unreadable(io::ErrorKind),
    NotPem,
    Stray,
    NoKey,
    TwoKeys,
    NoCertificate,
    TooManyCertificates,
    Key,
    Certificate,
    KeyDoesNotFit,
    OtherName,
    /// A client would not accept the chain now.
    Chain(&'static str),
    /// The file is good, but the roots are not there.
    Roots(Box<Refused>),
}

impl Display for Refused {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => write!(f, "is not there"),
            Self::NotAFile => write!(f, "is not an ordinary file"),
            Self::TooLarge => write!(f, "is larger than {} bytes", limits::CERTIFICATE_FILE),
            Self::Unreadable(kind) => write!(f, "cannot be read ({kind})"),
            Self::NotPem => write!(f, "is cut off, or is not in the form of such a file"),
            Self::Stray => write!(f, "holds something that is neither a key nor a certificate"),
            Self::NoKey => write!(f, "has no key"),
            Self::TwoKeys => write!(f, "has more than one key"),
            Self::NoCertificate => write!(f, "has no certificate"),
            Self::TooManyCertificates => write!(f, "has too many certificates"),
            Self::Key => write!(f, "has a key that cannot be used"),
            Self::Certificate => write!(f, "has a certificate that cannot be read"),
            Self::KeyDoesNotFit => write!(f, "has a key that does not fit its certificate"),
            Self::OtherName => write!(f, "is for another name"),
            Self::Chain(reason) => write!(f, "{reason}"),
            Self::Roots(refused) => write!(f, "cannot be checked, because {ROOTS} {refused}"),
        }
    }
}

/// Which file it is, and in which state. Another file, or the same one after a change, has
/// another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    device: u64,
    number: u64,
    size: u64,
    /// When its content last changed: the second since 1970, and the rest of it.
    written: (i64, i64),
    /// When anything about it last changed.
    changed: (i64, i64),
}

impl Stamp {
    fn of(about: &Metadata) -> Self {
        Self {
            device: about.dev(),
            number: about.ino(),
            size: about.len(),
            written: (about.mtime(), about.mtime_nsec()),
            changed: (about.ctime(), about.ctime_nsec()),
        }
    }

    /// Whether the file was written within the last hour, and not after this second.
    fn young(&self, now: u64) -> bool {
        let written = u64::try_from(self.written.0).unwrap_or(u64::MAX);
        written <= now && now - written < limits::PROOF_AGE
    }
}

/// Opens a file as what it is: a link is not followed, and a pipe is not waited for. Only an
/// ordinary file of a sane size comes back.
fn open(path: &Path) -> Result<(File, Stamp), Refused> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = match rustix::fs::open(path, flags, Mode::empty()) {
        Ok(file) => File::from(file),
        Err(error) if error == Errno::NOENT => return Err(Refused::Missing),
        // What the system says about a link.
        Err(error) if error == Errno::LOOP => return Err(Refused::NotAFile),
        Err(error) => return Err(Refused::Unreadable(io::Error::from(error).kind())),
    };
    let about = file.metadata();
    let about = about.map_err(|error| Refused::Unreadable(error.kind()))?;
    if !about.is_file() {
        return Err(Refused::NotAFile);
    }
    if about.len() > limits::CERTIFICATE_FILE {
        return Err(Refused::TooLarge);
    }
    Ok((file, Stamp::of(&about)))
}

/// What a file held. A file can hold a key, so this is wiped when it goes: as far as it was
/// filled, because a look at a file shall not cost the memory of the largest one.
pub struct Held(Vec<u8>);

impl Held {
    fn wipe(&mut self) {
        self.0.as_mut_slice().zeroize();
    }
}

impl Deref for Held {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.0
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.wipe();
    }
}

/// What a file holds. It is read into one buffer that has its full size from the start, and
/// that buffer is wiped when it goes. So nothing of the file is left in a smaller buffer that
/// was outgrown, or in memory that was given back.
fn contents(mut file: File) -> Result<Held, Refused> {
    // One more than is allowed, to see whether it has grown since.
    let most = usize::try_from(limits::CERTIFICATE_FILE).unwrap_or(usize::MAX);
    let mut bytes = Held(vec![0; most.saturating_add(1)]);
    let mut have = 0;
    while have < bytes.0.len() {
        let Some(room) = bytes.0.get_mut(have..) else {
            break;
        };
        match file.read(room) {
            Ok(0) => break,
            Ok(more) => have = have.saturating_add(more),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(Refused::Unreadable(error.kind())),
        }
    }
    if have > most {
        return Err(Refused::TooLarge);
    }
    // Nothing was ever written behind this, and the buffer stays as large as it is.
    bytes.0.truncate(have);
    Ok(bytes)
}

/// The whole of a small file that can hold a key, read as a front reads one.
pub fn read(path: &Path) -> Result<Held, Refused> {
    open(path).and_then(|(file, _)| contents(file))
}

/// A key and the certificates of its chain, as far as the file alone says that they are good.
pub struct Loaded {
    pub key: Arc<CertifiedKey>,
    /// The second since 1970 from which the certificate counts.
    begins: u64,
    /// The one at which it ends.
    pub ends: u64,
}

/// Reads a file with one key and its chain, in either order. For a proof, `rustls` is not asked
/// about the certificate, because it refuses the mark that makes it a proof.
fn load(bytes: &[u8], provider: &CryptoProvider, proof: bool) -> Result<Loaded, Refused> {
    let mut key = None;
    let mut chain = Vec::new();
    for section in <(SectionKind, Vec<u8>)>::pem_slice_iter(bytes) {
        let (kind, der) = section.map_err(|_| Refused::NotPem)?;
        match kind {
            SectionKind::Certificate => {
                if chain.len() == limits::CHAIN {
                    return Err(Refused::TooManyCertificates);
                }
                chain.push(CertificateDer::from(der));
            }
            SectionKind::PrivateKey | SectionKind::RsaPrivateKey | SectionKind::EcPrivateKey => {
                let found = PrivateKeyDer::from_pem(kind, der).ok_or(Refused::Stray)?;
                if key.replace(found).is_some() {
                    return Err(Refused::TwoKeys);
                }
            }
            _ => return Err(Refused::Stray),
        }
    }
    let key = key.ok_or(Refused::NoKey)?;
    let key = provider.key_provider.load_private_key(key);
    let key = key.map_err(|_| Refused::Key)?;
    let first = chain.first().ok_or(Refused::NoCertificate)?;
    let read = der::certificate(first).ok_or(Refused::Certificate)?;
    let (begins, ends) = (read.begins, read.ends);
    // The public half of the key is the one that the certificate names.
    let fits = match key.public_key() {
        Some(public) => *public == *read.key,
        None => return Err(Refused::Key),
    };
    if !fits {
        return Err(Refused::KeyDoesNotFit);
    }
    let key = CertifiedKey::new(chain, key);
    if !proof {
        // And `rustls` can read the certificate, and says the same.
        key.keys_match().map_err(|error| match error {
            rustls::Error::InconsistentKeys(_) => Refused::KeyDoesNotFit,
            _ => Refused::Certificate,
        })?;
    }
    let key = Arc::new(key);
    Ok(Loaded { key, begins, ends })
}

/// Reads the roots that desk phones know. Nothing but certificates may be in that file.
fn roots(bytes: &[u8]) -> Result<RootCertStore, Refused> {
    let mut roots = RootCertStore::empty();
    for section in <(SectionKind, Vec<u8>)>::pem_slice_iter(bytes) {
        let (kind, der) = section.map_err(|_| Refused::NotPem)?;
        if kind != SectionKind::Certificate {
            return Err(Refused::Stray);
        }
        if roots.len() == limits::ROOTS {
            return Err(Refused::TooManyCertificates);
        }
        let added = roots.add(CertificateDer::from(der));
        added.map_err(|_| Refused::Certificate)?;
    }
    if roots.is_empty() {
        return Err(Refused::NoCertificate);
    }
    Ok(roots)
}

/// Reads bytes as each kind of file that a front reads, for the program that looks for bytes
/// which it cannot take. What has to be so whatever they are is said here.
#[cfg(feature = "fuzz")]
pub fn fuzz(bytes: &[u8]) {
    use std::sync::LazyLock;

    static PROVIDER: LazyLock<CryptoProvider> = LazyLock::new(default_provider);
    // A file with a key and its chain. Less is asked of a proof, so what is good as a
    // certificate is good as a proof.
    let certificate = load(bytes, &PROVIDER, false);
    let proof = load(bytes, &PROVIDER, true);
    if let Ok(loaded) = &certificate {
        assert!(proof.is_ok());
        let _ = loaded.is_for("pbx.example");
    }
    // A file of roots.
    let _ = roots(bytes);
    // One certificate by itself. Where `rustls` reads it as well, both find the same key in it.
    if let Some(read) = der::certificate(bytes) {
        let der = CertificateDer::from(bytes);
        if let Ok(parsed) = ParsedCertificate::try_from(&der) {
            let key = parsed.subject_public_key_info();
            let found: &[u8] = key.as_ref();
            assert_eq!(found, read.key);
        }
    }
}

/// Why a client that checks would not take a chain, in words that stay the same from one look to
/// the next.
fn chain_word(error: &rustls::Error) -> &'static str {
    use rustls::CertificateError as Of;
    match error {
        rustls::Error::InvalidCertificate(Of::Expired | Of::ExpiredContext { .. }) => "has expired",
        rustls::Error::InvalidCertificate(Of::NotValidYet | Of::NotValidYetContext { .. }) => {
            "does not count yet"
        }
        rustls::Error::InvalidCertificate(Of::UnknownIssuer) => {
            "is signed by somebody whom the roots of desk phones do not lead to"
        }
        _ => "is not what a desk phone accepts",
    }
}

impl Loaded {
    fn is_for(&self, name: &str) -> bool {
        let Some(first) = self.key.cert.first() else {
            return false;
        };
        let (Ok(certificate), Ok(name)) = (
            ParsedCertificate::try_from(first),
            ServerName::try_from(name),
        ) else {
            return false;
        };
        verify_server_name(&certificate, &name).is_ok()
    }

    /// Whether a client that knows these roots and no others accepts the chain at this second.
    fn leads_to(
        &self,
        roots: &RootCertStore,
        now: u64,
        provider: &CryptoProvider,
    ) -> Result<(), rustls::Error> {
        let (first, others) = self
            .key
            .cert
            .split_first()
            .ok_or(rustls::Error::NoCertificatesPresented)?;
        let certificate = ParsedCertificate::try_from(first)?;
        let now = UnixTime::since_unix_epoch(Duration::from_secs(now));
        let known = provider.signature_verification_algorithms.all;
        verify_server_cert_signed_by_trust_anchor(&certificate, roots, others, now, known)
    }

    fn same_as(&self, other: &Self) -> bool {
        self.key.cert == other.key.cert
    }
}

/// Whether a front may show what a file holds, at this second: the name is right and, for desk
/// phones, the chain leads to one of their roots now. For pages it has not ended.
fn may_show(
    role: Role,
    name: &str,
    loaded: &Loaded,
    roots: Result<&RootCertStore, &Refused>,
    now: u64,
    provider: &CryptoProvider,
) -> Result<(), Refused> {
    if !loaded.is_for(name) {
        return Err(Refused::OtherName);
    }
    if role == Role::Phones {
        let roots = roots.map_err(|refused| Refused::Roots(Box::new(refused.clone())))?;
        let led = loaded.leads_to(roots, now, provider);
        led.map_err(|error| Refused::Chain(chain_word(&error)))?;
    } else if now > loaded.ends {
        // So one that has ended does not take the place of one that has not.
        return Err(Refused::Chain("has expired"));
    }
    Ok(())
}

/// From when to when a certificate counts, in seconds since 1970.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Life {
    pub begins: u64,
    pub ends: u64,
}

/// What a front would say to these bytes as the `current.pem` in its folder, at this second.
pub fn check(
    role: Role,
    name: &str,
    folder: &Path,
    file: &[u8],
    now: u64,
) -> Result<Life, Refused> {
    if u64::try_from(file.len()).unwrap_or(u64::MAX) > limits::CERTIFICATE_FILE {
        return Err(Refused::TooLarge);
    }
    let provider = default_provider();
    let loaded = load(file, &provider, false)?;
    let known = match role {
        Role::Phones => read(&folder.join(ROOTS)).and_then(|file| roots(&file)),
        // Nobody asks for them.
        Role::Web => Err(Refused::Missing),
    };
    may_show(role, name, &loaded, known.as_ref(), now, &provider)?;
    let Loaded { begins, ends, .. } = loaded;
    Ok(Life { begins, ends })
}

/// The same for the `current.pem` that is there.
pub fn check_current(role: Role, name: &str, folder: &Path, now: u64) -> Result<Life, Refused> {
    let file = read(&folder.join(CURRENT))?;
    check(role, name, folder, &file, now)
}

/// One file, and what was found in it at the last look.
struct Slot<T> {
    path: PathBuf,
    seen: Option<Stamp>,
    held: Result<Arc<T>, Refused>,
}

impl<T> Slot<T> {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            seen: None,
            held: Err(Refused::Missing),
        }
    }

    /// Looks at the file again, and reads it if it is another one than at the last look.
    fn look(&mut self, read: impl FnOnce(&[u8]) -> Result<T, Refused>) {
        match open(&self.path) {
            Err(refused) => {
                self.seen = None;
                self.held = Err(refused);
            }
            Ok((_, stamp)) if self.seen == Some(stamp) => {}
            Ok((file, stamp)) => {
                let held = contents(file).and_then(|bytes| read(&bytes));
                // What the disk did not give this time, it may give at the next look.
                let again = matches!(held, Err(Refused::Unreadable(_)));
                self.seen = (!again).then_some(stamp);
                self.held = held.map(Arc::new);
            }
        }
    }
}

/// What clients are shown.
pub struct Shown {
    /// The certificate of the site, if there is one that can be used.
    pub certificate: Option<Arc<CertifiedKey>>,
    /// The proof for an authority, while there is one.
    pub proof: Option<Arc<CertifiedKey>>,
}

/// What one look at the folder has found.
pub struct Look {
    /// What clients are shown from the next connection on, if that has changed.
    pub shown: Option<Shown>,
    /// There is nothing that could be shown, so every client is refused.
    pub no_certificate: bool,
    /// `current.pem` is there and is not used.
    pub refused: bool,
    /// And it is another file than the one that was refused before, or for another reason.
    pub refused_anew: bool,
    /// When the certificate in use ends.
    pub ends: Option<u64>,
    /// For the log.
    pub says: Vec<String>,
}

/// Looks at the folder, and remembers what is in use.
pub struct Keeper {
    role: Role,
    name: String,
    provider: Arc<CryptoProvider>,
    current: Slot<Loaded>,
    previous: Slot<Loaded>,
    roots: Slot<RootCertStore>,
    proof: Slot<Loaded>,
    in_use: Option<Arc<Loaded>>,
    proof_in_use: Option<Arc<Loaded>>,
    /// The file that was refused last, and why.
    refused: Option<(Option<Stamp>, Refused)>,
    /// The same for the proof.
    proof_refused: Option<(Option<Stamp>, Refused)>,
    /// Whether the log knows that there is nothing to show.
    said_nothing: bool,
}

fn same(one: Option<&Arc<Loaded>>, other: Option<&Arc<Loaded>>) -> bool {
    match (one, other) {
        (Some(one), Some(other)) => Arc::ptr_eq(one, other),
        (None, None) => true,
        _ => false,
    }
}

impl Keeper {
    pub fn new(role: Role, name: &str, folder: &Path, provider: Arc<CryptoProvider>) -> Self {
        Self {
            role,
            name: name.to_owned(),
            provider,
            current: Slot::new(folder.join(CURRENT)),
            previous: Slot::new(folder.join(PREVIOUS)),
            roots: Slot::new(folder.join(ROOTS)),
            proof: Slot::new(folder.join(PROOF)),
            in_use: None,
            proof_in_use: None,
            refused: None,
            proof_refused: None,
            said_nothing: false,
        }
    }

    /// What a file holds, if it may be shown now.
    fn passes(&self, slot: &Slot<Loaded>, now: u64) -> Result<Arc<Loaded>, Refused> {
        let loaded = slot.held.clone()?;
        let roots = self.roots.held.as_deref();
        may_show(self.role, &self.name, &loaded, roots, now, &self.provider)?;
        Ok(loaded)
    }

    /// What a front does that has nothing in use: the first of the two files that passes, and
    /// else the first whose key fits, also if it has expired.
    fn start(&mut self, now: u64, why_not: &Refused, says: &mut Vec<String>) {
        let provider = Arc::clone(&self.provider);
        self.previous.look(|bytes| load(bytes, &provider, false));
        let (found, text) = match self.passes(&self.previous, now) {
            Ok(previous) => (
                Some(previous),
                format!("{PREVIOUS} is shown to clients, because {CURRENT} {why_not}"),
            ),
            Err(also_not) => match (&self.current.held, &self.previous.held) {
                (Ok(current), _) => (
                    Some(Arc::clone(current)),
                    format!(
                        "{CURRENT} is shown to clients because there is nothing better, although \
                         it {why_not}"
                    ),
                ),
                (Err(_), Ok(previous)) => (
                    Some(Arc::clone(previous)),
                    format!(
                        "{PREVIOUS} is shown to clients because there is nothing better, although \
                         it {also_not}. {CURRENT} {why_not}"
                    ),
                ),
                (Err(_), Err(_)) => (
                    None,
                    format!(
                        "there is no certificate to show, so every client is refused: {CURRENT} \
                         {why_not}, and {PREVIOUS} {also_not}"
                    ),
                ),
            },
        };
        if found.is_some() || !self.said_nothing {
            says.push(text);
        }
        self.said_nothing = found.is_none();
        self.in_use = found;
    }

    /// The proof, if one counts: only for pages, and only while its file is young.
    fn look_for_proof(&mut self, now: u64, says: &mut Vec<String>) -> Option<Arc<Loaded>> {
        if self.role != Role::Web {
            return None;
        }
        let provider = Arc::clone(&self.provider);
        self.proof.look(|bytes| load(bytes, &provider, true));
        let young = self.proof.seen.is_some_and(|stamp| stamp.young(now));
        match &self.proof.held {
            Ok(proof) if young => {
                self.proof_refused = None;
                Some(Arc::clone(proof))
            }
            Ok(_) | Err(Refused::Missing) => {
                self.proof_refused = None;
                None
            }
            Err(refused) => {
                let what = (self.proof.seen, refused.clone());
                if self.proof_refused.as_ref() != Some(&what) {
                    says.push(format!("{PROOF} is not shown, because it {refused}"));
                    self.proof_refused = Some(what);
                }
                None
            }
        }
    }

    /// Looks at the folder, at this second since 1970.
    pub fn look(&mut self, now: u64) -> Look {
        let mut says = Vec::new();
        let before = self.in_use.clone();
        let provider = Arc::clone(&self.provider);
        self.current.look(|bytes| load(bytes, &provider, false));
        if self.role == Role::Phones {
            self.roots.look(roots);
        }

        let mut refused = false;
        let mut refused_anew = false;
        match self.passes(&self.current, now) {
            Ok(current) => {
                self.refused = None;
                let shown = self.in_use.as_ref();
                let shown = shown.is_some_and(|in_use| in_use.same_as(&current));
                if !shown {
                    let ends = time::stamp(current.ends);
                    says.push(format!(
                        "{CURRENT} is shown to clients from now on. It ends at {ends}"
                    ));
                    self.in_use = Some(current);
                    self.said_nothing = false;
                }
            }
            Err(why_not) => {
                if why_not == Refused::Missing {
                    self.refused = None;
                } else {
                    refused = true;
                    let what = (self.current.seen, why_not.clone());
                    if self.refused.as_ref() != Some(&what) {
                        refused_anew = true;
                        self.refused = Some(what);
                        if self.in_use.is_some() {
                            says.push(format!(
                                "{CURRENT} is not used, because it {why_not}. What was shown \
                                 before it stays"
                            ));
                        } else if self.said_nothing {
                            says.push(format!("{CURRENT} is not used, because it {why_not}"));
                        }
                    }
                }
                if self.in_use.is_none() {
                    self.start(now, &why_not, &mut says);
                }
            }
        }

        let proof = self.look_for_proof(now, &mut says);
        if !same(proof.as_ref(), self.proof_in_use.as_ref()) {
            says.push(match proof {
                Some(_) => format!("{PROOF} is shown to whoever asks for a proof"),
                None => "a proof is not shown any more".to_owned(),
            });
        }
        let changed = !same(before.as_ref(), self.in_use.as_ref())
            || !same(proof.as_ref(), self.proof_in_use.as_ref());
        self.proof_in_use = proof;
        let key = |loaded: &Arc<Loaded>| Arc::clone(&loaded.key);
        Look {
            shown: changed.then(|| Shown {
                certificate: self.in_use.as_ref().map(key),
                proof: self.proof_in_use.as_ref().map(key),
            }),
            no_certificate: self.in_use.is_none(),
            refused,
            refused_anew,
            ends: self.in_use.as_ref().map(|in_use| in_use.ends),
            says,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::symlink};

    use tempfile::TempDir;

    use super::*;
    use crate::made::{self, Authority, Made};

    const NAME: &str = "phones.pbx.example";
    /// The second at which the tests look. The certificates of the tests count from an hour
    /// before it to an hour after it, unless a test says something else.
    const NOW: u64 = 1_800_000_000;
    const FROM: u64 = NOW - 3600;
    const UNTIL: u64 = NOW + 3600;

    struct Folder {
        folder: TempDir,
        keeper: Keeper,
    }

    impl Folder {
        fn new(role: Role) -> Self {
            let folder = TempDir::new().unwrap();
            let provider = Arc::new(default_provider());
            let keeper = Keeper::new(role, NAME, folder.path(), provider);
            Self { folder, keeper }
        }

        fn path(&self, file: &str) -> PathBuf {
            self.folder.path().join(file)
        }

        /// Writes a file under another name and gives it its name then, as the certificate
        /// program does.
        fn put(&self, file: &str, content: &str) {
            fs::write(self.path("new"), content).unwrap();
            fs::rename(self.path("new"), self.path(file)).unwrap();
        }

        fn look(&mut self) -> Look {
            self.keeper.look(NOW)
        }

        /// Which certificate is shown after a look, as its first bytes say.
        fn shows(&self) -> Option<Vec<u8>> {
            let in_use = self.keeper.in_use.as_ref()?;
            Some(in_use.key.cert[0].to_vec())
        }
    }

    fn good(authority: &Authority) -> Made {
        authority.issue(NAME, FROM, UNTIL)
    }

    /// A front for desk phones that shows a good certificate.
    fn phones() -> (Folder, Authority, Made) {
        let mut folder = Folder::new(Role::Phones);
        let authority = Authority::new("ours");
        let first = good(&authority);
        folder.put(ROOTS, &authority.root());
        folder.put(CURRENT, &first.file());
        let look = folder.look();
        assert!(look.shown.is_some() && !look.refused && !look.no_certificate);
        (folder, authority, first)
    }

    /// A file can hold a key. It is read into one buffer that has its full size before the
    /// first byte comes, so the buffer never grows. What wipes it when it goes leaves nothing
    /// of the file in it. A file that grows after it was opened is refused all the same.
    #[test]
    fn a_file_is_read_into_one_buffer_that_never_grows_and_is_wiped() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("file");
        let most = usize::try_from(limits::CERTIFICATE_FILE).unwrap();
        for length in [0, 1, 5000, most] {
            let content: Vec<u8> = (1..=250).cycle().take(length).collect();
            fs::write(&path, &content).unwrap();
            let (file, _) = open(&path).unwrap();
            let mut held = contents(file).unwrap();
            assert!(*held == content, "{length}");
            assert_eq!(held.0.capacity(), most + 1, "{length}");
            // What happens when it goes.
            held.wipe();
            assert_eq!(held.len(), length);
            assert!(held.iter().all(|byte| *byte == 0), "{length}");
        }
        let (file, _) = open(&path).unwrap();
        let mut more = fs::OpenOptions::new().append(true).open(&path).unwrap();
        io::Write::write_all(&mut more, b"1").unwrap();
        assert!(matches!(contents(file), Err(Refused::TooLarge)));
    }

    #[test]
    fn a_good_certificate_is_shown_and_a_newer_one_after_it() {
        let (mut folder, authority, first) = phones();
        assert_eq!(folder.shows(), Some(first.der[0].clone()));
        assert_eq!(folder.keeper.in_use.as_ref().unwrap().key.cert.len(), 2);
        // Nothing changes while the file stays.
        let look = folder.look();
        assert!(look.shown.is_none() && look.says.is_empty());
        assert_eq!(look.ends, Some(UNTIL));
        assert!(!look.refused && !look.refused_anew && !look.no_certificate);

        // The next one has its key at the end, and ends later.
        let second = authority.issue(NAME, FROM, UNTIL + 60);
        folder.put(CURRENT, &second.key_last());
        let look = folder.look();
        let shown = look.shown.unwrap();
        assert_eq!(shown.certificate.unwrap().cert[0].to_vec(), second.der[0]);
        assert!(shown.proof.is_none());
        assert_eq!(look.ends, Some(UNTIL + 60));
        assert_eq!(look.says.len(), 1);
        assert!(
            look.says[0].contains("2027-01-15T09:01:00Z"),
            "{:?}",
            look.says
        );

        // The same certificate written anew is no other one.
        folder.put(CURRENT, &second.file());
        let look = folder.look();
        assert!(look.shown.is_none() && look.says.is_empty());
    }

    #[test]
    fn a_chain_to_another_root_is_refused_each_time_and_the_one_before_stays() {
        let (mut folder, authority, first) = phones();
        let strangers = Authority::new("theirs");
        for number in 1..=2 {
            // A right key and a right name, but phones do not know who signed it.
            folder.put(CURRENT, &good(&strangers).file());
            let look = folder.look();
            assert!(look.refused && look.refused_anew, "{number}");
            assert!(look.shown.is_none() && !look.no_certificate);
            assert_eq!(folder.shows(), Some(first.der[0].clone()));
            assert_eq!(look.says.len(), 1);
            assert!(
                look.says[0].contains("is signed by somebody"),
                "{:?}",
                look.says
            );
            // It stays refused, and is counted once.
            let look = folder.look();
            assert!(look.refused && !look.refused_anew && look.says.is_empty());
        }
        // One that phones know ends it.
        let third = good(&authority);
        folder.put(CURRENT, &third.file());
        let look = folder.look();
        assert!(look.shown.is_some() && !look.refused && !look.refused_anew);
        assert_eq!(folder.shows(), Some(third.der[0].clone()));
    }

    #[test]
    fn what_is_no_good_file_changes_nothing() {
        let (mut folder, authority, first) = phones();
        let other = good(&authority);
        let whole = other.file();
        let stray = "-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----\n";
        let many = other.certificates[0].repeat(limits::CHAIN + 1);
        let many = [other.key.as_str(), many.as_str()].concat();
        let large = [whole.as_str(), "\n".repeat(64 * 1024).as_str()].concat();
        let others_key = good(&authority).key;
        let none = "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n";
        let files: [(String, Refused); 13] = [
            (String::new(), Refused::NoKey),
            ("nothing of the kind".into(), Refused::NoKey),
            (other.certificates.concat(), Refused::NoKey),
            (other.key.clone(), Refused::NoCertificate),
            (
                [whole.as_str(), other.key.as_str()].concat(),
                Refused::TwoKeys,
            ),
            ([whole.as_str(), stray].concat(), Refused::Stray),
            (many, Refused::TooManyCertificates),
            (large, Refused::TooLarge),
            // Cut off in the certificate, and in the key.
            (whole[..whole.len() - 40].to_owned(), Refused::NotPem),
            (whole[..200].to_owned(), Refused::NotPem),
            // The key of another certificate, a certificate for another name, and a certificate
            // that is none.
            (
                [others_key.as_str(), other.certificates.concat().as_str()].concat(),
                Refused::KeyDoesNotFit,
            ),
            (
                authority.issue("pbx.example", FROM, UNTIL).file(),
                Refused::OtherName,
            ),
            ([other.key.as_str(), none].concat(), Refused::Certificate),
        ];
        for (file, why) in files {
            folder.put(CURRENT, &file);
            let look = folder.look();
            assert!(
                look.refused && look.refused_anew && look.shown.is_none(),
                "{why:?}"
            );
            assert_eq!(folder.keeper.refused.as_ref().unwrap().1, why);
            assert_eq!(folder.shows(), Some(first.der[0].clone()), "{why:?}");
            assert_eq!(look.ends, Some(UNTIL));
        }

        // A link to a good file, a pipe and a folder.
        fs::write(folder.path("good"), &whole).unwrap();
        fs::remove_file(folder.path(CURRENT)).unwrap();
        symlink(folder.path("good"), folder.path(CURRENT)).unwrap();
        let look = folder.look();
        assert!(look.refused && look.refused_anew);
        fs::remove_file(folder.path(CURRENT)).unwrap();
        let mode = Mode::from_raw_mode(0o600);
        rustix::fs::mkfifoat(rustix::fs::CWD, folder.path(CURRENT), mode).unwrap();
        // The reason is the same as for the link, so it is not counted again.
        let look = folder.look();
        assert!(look.refused && !look.refused_anew);
        assert_eq!(folder.keeper.refused.as_ref().unwrap().1, Refused::NotAFile);
        fs::remove_file(folder.path(CURRENT)).unwrap();
        fs::create_dir(folder.path(CURRENT)).unwrap();
        assert!(folder.look().refused);
        assert_eq!(folder.shows(), Some(first.der[0].clone()));

        // A file that is gone is not a file that was refused.
        fs::remove_dir(folder.path(CURRENT)).unwrap();
        let look = folder.look();
        assert!(!look.refused && !look.no_certificate && look.shown.is_none());
        // And the good one is taken.
        folder.put(CURRENT, &whole);
        let look = folder.look();
        assert!(look.shown.is_some());
        assert_eq!(folder.shows(), Some(other.der[0].clone()));
    }

    #[test]
    fn for_desk_phones_the_chain_has_to_hold_now() {
        let authority = Authority::new("ours");
        let expired = authority.issue(NAME, FROM, NOW - 1).file();
        let not_yet = authority.issue(NAME, NOW + 1, UNTIL).file();
        let alone = good(&authority).alone();
        for (file, role, passes) in [
            (&expired, Role::Phones, false),
            (&not_yet, Role::Phones, false),
            // Without the certificate between it and the root.
            (&alone, Role::Phones, false),
            // Browsers know more than a file here could say. But none takes one that has ended.
            (&expired, Role::Web, false),
            (&alone, Role::Web, true),
        ] {
            let mut folder = Folder::new(role);
            folder.put(ROOTS, &authority.root());
            folder.put(PREVIOUS, &good(&authority).file());
            let before = folder.look();
            assert!(before.shown.is_some() && !before.refused);
            folder.put(CURRENT, file);
            let look = folder.look();
            assert_eq!(look.shown.is_some(), passes);
            assert_eq!(look.refused, !passes);
        }

        // One that ends while it is shown stays, and the file says that it does not pass.
        let (mut folder, _, first) = phones();
        let look = folder.keeper.look(UNTIL);
        assert!(!look.refused);
        let look = folder.keeper.look(UNTIL + 1);
        assert!(look.refused && look.refused_anew && look.shown.is_none());
        assert!(!look.no_certificate);
        assert_eq!(look.ends, Some(UNTIL));
        assert_eq!(folder.shows(), Some(first.der[0].clone()));
        let look = folder.keeper.look(UNTIL + 2);
        assert!(look.refused && !look.refused_anew);
    }

    #[test]
    fn for_pages_one_that_has_ended_does_not_take_the_place_of_one_that_has_not() {
        let authority = Authority::new("ours");
        let ended = authority.issue(NAME, FROM, NOW - 1);
        let mut folder = Folder::new(Role::Web);
        let first = good(&authority);
        folder.put(CURRENT, &first.file());
        assert!(folder.look().shown.is_some());
        folder.put(CURRENT, &ended.file());
        let look = folder.look();
        assert!(look.refused && look.refused_anew && look.shown.is_none());
        assert_eq!(folder.shows(), Some(first.der[0].clone()));
        assert_eq!(look.ends, Some(UNTIL));
        assert!(look.says[0].contains("has expired"), "{:?}", look.says);

        // One that ends while it is shown stays, and the file says that it does not pass.
        let mut folder = Folder::new(Role::Web);
        folder.put(CURRENT, &first.file());
        assert!(!folder.keeper.look(UNTIL).refused);
        let look = folder.keeper.look(UNTIL + 1);
        assert!(look.refused && look.refused_anew && !look.no_certificate);
        assert_eq!(folder.shows(), Some(first.der[0].clone()));

        // A front that starts and has nothing else shows it, as for desk phones.
        let mut folder = Folder::new(Role::Web);
        folder.put(CURRENT, &ended.file());
        let look = folder.look();
        assert!(look.refused && !look.no_certificate);
        assert_eq!(folder.shows(), Some(ended.der[0].clone()));
    }

    #[test]
    fn desk_phones_need_their_roots() {
        let authority = Authority::new("ours");
        let others = Authority::new("theirs");
        let theirs = others.root();
        let both = [others.root(), authority.root()].concat();
        let stray = [authority.root(), good(&authority).key].concat();
        let many = authority.root().repeat(limits::ROOTS + 1);
        let roots: [(Option<&str>, bool); 7] = [
            (None, false),
            (Some(""), false),
            (Some("no roots"), false),
            (Some(theirs.as_str()), false),
            // One root that fits is enough.
            (Some(both.as_str()), true),
            // Nothing but certificates, and not more than can be counted.
            (Some(stray.as_str()), false),
            (Some(many.as_str()), false),
        ];
        for (roots, passes) in roots {
            let mut folder = Folder::new(Role::Phones);
            if let Some(roots) = roots {
                folder.put(ROOTS, roots);
            }
            folder.put(PREVIOUS, &good(&authority).file());
            folder.put(CURRENT, &good(&authority).file());
            let look = folder.look();
            // The key fits, so it is shown all the same, to phones that do not check.
            assert!(look.shown.is_some() && !look.no_certificate);
            assert_eq!(look.refused, !passes, "{roots:?}");
            assert_eq!(look.refused_anew, !passes);
        }
        // The roots come later, and the same file passes.
        let mut folder = Folder::new(Role::Phones);
        folder.put(CURRENT, &good(&authority).file());
        assert!(folder.look().refused);
        folder.put(ROOTS, &authority.root());
        let look = folder.look();
        assert!(!look.refused && look.shown.is_none());
    }

    /// The certificate program asks before it writes, so it has to hear what a front would do.
    #[test]
    fn whoever_asks_before_writing_hears_what_a_front_would_do() {
        let authority = Authority::new("ours");
        let strangers = Authority::new("theirs");
        let good = authority.issue(NAME, FROM, UNTIL);
        let large = [good.file().as_str(), "\n".repeat(64 * 1024).as_str()].concat();
        // What the file holds, and whether each of the two fronts uses it.
        let cases = [
            (good.file(), true, true),
            (good.key_last(), true, true),
            (strangers.issue(NAME, FROM, UNTIL).file(), false, true),
            (authority.issue(NAME, FROM, NOW - 1).file(), false, false),
            (
                authority.issue("pbx.example", FROM, UNTIL).file(),
                false,
                false,
            ),
            (
                [made::key().serialize_pem(), good.certificates.concat()].concat(),
                false,
                false,
            ),
            (made::proof(NAME).file(), false, false),
            (large, false, false),
            (String::new(), false, false),
        ];
        for (number, (file, phones, web)) in cases.iter().enumerate() {
            for (role, is_used) in [(Role::Phones, *phones), (Role::Web, *web)] {
                let mut folder = Folder::new(role);
                folder.put(ROOTS, &authority.root());
                let path = folder.folder.path();
                let before = check(role, NAME, path, file.as_bytes(), NOW);
                assert_eq!(before.is_ok(), is_used, "{number} {role:?}: {before:?}");
                if let Ok(life) = before {
                    assert_eq!((life.begins, life.ends), (FROM, UNTIL));
                }
                folder.put(CURRENT, file);
                assert_eq!(check_current(role, NAME, folder.folder.path(), NOW), before);
                assert_eq!(folder.look().refused, !is_used, "{number} {role:?}");
            }
        }
        // Without the roots that they know, nothing is right for desk phones.
        let folder = TempDir::new().unwrap();
        let file = good.file();
        let checked = check(Role::Phones, NAME, folder.path(), file.as_bytes(), NOW);
        assert_eq!(checked, Err(Refused::Roots(Box::new(Refused::Missing))));
        let missing = check_current(Role::Web, NAME, folder.path(), NOW);
        assert_eq!(missing, Err(Refused::Missing));
    }

    #[test]
    fn a_front_that_starts_takes_the_best_that_there_is() {
        let authority = Authority::new("ours");
        let strangers = Authority::new("theirs");
        let good_one = good(&authority);
        let expired = authority.issue(NAME, FROM, NOW - 1);
        let unknown = good(&strangers);
        let broken = "-----BEGIN CERTIFICATE-----\n";
        let (good_file, expired_file, unknown_file) =
            (good_one.file(), expired.file(), unknown.file());
        let (good_file, expired_file, unknown_file) = (
            good_file.as_str(),
            expired_file.as_str(),
            unknown_file.as_str(),
        );
        // What the two files hold, which of them is shown, and whether `current.pem` is refused.
        let cases = [
            (Some(good_file), Some(expired_file), Some(&good_one), false),
            (Some(expired_file), Some(good_file), Some(&good_one), true),
            (None, Some(good_file), Some(&good_one), false),
            // Neither passes, so the first whose key fits.
            (Some(expired_file), Some(unknown_file), Some(&expired), true),
            (Some(broken), Some(unknown_file), Some(&unknown), true),
            (None, Some(expired_file), Some(&expired), false),
            // Nothing that could be shown.
            (Some(broken), None, None, true),
            (None, None, None, false),
        ];
        for (number, (current, previous, shown, refused)) in cases.into_iter().enumerate() {
            let mut folder = Folder::new(Role::Phones);
            folder.put(ROOTS, &authority.root());
            for (file, content) in [(CURRENT, current), (PREVIOUS, previous)] {
                if let Some(content) = content {
                    folder.put(file, content);
                }
            }
            let look = folder.look();
            assert_eq!(
                folder.shows(),
                shown.map(|made| made.der[0].clone()),
                "{number}"
            );
            assert_eq!(look.shown.is_some(), shown.is_some(), "{number}");
            assert_eq!(look.no_certificate, shown.is_none(), "{number}");
            assert_eq!(look.ends.is_some(), shown.is_some(), "{number}");
            assert_eq!(
                (look.refused, look.refused_anew),
                (refused, refused),
                "{number}"
            );
            assert_eq!(look.says.len(), 1, "{number}: {:?}", look.says);
            // It is said once.
            let look = folder.look();
            assert!(look.says.is_empty() && look.shown.is_none(), "{number}");

            // Whatever it began with, a good file is taken when it comes.
            let later = good(&authority);
            folder.put(CURRENT, &later.file());
            let look = folder.look();
            assert!(!look.refused && !look.no_certificate, "{number}");
            assert_eq!(folder.shows(), Some(later.der[0].clone()), "{number}");
        }

        // What was `previous.pem` at the start is not looked at afterwards.
        let mut folder = Folder::new(Role::Phones);
        folder.put(ROOTS, &authority.root());
        folder.put(CURRENT, &expired.file());
        assert!(folder.look().refused);
        folder.put(PREVIOUS, &good_one.file());
        folder.look();
        assert_eq!(folder.shows(), Some(expired.der[0].clone()));
    }

    #[test]
    fn a_proof_counts_for_pages_and_for_an_hour() {
        /// Puts the file there, and says at which second it was written.
        fn put(folder: &Folder, content: &str) -> u64 {
            folder.put(PROOF, content);
            let written = fs::metadata(folder.path(PROOF)).unwrap().mtime();
            u64::try_from(written).unwrap()
        }
        let authority = Authority::new("ours");
        let proof = made::proof(NAME);
        let mut folder = Folder::new(Role::Web);
        // A proof counts by the time of its file, which is the day on which this test runs. So
        // the certificate of the site ends long after that day.
        let site = authority.issue(NAME, FROM, NOW + 500_000_000);
        folder.put(CURRENT, &site.file());
        assert!(folder.look().shown.unwrap().proof.is_none());

        let written = put(&folder, &proof.file());
        let look = folder.keeper.look(written);
        let shown = look.shown.unwrap();
        assert_eq!(shown.proof.unwrap().cert[0].to_vec(), proof.der[0]);
        assert!(shown.certificate.is_some());
        assert_eq!(look.says.len(), 1);
        // The certificate of the site is no worse for it.
        assert!(!look.refused && !look.no_certificate);
        let look = folder.keeper.look(written + limits::PROOF_AGE - 1);
        assert!(look.shown.is_none());
        // After an hour it does not count any more, and neither does one from a later time.
        let look = folder.keeper.look(written + limits::PROOF_AGE);
        assert!(look.shown.unwrap().proof.is_none());
        let look = folder.keeper.look(written + 1);
        assert!(look.shown.unwrap().proof.is_some());
        let look = folder.keeper.look(written - 1);
        assert!(look.shown.unwrap().proof.is_none());

        // One whose key does not fit is not shown, and when the file goes, the proof goes.
        let others = [made::proof(NAME).key, proof.certificates.concat()].concat();
        let written = put(&folder, &others);
        let look = folder.keeper.look(written);
        assert!(look.shown.is_none());
        assert!(look.says.iter().any(|said| said.contains("does not fit")));
        let written = put(&folder, &proof.file());
        let look = folder.keeper.look(written);
        assert!(look.shown.unwrap().proof.is_some());
        fs::remove_file(folder.path(PROOF)).unwrap();
        let look = folder.keeper.look(written);
        assert!(look.shown.unwrap().proof.is_none());

        // Desk phones never show one.
        let (mut folder, _, _) = phones();
        put(&folder, &proof.file());
        let look = folder.look();
        assert!(look.shown.is_none() && look.says.is_empty());
        // And a proof is never the certificate of a site.
        let mut folder = Folder::new(Role::Web);
        folder.put(CURRENT, &proof.file());
        let look = folder.look();
        assert!(look.refused && look.no_certificate);
    }

    #[test]
    fn a_key_of_the_kind_that_sites_have() {
        let authority = Authority::new("ours");
        let made = authority.issue_for(&made::rsa_key(), NAME, FROM, UNTIL);
        let mut folder = Folder::new(Role::Phones);
        folder.put(ROOTS, &authority.root());
        folder.put(CURRENT, &made.file());
        let look = folder.look();
        assert!(look.shown.is_some() && !look.refused);
        assert_eq!(look.ends, Some(UNTIL));
    }
}
