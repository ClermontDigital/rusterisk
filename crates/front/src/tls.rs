//! How the front speaks TLS: what it offers, which certificate a client is shown, and what the
//! end of a handshake is called.
//!
//! Everything is as `rustls` has it by default, which includes the curve P-256 that old desk
//! phones need. Nothing of one connection shortens a later one: no stored sessions, no tickets,
//! and no data before a handshake has ended.

use std::{io, sync::Arc};

use rustls::{
    AlertDescription, ServerConfig, SupportedProtocolVersion,
    crypto::CryptoProvider,
    server::{ClientHello, NoServerSessionStorage, ResolvesServerCert},
    sign::CertifiedKey,
    version::{TLS12, TLS13},
};

use crate::{certificates::Shown, problem::Refusal, settings::Role};

/// What pages are spoken in. Desk phones name nothing.
const PAGES: &[u8] = b"http/1.1";
/// What an authority names when it asks for the proof that a name is ours (RFC 8737).
const PROOF: &[u8] = b"acme-tls/1";

/// One word for how a connection has ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// One side has closed it, as connections end.
    Closed,
    /// What came was not TLS, or broke its rules.
    NotTls,
    /// The client asked for another name than ours.
    WrongName,
    /// No version, suite, curve or protocol that both sides have.
    NothingInCommon,
    /// The handshake took too long, or a desk phone took too long over what was sent to it.
    TooSlow,
    /// The client did not take our certificate.
    RefusedUs,
    /// Its address has used up its handshakes, or all places behind the handshake are taken.
    TooMany,
    /// Its place went to somebody else.
    PushedOut,
    /// The engine or the server did not take the connection.
    Away,
    /// It asked to be a phone, and the engine could not be asked whether it may.
    EngineAway,
    /// It asked to be a phone, and the front or the engine has said no.
    TurnedAway,
    /// Nothing passed for too long.
    Silent,
    /// Something of ours is wrong.
    Fault,
}

impl End {
    pub fn word(self, role: Role) -> &'static str {
        match (self, role) {
            (Self::Closed, _) => "closed",
            (Self::NotTls, _) => "not_tls",
            (Self::WrongName, _) => "wrong_name",
            (Self::NothingInCommon, _) => "nothing_in_common",
            (Self::TooSlow, _) => "too_slow",
            (Self::RefusedUs, _) => "refused_us",
            (Self::TooMany, _) => "too_many",
            (Self::PushedOut, _) => "pushed_out",
            (Self::Away, Role::Phones) => "engine_away",
            (Self::Away, Role::Web) => "server_away",
            (Self::EngineAway, _) => "engine_away",
            (Self::TurnedAway, _) => "turned_away",
            (Self::Silent, _) => "silent",
            (Self::Fault, _) => "fault",
        }
    }
}

/// A client has sent more than a handshake needs.
#[derive(Debug)]
pub struct TooMuch;

impl std::fmt::Display for TooMuch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "more than a handshake needs")
    }
}

impl std::error::Error for TooMuch {}

/// What the failure of a handshake, or of reading from a client, is called. If the client says
/// that it does not take our certificate, the reason comes with it.
pub fn end_of(error: &io::Error) -> (End, Option<Refusal>) {
    let inner = error.get_ref();
    if inner.is_some_and(|inner| inner.is::<TooMuch>()) {
        return (End::NotTls, None);
    }
    let Some(tls) = inner.and_then(|inner| inner.downcast_ref::<rustls::Error>()) else {
        // The client or the network has ended it. Only what we made ourselves is our fault.
        let ours = error.kind() == io::ErrorKind::Other;
        return (if ours { End::Fault } else { End::Closed }, None);
    };
    match tls {
        rustls::Error::AlertReceived(alert) => match alert {
            AlertDescription::UnknownCA => (End::RefusedUs, Some(Refusal::UnknownRoot)),
            AlertDescription::CertificateExpired => (End::RefusedUs, Some(Refusal::Expired)),
            AlertDescription::BadCertificate
            | AlertDescription::UnsupportedCertificate
            | AlertDescription::CertificateRevoked
            | AlertDescription::CertificateUnknown
            | AlertDescription::BadCertificateStatusResponse
            | AlertDescription::DecryptError
            | AlertDescription::AccessDenied => (End::RefusedUs, Some(Refusal::Bad)),
            AlertDescription::HandshakeFailure
            | AlertDescription::ProtocolVersion
            | AlertDescription::InsufficientSecurity
            | AlertDescription::InappropriateFallback
            | AlertDescription::MissingExtension
            | AlertDescription::UnsupportedExtension
            | AlertDescription::NoApplicationProtocol => (End::NothingInCommon, None),
            AlertDescription::CloseNotify | AlertDescription::UserCanceled => (End::Closed, None),
            _ => (End::NotTls, None),
        },
        rustls::Error::PeerIncompatible(_) | rustls::Error::NoApplicationProtocol => {
            (End::NothingInCommon, None)
        }
        rustls::Error::InappropriateMessage { .. }
        | rustls::Error::InappropriateHandshakeMessage { .. }
        | rustls::Error::InvalidMessage(_)
        | rustls::Error::DecryptError
        | rustls::Error::PeerMisbehaved(_)
        | rustls::Error::PeerSentOversizedRecord
        | rustls::Error::InvalidEncryptedClientHello(_)
        | rustls::Error::UnsupportedNameType => (End::NotTls, None),
        _ => (End::Fault, None),
    }
}

