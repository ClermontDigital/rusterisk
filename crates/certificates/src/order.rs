//! One order: what is said to the authority, and what it brings.
//!
//! An authority writes into its answers whatever it likes. What it says decides how an order goes
//! on, but none of its words gets into our log: [`Failed`] has only words of ours.

use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    time::Duration,
};

use front::PROOF;
use instant_acme::{
    Account, AuthorizationStatus, ChallengeType, Identifier, Key, NewOrder, Order, OrderStatus,
    Problem, RetryPolicy,
};
use rcgen::{
    CertificateParams, CustomExtension, DistinguishedName, KeyPair, PKCS_ECDSA_P256_SHA256,
};
use rustls::{
    RootCertStore,
    pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer},
};
use thiserror::Error;
use tokio::time::sleep;

use crate::{
    asking::{Client, NoAnswer},
    files, limits,
};

/// Which of its kinds of certificate the authority is asked for. This one can be used by every
/// client, and lives longest.
const PROFILE: &str = "classic";

/// What the authority says no with (RFC 8555, 6.7), and what that means here.
const WORDS: [(&str, &str); 12] = [
    // It may refuse one such number for no reason, and gets the next one then. This is what is left
    // when it has done so several times in a row.
    (
        "badNonce",
        "it did not take the number that goes with what we sign, several times in a row",
    ),
    ("caa", "a CAA record of the name forbids it"),
    (
        "connection",
        "it could not reach port 443 of the name from outside",
    ),
    ("dns", "it could not look the name up in the DNS"),
    (
        "incorrectResponse",
        "it did not find our proof on port 443 of the name",
    ),
    ("invalidProfile", "it has no such kind of certificate"),
    (
        "rateLimited",
        "there were too many orders lately, for this name or from this address",
    ),
    ("rejectedIdentifier", "it has no certificate for this name"),
    ("serverInternal", "it has a fault of its own"),
    ("tls", "TLS on port 443 of the name did not work"),
    (
        "unauthorized",
        "it did not find our proof on port 443 of the name, or our account is shut",
    ),
    (
        "userActionRequired",
        "a person has to agree to its new terms",
    ),
];

fn meaning(problem: &Problem) -> &'static str {
    let word = problem.r#type.as_deref();
    let word = word.and_then(|word| word.strip_prefix("urn:ietf:params:acme:error:"));
    let known = word.and_then(|word| WORDS.iter().find(|(known, _)| *known == word));
    known.map_or("for a reason that this program does not know", |known| {
        known.1
    })
}

