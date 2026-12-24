//! The question that Docker asks of a front: does it do its work?
//!
//! `rusterisk-front healthcheck` runs beside the front, in its container, and finishes a TLS
//! handshake with it. It takes whatever certificate it is shown, also one that has expired,
//! because a front that goes back to an older certificate must count as well. It only wants to
//! see that the front has the key of what it shows. Whether the engine or the server is there is
//! not its business.
//!
//! The front knows this visitor by its address, 127.0.0.1, which nobody outside the container
//! can have. Such a connection ends after its handshake: nothing of it reaches the socket behind
//! the front, and it has no line in the log. And until the front has run for a while, it is
//! closed at once, so that a front that fails soon after each start never counts as well.

use std::{
    fmt::Display,
    io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream},
    sync::Arc,
    time::Instant,
};

use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{self, CryptoProvider, aws_lc_rs::default_provider},
    pki_types::{CertificateDer, ServerName, UnixTime},
};

use crate::{limits, settings::Settings};

/// The word after the name of the program that asks the question.
pub const WORD: &str = "healthcheck";

/// The address that the question comes from.
const OWN: Ipv4Addr = Ipv4Addr::LOCALHOST;

/// Whether a connection is the question, by where it comes from.
pub fn own(peer: SocketAddrV4) -> bool {
    *peer.ip() == OWN
}

/// Takes every certificate, and still wants the proof that the other side has its key.
#[derive(Debug)]
struct Whatever(Arc<CryptoProvider>);

impl ServerCertVerifier for Whatever {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let known = &self.0.signature_verification_algorithms;
        crypto::verify_tls12_signature(message, certificate, signed, known)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let known = &self.0.signature_verification_algorithms;
        crypto::verify_tls13_signature(message, certificate, signed, known)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// How the question is asked: with every certificate taken.
pub fn config() -> Result<ClientConfig, rustls::Error> {
    let provider = Arc::new(default_provider());
    let whatever = Arc::new(Whatever(Arc::clone(&provider)));
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(whatever)
        .with_no_client_auth();
    Ok(config)
}

fn not(why: impl Display) -> String {
    format!("the front does not finish a handshake: {why}")
}

/// Asks the front that runs with these settings. Says why if it is not well.
pub fn check(settings: &Settings) -> Result<(), String> {
    let asked = Instant::now();
    // A front listens on every address, and this one is its own.
    let at = if settings.listen.ip().is_unspecified() {
        SocketAddrV4::new(OWN, settings.listen.port())
    } else {
        settings.listen
    };
    let connected = TcpStream::connect_timeout(&SocketAddr::V4(at), limits::CHECK);
    let mut tcp = connected.map_err(not)?;
    let time = Some(limits::CHECK);
    let timed = tcp.set_read_timeout(time);
    timed.and(tcp.set_write_timeout(time)).map_err(not)?;

    let config = config().map_err(not)?;
    let name = ServerName::try_from(settings.name.clone()).map_err(not)?;
    let client = ClientConnection::new(Arc::new(config), name);
    let mut client = client.map_err(not)?;
    while client.is_handshaking() {
        if asked.elapsed() >= limits::CHECK {
            return Err(not(io::Error::from(io::ErrorKind::TimedOut)));
        }
        client.complete_io(&mut tcp).map_err(not)?;
    }
    // That was the question. The front is told that nothing more comes, as TLS has it.
    client.send_close_notify();
    let _ = client.complete_io(&mut tcp);
    Ok(())
}