/// Shows one certificate to every client.
#[derive(Debug)]
struct One(Arc<CertifiedKey>);

impl ResolvesServerCert for One {
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(Arc::clone(&self.0))
    }
}

/// Shows none. `rustls` then ends the handshake with a refusal, and nothing of ours has been
/// sent.
#[derive(Debug)]
struct Nobody;

impl ResolvesServerCert for Nobody {
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        None
    }
}

fn config(
    role: Role,
    provider: &Arc<CryptoProvider>,
    shows: Arc<dyn ResolvesServerCert>,
    protocols: &[&[u8]],
) -> Result<Arc<ServerConfig>, rustls::Error> {
    let both = [&TLS13, &TLS12];
    // Pages have no client that needs the older one.
    let newer = [&TLS13];
    let versions: &[&'static SupportedProtocolVersion] = match role {
        Role::Phones => &both,
        Role::Web => &newer,
    };
    let mut config = ServerConfig::builder_with_provider(Arc::clone(provider))
        .with_protocol_versions(versions)?
        .with_no_client_auth()
        .with_cert_resolver(shows);
    config.session_storage = Arc::new(NoServerSessionStorage {});
    config.send_tls13_tickets = 0;
    config.max_early_data_size = 0;
    config.alpn_protocols = protocols.iter().map(|name| name.to_vec()).collect();
    Ok(Arc::new(config))
}

/// What the first message of a client is answered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// The certificate of the site.
    Site,
    /// The proof for an authority. Nothing is passed on behind it.
    Proof,
    /// A refusal, because the client asked for another name.
    WrongName,
    /// A refusal, because there is no certificate that could be shown.
    NoCertificate,
}

/// Everything that a handshake needs, as it is from one look at the certificates to the next.
pub struct Tls {
    role: Role,
    name: String,
    other_name: Option<String>,
    site: Option<Arc<ServerConfig>>,
    proof: Option<Arc<ServerConfig>>,
    refusal: Arc<ServerConfig>,
}

impl Tls {
    pub fn new(
        role: Role,
        name: &str,
        other_name: Option<&str>,
        provider: &Arc<CryptoProvider>,
        shown: &Shown,
    ) -> Result<Self, rustls::Error> {
        let protocols: &[&[u8]] = match role {
            Role::Phones => &[],
            Role::Web => &[PAGES],
        };
        let site = match &shown.certificate {
            Some(key) => Some(config(
                role,
                provider,
                Arc::new(One(Arc::clone(key))),
                protocols,
            )?),
            None => None,
        };
        // Only names of pages are proved in this way, so desk phones are never asked for it.
        let proof = match (&shown.proof, role) {
            (Some(key), Role::Web) => Some(config(
                role,
                provider,
                Arc::new(One(Arc::clone(key))),
                &[PROOF],
            )?),
            _ => None,
        };
        Ok(Self {
            role,
            name: name.to_owned(),
            other_name: other_name.map(str::to_owned),
            site,
            proof,
            refusal: config(role, provider, Arc::new(Nobody), protocols)?,
        })
    }