/// Why an order has brought nothing that is in use.
#[derive(Debug, Error)]
pub enum Failed {
    #[error("the authority says no: {0}")]
    No(&'static str),
    #[error("the authority does not answer: {0}")]
    NoAnswer(NoAnswer),
    #[error("the authority was not done in time")]
    Late,
    #[error("the authority said something that this program does not understand")]
    Unclear,
    #[error("the authority takes no proof over port 443")]
    NoProof,
    #[error("a key or what is signed with it could not be made")]
    Key,
    #[error("{0} cannot be written ({1})")]
    Disk(&'static str, ErrorKind),
    #[error("the new certificate is not used, because it {0}")]
    Refused(front::Refused),
}

impl From<instant_acme::Error> for Failed {
    fn from(error: instant_acme::Error) -> Self {
        use instant_acme::Error as Of;
        match error {
            Of::Api(problem) => Self::No(meaning(&problem)),
            Of::Timeout(_) => Self::Late,
            Of::Crypto | Of::KeyRejected => Self::Key,
            Of::Other(why) => why
                .downcast()
                .map_or(Self::Unclear, |why| Self::NoAnswer(*why)),
            // What some of the others say was written by the authority.
            _ => Self::Unclear,
        }
    }
}

impl From<rcgen::Error> for Failed {
    fn from(_: rcgen::Error) -> Self {
        Self::Key
    }
}

/// For how long an order waits for others. Only a test has other times than [`limits`].
#[derive(Debug, Clone, Copy)]
pub struct Patience {
    pub order: Duration,
    pub question: Duration,
    pub shown: Duration,
    pub again: Duration,
    pub done: Duration,
}

impl Default for Patience {
    fn default() -> Self {
        Self {
            order: limits::ORDER,
            question: limits::QUESTION,
            shown: limits::SHOWN,
            again: limits::AGAIN,
            done: limits::DONE,
        }
    }
}

/// Whoever gives out certificates.
pub struct Authority {
    /// Where it says what it can be asked.
    pub directory: String,
    /// Whom we believe that it is the authority.
    pub roots: RootCertStore,
    pub patience: Patience,
}

/// ECDSA with the curve P-256, which every browser takes and which costs a front little. The key of
/// the account is of the same kind.
pub fn new_key() -> Result<KeyPair, rcgen::Error> {
    KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
}

/// Reads such a key. One of another kind is none.
pub fn read_key(file: &[u8]) -> Option<KeyPair> {
    let text = str::from_utf8(file).ok()?;
    KeyPair::from_pem_and_sign_algo(text, &PKCS_ECDSA_P256_SHA256).ok()
}

impl Authority {
    /// Orders a certificate for a name, and gives it with its key as one file. The front that has
    /// this folder shows the proof meanwhile.
    pub async fn order(
        &self,
        name: &str,
        account: &KeyPair,
        folder: &Path,
    ) -> Result<String, Failed> {
        let client = Client::new(self.roots.clone(), self.patience.question);
        let client = client.map_err(|_| Failed::Key)?;
        let key = PrivatePkcs8KeyDer::from(account.serialize_der());
        let key = (Key::from_pkcs8_der(key.clone_key())?, key.into());
        let account = self.account(client, key).await?;

        let names = [Identifier::Dns(name.to_owned())];
        let mut order = account
            .new_order(&NewOrder::new(&names).profile(PROFILE))
            .await?;
        let proof = self.prove(&mut order, name, folder).await?;
        let asks = RetryPolicy::new()
            .initial_delay(self.patience.again)
            .timeout(self.patience.done);
        let status = order.poll_ready(&asks).await?;
        if status != OrderStatus::Ready {
            return Err(why_not(&mut order).await);
        }
        drop(proof);

        let key = new_key()?;
        let request = about(name)?.serialize_request(&key)?;
        order.finalize_csr(request.der()).await?;
        let chain = order.poll_certificate(&asks).await?;
        Ok([key.serialize_pem(), chain].concat())
    }

    /// The account that belongs to a key. The authority makes one if there is none yet, so nobody
    /// has to remember anything but the key.
    async fn account(
        &self,
        client: Client,
        key: (Key, PrivateKeyDer<'static>),
    ) -> Result<Account, instant_acme::Error> {
        let account = Account::builder_with_http(Box::new(client));
        let made = account.create_from_key(key, self.directory.clone());
        made.await.map(|(account, _)| account)
    }

    /// Shows that the name is ours, and says so to the authority. What comes back is the proof,
    /// which has to stay until the authority has seen it.
    async fn prove(
        &self,
        order: &mut Order,
        name: &str,
        folder: &Path,
    ) -> Result<Option<Proof>, Failed> {
        // One name in the order, so there is one to prove.
        let mut names = order.authorizations();
        let mut asked = names.next().await.ok_or(Failed::Unclear)??;
        match asked.status {
            AuthorizationStatus::Pending => {}
            // It remembers the last proof for a while.
            AuthorizationStatus::Valid => return Ok(None),
            _ => return Err(Failed::Unclear),
        }
        let challenge = asked.challenge(ChallengeType::TlsAlpn01);
        let mut challenge = challenge.ok_or(Failed::NoProof)?;
        let digest = challenge.key_authorization().digest();
        let proof = Proof::show(name, digest.as_ref(), folder)?;
        sleep(self.patience.shown).await;
        challenge.set_ready().await?;
        Ok(Some(proof))
    }
}

/// What both a request and a proof say: the name and nothing else.
fn about(name: &str) -> Result<CertificateParams, rcgen::Error> {
    let mut about = CertificateParams::new(vec![name.to_owned()])?;
    about.distinguished_name = DistinguishedName::new();
    Ok(about)
}

/// The proof that a name is ours (RFC 8737): a certificate that has signed itself, with a number
/// that only the account of this order can know. It is there for as long as this is.
struct Proof(PathBuf);

impl Proof {
    fn show(name: &str, digest: &[u8], folder: &Path) -> Result<Self, Failed> {
        let key = new_key()?;
        let mut certificate = about(name)?;
        certificate.custom_extensions = vec![CustomExtension::new_acme_identifier(digest)];
        let file = [key.serialize_pem(), certificate.self_signed(&key)?.pem()].concat();
        let shown = Self(folder.join(PROOF));
        files::put(folder, PROOF, file.as_bytes(), files::FOR_THE_FRONT)
            .map_err(|error| Failed::Disk(PROOF, error.kind()))?;
        Ok(shown)
    }
}

impl Drop for Proof {
    fn drop(&mut self) {
        // If it cannot be deleted, no front shows it for longer than an hour, and the next start
        // deletes it.
        let _ = files::remove(&self.0);
    }
}

/// An order whose proof was not taken says only that. The reason stands at the proof.
async fn why_not(order: &mut Order) -> Failed {
    let mut names = order.authorizations();
    if let Some(Ok(mut asked)) = names.next().await
        && let Ok(state) = asked.refresh().await
        && let Some(why) = state.challenges.iter().find_map(|one| one.error.as_ref())
    {
        return Failed::No(meaning(why));
    }
    Failed::No("it did not take our proof")
}
