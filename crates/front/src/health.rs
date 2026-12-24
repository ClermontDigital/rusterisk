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
//!
//! If the front is installed where its clients seem to come from that address, as with the
//! network of the host or behind a proxy on the same machine, nobody is served and the answer
//! to the question is still yes. So the front counts what comes from there, and its log says
//! so when that is far more than Docker asks.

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

/// What the log says when more comes from that address than the question.
pub const TOO_MANY: &str = "connections come from 127.0.0.1 far more often than anybody asks \
                            whether the front is well, and none of them is passed on. If they \
                            are clients, the front runs where it must not: in the network of \
                            the host, or behind a proxy on its own machine";

/// Counts what comes from the address of the question.
#[derive(Debug, Default)]
pub struct Asked {
    /// Since when they are counted, and how many have come since.
    since: Option<Instant>,
    count: u32,
    /// When the log last said that they are too many.
    said: Option<Instant>,
}

impl Asked {
    /// One more has come. Gives whether the log is to say now that they are too many.
    pub fn one_more(&mut self, now: Instant) -> bool {
        let counted = |since: Instant| now.saturating_duration_since(since) < limits::OWN_TIME;
        if self.since.is_some_and(counted) {
            self.count = self.count.saturating_add(1);
        } else {
            (self.since, self.count) = (Some(now), 1);
        }
        if self.count <= limits::OWN_QUESTIONS {
            return false;
        }
        let lately = |said: Instant| now.saturating_duration_since(said) < limits::OWN_SAID;
        if self.said.is_some_and(lately) {
            return false;
        }
        self.said = Some(now);
        true
    }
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn far_more_than_the_question_from_its_address_is_said_once_a_minute() {
        let start = Instant::now();
        let mut asked = Asked::default();
        let mut comes = |after: u64| asked.one_more(start + Duration::from_millis(after));
        // As often as Docker asks while a front starts, and twice as often.
        for second in 0..120 {
            assert!(!comes(second * 1000));
            assert!(!comes(second * 1000 + 500));
        }
        // Far more often. It is said at the first one beyond the number, and then once a
        // minute for as long as they come.
        let said: Vec<u64> = (0..2000)
            .filter(|number| comes(200_000 + number * 100))
            .collect();
        assert_eq!(said, [u64::from(limits::OWN_QUESTIONS), 620, 1220, 1820]);
        // After a pause it is counted anew.
        for number in 0..u64::from(limits::OWN_QUESTIONS) {
            assert!(!comes(900_000 + number));
        }
        assert!(comes(900_100));
    }
}