    /// Decides by the first message of a client, before anything is sent to it. The name is as
    /// `rustls` gives it: in small letters, and none if the client sent an address in its place.
    pub fn answer(&self, hello: &ClientHello<'_>) -> (Arc<ServerConfig>, Answer) {
        let name = hello.server_name();
        let refuse = |answer| (Arc::clone(&self.refusal), answer);
        // An authority names this protocol and no other.
        let wants_proof = hello.alpn().is_some_and(|mut named| {
            let first = named.next();
            first == Some(PROOF) && named.next().is_none()
        });
        if let (Some(proof), true) = (&self.proof, wants_proof) {
            // Either name of the site can be proved here, and no other.
            let ours = name
                .is_some_and(|name| name == self.name || self.other_name.as_deref() == Some(name));
            return if ours {
                (Arc::clone(proof), Answer::Proof)
            } else {
                refuse(Answer::WrongName)
            };
        }
        let right = match (name, self.role) {
            (Some(name), _) => name == self.name,
            // A desk phone may leave the name out. A browser never does.
            (None, Role::Phones) => true,
            (None, Role::Web) => false,
        };
        match &self.site {
            _ if !right => refuse(Answer::WrongName),
            Some(site) => (Arc::clone(site), Answer::Site),
            None => refuse(Answer::NoCertificate),
        }
    }
}

/// For tests, here and elsewhere: what a front needs for a handshake.
#[cfg(test)]
pub mod testing {
    use rustls::{
        crypto::aws_lc_rs::default_provider,
        pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    };

    use super::*;
    use crate::made::{self, Authority, Made};

    pub const NAME: &str = "pbx.example";
    pub const PHONES_NAME: &str = "phones.pbx.example";

    fn certified(made: &Made) -> Arc<CertifiedKey> {
        let key = PrivateKeyDer::from_pem_slice(made.key.as_bytes()).unwrap();
        let key = default_provider()
            .key_provider
            .load_private_key(key)
            .unwrap();
        let chain = made.der.iter().map(|der| CertificateDer::from(der.clone()));
        Arc::new(CertifiedKey::new(chain.collect(), key))
    }

    /// A front as it is with or without a certificate, and with or without a proof.
    pub fn tls(role: Role, site: bool, proof: bool) -> Tls {
        let (name, other_name) = match role {
            Role::Phones => (PHONES_NAME, None),
            Role::Web => (NAME, Some(PHONES_NAME)),
        };
        let shown = Shown {
            certificate: site.then(|| certified(&Authority::new("ours").issue(name, 0, 60))),
            proof: proof.then(|| certified(&made::proof(name))),
        };
        Tls::new(
            role,
            name,
            other_name,
            &Arc::new(default_provider()),
            &shown,
        )
        .unwrap()
    }
}

#[cfg(test)]
mod tests {
    use rustls::{
        CertificateError, ClientConfig, ClientConnection, InvalidMessage, PeerIncompatible,
        RootCertStore, crypto::aws_lc_rs::default_provider, pki_types::ServerName,
    };

    use super::{
        testing::{NAME, PHONES_NAME, tls},
        *,
    };

    /// What the front answers to the first message of a client that asks for a name, or for
    /// none, and names protocols. With it comes what the front would speak then.
    fn answers(tls: &Tls, name: Option<&str>, protocols: &[&[u8]]) -> (Answer, Vec<Vec<u8>>) {
        let mut client = ClientConfig::builder_with_provider(Arc::new(default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(RootCertStore::empty())
            .with_no_client_auth();
        client.alpn_protocols = protocols.iter().map(|name| name.to_vec()).collect();
        // A client that connects to an address sends no name.
        let asked = ServerName::try_from(name.unwrap_or("192.0.2.1"))
            .unwrap()
            .to_owned();
        let mut client = ClientConnection::new(Arc::new(client), asked).unwrap();
        let mut hello = Vec::new();
        client.write_tls(&mut hello).unwrap();
        let mut acceptor = rustls::server::Acceptor::default();
        acceptor.read_tls(&mut hello.as_slice()).unwrap();
        let Ok(Some(accepted)) = acceptor.accept() else {
            panic!("the first message of a client was not read");
        };
        let (config, answer) = tls.answer(&accepted.client_hello());
        // Whatever is answered, nothing of this connection is kept for a later one.
        assert!(!config.session_storage.can_cache());
        assert!(!config.ticketer.enabled());
        assert_eq!(config.send_tls13_tickets, 0);
        assert_eq!(config.max_early_data_size, 0);
        (answer, config.alpn_protocols.clone())
    }

    #[test]
    fn desk_phones_may_ask_for_their_name_or_for_none() {
        let phones = tls(Role::Phones, true, false);
        let none: Vec<Vec<u8>> = Vec::new();
        assert_eq!(
            answers(&phones, Some(PHONES_NAME), &[]),
            (Answer::Site, none.clone())
        );
        assert_eq!(answers(&phones, None, &[]), (Answer::Site, none.clone()));
        // The name of the pages is another name, and so is a name that only begins the same.
        assert_eq!(answers(&phones, Some(NAME), &[]).0, Answer::WrongName);
        assert_eq!(
            answers(&phones, Some("phones.pbx.example.test"), &[]).0,
            Answer::WrongName
        );
        // Capital letters make no other name.
        assert_eq!(
            answers(&phones, Some("Phones.PBX.example"), &[]).0,
            Answer::Site
        );
        // Desk phones are never asked for a proof, whatever lies there and whatever a client
        // names.
        let phones = tls(Role::Phones, true, true);
        assert_eq!(
            answers(&phones, Some(PHONES_NAME), &[PROOF]),
            (Answer::Site, none)
        );
    }

    #[test]
    fn pages_have_to_be_asked_for_by_their_name() {
        let web = tls(Role::Web, true, false);
        let pages = vec![PAGES.to_vec()];
        assert_eq!(
            answers(&web, Some(NAME), &[PAGES]),
            (Answer::Site, pages.clone())
        );
        assert_eq!(
            answers(&web, Some(NAME), &[]),
            (Answer::Site, pages.clone())
        );
        assert_eq!(answers(&web, None, &[PAGES]).0, Answer::WrongName);
        assert_eq!(
            answers(&web, Some(PHONES_NAME), &[PAGES]).0,
            Answer::WrongName
        );
        assert_eq!(
            answers(&web, Some("other.example"), &[PAGES]).0,
            Answer::WrongName
        );
        // Without a proof, a client that asks for one is offered pages, which it does not take.
        assert_eq!(answers(&web, Some(NAME), &[PROOF]), (Answer::Site, pages));
    }

    #[test]
    fn a_proof_is_shown_only_to_who_asks_for_it_and_for_our_names() {
        let web = tls(Role::Web, true, true);
        let proof = vec![PROOF.to_vec()];
        let pages = vec![PAGES.to_vec()];
        assert_eq!(
            answers(&web, Some(NAME), &[PROOF]),
            (Answer::Proof, proof.clone())
        );
        assert_eq!(
            answers(&web, Some(PHONES_NAME), &[PROOF]),
            (Answer::Proof, proof.clone())
        );
        assert_eq!(
            answers(&web, Some("other.example"), &[PROOF]).0,
            Answer::WrongName
        );
        assert_eq!(answers(&web, None, &[PROOF]).0, Answer::WrongName);
        // A browser gets the site as before, also one that names both.
        assert_eq!(
            answers(&web, Some(NAME), &[PAGES]),
            (Answer::Site, pages.clone())
        );
        assert_eq!(
            answers(&web, Some(NAME), &[PROOF, PAGES]),
            (Answer::Site, pages.clone())
        );
        assert_eq!(
            answers(&web, Some(NAME), &[PAGES, PROOF]),
            (Answer::Site, pages)
        );
        assert_eq!(
            answers(&web, Some(PHONES_NAME), &[PAGES]).0,
            Answer::WrongName
        );
        // A site that has no certificate yet can prove its name all the same.
        let new = tls(Role::Web, false, true);
        assert_eq!(answers(&new, Some(NAME), &[PROOF]), (Answer::Proof, proof));
        assert_eq!(answers(&new, Some(NAME), &[PAGES]).0, Answer::NoCertificate);
    }

    #[test]
    fn without_a_certificate_everybody_is_refused() {
        let phones = tls(Role::Phones, false, false);
        assert_eq!(
            answers(&phones, Some(PHONES_NAME), &[]).0,
            Answer::NoCertificate
        );
        assert_eq!(answers(&phones, None, &[]).0, Answer::NoCertificate);
        assert_eq!(answers(&phones, Some(NAME), &[]).0, Answer::WrongName);
        let web = tls(Role::Web, false, false);
        assert_eq!(answers(&web, Some(NAME), &[PAGES]).0, Answer::NoCertificate);
        assert_eq!(answers(&web, None, &[PAGES]).0, Answer::WrongName);
    }

    fn failed(error: rustls::Error) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, error)
    }

    #[test]
    fn each_end_has_its_word() {
        let words = [
            (End::Closed, "closed", "closed"),
            (End::NotTls, "not_tls", "not_tls"),
            (End::WrongName, "wrong_name", "wrong_name"),
            (
                End::NothingInCommon,
                "nothing_in_common",
                "nothing_in_common",
            ),
            (End::TooSlow, "too_slow", "too_slow"),
            (End::RefusedUs, "refused_us", "refused_us"),
            (End::TooMany, "too_many", "too_many"),
            (End::PushedOut, "pushed_out", "pushed_out"),
            (End::Away, "engine_away", "server_away"),
            (End::EngineAway, "engine_away", "engine_away"),
            (End::TurnedAway, "turned_away", "turned_away"),
            (End::Silent, "silent", "silent"),
            (End::Fault, "fault", "fault"),
        ];
        for (end, phones, web) in words {
            assert_eq!(end.word(Role::Phones), phones);
            assert_eq!(end.word(Role::Web), web);
        }
    }

    #[test]
    fn a_failure_is_called_by_what_it_was() {
        let alert = |alert| failed(rustls::Error::AlertReceived(alert));
        let cases = [
            // The client does not take our certificate, and says why.
            (
                alert(AlertDescription::UnknownCA),
                End::RefusedUs,
                Some(Refusal::UnknownRoot),
            ),
            (
                alert(AlertDescription::CertificateExpired),
                End::RefusedUs,
                Some(Refusal::Expired),
            ),
            (
                alert(AlertDescription::BadCertificate),
                End::RefusedUs,
                Some(Refusal::Bad),
            ),
            (
                alert(AlertDescription::CertificateUnknown),
                End::RefusedUs,
                Some(Refusal::Bad),
            ),
            (
                alert(AlertDescription::DecryptError),
                End::RefusedUs,
                Some(Refusal::Bad),
            ),
            // The client finds nothing that it can speak, or we find nothing.
            (
                alert(AlertDescription::HandshakeFailure),
                End::NothingInCommon,
                None,
            ),
            (
                alert(AlertDescription::ProtocolVersion),
                End::NothingInCommon,
                None,
            ),
            (
                failed(PeerIncompatible::NoCipherSuitesInCommon.into()),
                End::NothingInCommon,
                None,
            ),
            (
                failed(PeerIncompatible::NoKxGroupsInCommon.into()),
                End::NothingInCommon,
                None,
            ),
            (
                failed(PeerIncompatible::Tls12NotOffered.into()),
                End::NothingInCommon,
                None,
            ),
            (
                failed(rustls::Error::NoApplicationProtocol),
                End::NothingInCommon,
                None,
            ),
            // It goes.
            (alert(AlertDescription::CloseNotify), End::Closed, None),
            (alert(AlertDescription::UserCanceled), End::Closed, None),
            (io::ErrorKind::UnexpectedEof.into(), End::Closed, None),
            (io::ErrorKind::ConnectionReset.into(), End::Closed, None),
            (io::ErrorKind::TimedOut.into(), End::Closed, None),
            (
                io::Error::new(io::ErrorKind::UnexpectedEof, "tls handshake eof"),
                End::Closed,
                None,
            ),
            // It does not speak TLS, or not as TLS is spoken.
            (
                failed(InvalidMessage::InvalidContentType.into()),
                End::NotTls,
                None,
            ),
            (failed(rustls::Error::DecryptError), End::NotTls, None),
            (alert(AlertDescription::DecodeError), End::NotTls, None),
            (io::Error::other(TooMuch), End::NotTls, None),
            // Something of ours.
            (
                failed(rustls::Error::General("anything".into())),
                End::Fault,
                None,
            ),
            (
                failed(CertificateError::BadEncoding.into()),
                End::Fault,
                None,
            ),
            (io::Error::other("anything"), End::Fault, None),
        ];
        for (error, end, refusal) in cases {
            assert_eq!(end_of(&error), (end, refusal), "{error:?}");
        }
    }
}
