//! The handshake that gives the keys for the sound (DTLS, RFC 5764), and who we are in it. The
//! browser begins it, so we are always the server.

use std::{
    fmt,
    sync::Arc,
    time::{Duration, Instant},
};

use dimpl::{
    Config, Dtls, DtlsCertificate, Output, SrtpProfile,
    certificate::generate_self_signed_certificate, crypto::rust_crypto,
};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::srtp::Keys;

/// Until the first repeat. The way is known by then and works, so nobody waits for long.
const REPEAT_AFTER: Duration = Duration::from_millis(250);
const REPEATS: usize = 5;
const LONGEST: Duration = Duration::from_secs(20);
/// What cannot be read in front of the first real packet must not end the call.
const TRIES: u8 = 3;
/// Of one packet that we send. Longer than any that the settings below allow.
const PACKET: usize = 2048;

/// What a certificate is known by: its SHA-256.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Print([u8; 32]);

impl Print {
    fn of(certificate: &[u8]) -> Self {
        Self(Sha256::digest(certificate).into())
    }

    /// As it stands in an SDP behind `sha-256`: `4A:AD:...`, in capitals or not.
    pub fn read(text: &str) -> Option<Self> {
        let mut print = [0; 32];
        let mut parts = text.split(':');
        for byte in &mut print {
            let part = parts.next().filter(|part| part.len() == 2)?;
            // It would take a sign as well.
            let is_hex = part.bytes().all(|digit| digit.is_ascii_hexdigit());
            *byte = u8::from_str_radix(part, 16).ok().filter(|_| is_hex)?;
        }
        parts.next().is_none().then_some(Self(print))
    }
}

impl fmt::Display for Print {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (at, byte) in self.0.iter().enumerate() {
            let sign = if at == 0 { "" } else { ":" };
            write!(f, "{sign}{byte:02X}")?;
        }
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
#[error("a certificate for calls in the browser could not be made: {0}")]
pub struct NoIdentity(String);

/// Our own certificate, made at each start. Nobody has to know it before: each SDP says what it
/// is known by.
pub struct Identity {
    config: Arc<Config>,
    certificate: DtlsCertificate,
    print: Print,
    /// What `Duration`s are counted from.
    start: Instant,
}

impl Identity {
    pub fn new(start: Instant) -> Result<Self, NoIdentity> {
        Self::with(start, |builder| builder)
    }

    fn with(
        start: Instant,
        change: impl FnOnce(dimpl::ConfigBuilder) -> dimpl::ConfigBuilder,
    ) -> Result<Self, NoIdentity> {
        let certificate =
            generate_self_signed_certificate().map_err(|err| NoIdentity(err.to_string()))?;
        let builder = Config::builder()
            .with_crypto_provider(rust_crypto::default_provider())
            .srtp_profiles(&[SrtpProfile::AES128_CM_SHA1_80])
            .require_client_certificate(true)
            // Whoever begins has shown the password of the call from there already.
            .use_server_cookie(false)
            .flight_start_rto(REPEAT_AFTER)
            .flight_retries(REPEATS)
            .handshake_timeout(LONGEST);
        let config = change(builder)
            .build()
            .map_err(|err| NoIdentity(err.to_string()))?;
        Ok(Self {
            config: Arc::new(config),
            print: Print::of(&certificate.certificate),
            certificate,
            start,
        })
    }

    pub fn print(&self) -> Print {
        self.print
    }
}

/// There will be no keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Failed {
    #[error("its certificate is not the one that its SDP names")]
    WrongCertificate,
    #[error("the handshake failed")]
    Handshake,
}

/// For both ways.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pair {
    pub ours: Keys,
    pub theirs: Keys,
}

/// How one side of it is made. Ours takes whichever version the browser has.
type Make = fn(Arc<Config>, DtlsCertificate, Instant) -> Dtls;

/// One handshake, and the little that comes behind it.
pub struct Handshake {
    identity: Arc<Identity>,
    dtls: Dtls,
    make: Make,
    is_client: bool,
    /// Which certificate the other side has to have.
    expected: Print,
    is_right: bool,
    has_keys: bool,
    is_over: bool,
    failures: u8,
    /// When to call `due`.
    next: Option<Duration>,
}

impl Handshake {
    pub fn new(identity: &Arc<Identity>, expected: Print) -> Self {
        Self::on(identity, expected, false)
    }

    fn on(identity: &Arc<Identity>, expected: Print, is_client: bool) -> Self {
        Self::made(identity, expected, is_client, Dtls::new_auto)
    }

    fn made(identity: &Arc<Identity>, expected: Print, is_client: bool, make: Make) -> Self {
        let mut dtls = make(
            Arc::clone(&identity.config),
            identity.certificate.clone(),
            identity.start,
        );
        dtls.set_active(is_client);
        Self {
            identity: Arc::clone(identity),
            dtls,
            make,
            is_client,
            expected,
            is_right: false,
            has_keys: false,
            is_over: false,
            failures: 0,
            next: None,
        }
    }

    /// The side of a browser, for tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn begun(identity: &Arc<Identity>, expected: Print) -> Self {
        let mut client = Self::on(identity, expected, true);
        client.next = Some(Duration::ZERO);
        client
    }

    pub fn expected(&self) -> Print {
        self.expected
    }

    pub fn next_due(&self) -> Option<Duration> {
        self.next
    }

    /// What has to go back comes to `out`. Gives the keys once.
    pub fn receive(
        &mut self,
        now: Duration,
        packet: &[u8],
        out: &mut Vec<Vec<u8>>,
    ) -> Result<Option<Pair>, Failed> {
        self.step(now, out, |dtls| dtls.handle_packet(packet))
    }

    pub fn due(&mut self, now: Duration, out: &mut Vec<Vec<u8>>) -> Result<Option<Pair>, Failed> {
        self.step(now, out, |_| Ok(()))
    }

    fn step(
        &mut self,
        now: Duration,
        out: &mut Vec<Vec<u8>>,
        work: impl FnOnce(&mut Dtls) -> Result<(), dimpl::Error>,
    ) -> Result<Option<Pair>, Failed> {
        if self.is_over {
            return Ok(None);
        }
        let at = self.identity.start + now;
        let done = self
            .dtls
            .handle_timeout(at)
            .and_then(|()| work(&mut self.dtls));
        // Also after an error: the other side should hear of it.
        let pair = self.drain(out)?;
        let Err(err) = done else {
            return Ok(pair);
        };
        tracing::debug!(%err, "a handshake for sound ended");
        self.next = None;
        if self.has_keys {
            // The sound does not need it any more.
            self.is_over = true;
            return Ok(pair);
        }
        self.failures += 1;
        if self.failures >= TRIES || matches!(err, dimpl::Error::Timeout(_)) {
            self.is_over = true;
            return Err(Failed::Handshake);
        }
        let failures = self.failures;
        *self = Self::made(&self.identity, self.expected, self.is_client, self.make);
        self.failures = failures;
        Ok(None)
    }

    fn drain(&mut self, out: &mut Vec<Vec<u8>>) -> Result<Option<Pair>, Failed> {
        let mut buffer = vec![0; PACKET];
        let mut pair = None;
        let mut is_done = false;
        loop {
            match self.dtls.poll_output(&mut buffer) {
                Output::Packet(packet) => out.push(packet.to_vec()),
                Output::BufferTooSmall { needed } => buffer.resize(needed, 0),
                Output::Timeout(at) => {
                    self.next = Some(at.saturating_duration_since(self.identity.start));
                    if is_done && !self.has_keys {
                        // It knows none of our ciphers for sound.
                        self.is_over = true;
                        return Err(Failed::Handshake);
                    }
                    return Ok(pair);
                }
                Output::PeerCert(certificate) => {
                    let print = Print::of(certificate);
                    self.is_right = print.0.ct_eq(&self.expected.0).into();
                    if !self.is_right {
                        self.is_over = true;
                        return Err(Failed::WrongCertificate);
                    }
                }
                Output::KeyingMaterial(keys, SrtpProfile::AES128_CM_SHA1_80) if self.is_right => {
                    pair = split(&keys, self.is_client);
                    self.has_keys = pair.is_some();
                }
                Output::Connected => is_done = true,
                // Nobody has anything else to say here.
                _ => {}
            }
        }
    }
}

/// The key of the client, of the server, and the same for the salts (RFC 5764, 4.2).
fn split(keys: &[u8], is_client: bool) -> Option<Pair> {
    let (client_key, rest) = keys.split_first_chunk()?;
    let (server_key, rest) = rest.split_first_chunk()?;
    let (client_salt, rest) = rest.split_first_chunk()?;
    let server_salt = rest.try_into().ok()?;
    let client = Keys {
        key: *client_key,
        salt: *client_salt,
    };
    let server = Keys {
        key: *server_key,
        salt: server_salt,
    };
    let (ours, theirs) = if is_client {
        (client, server)
    } else {
        (server, client)
    };
    Some(Pair { ours, theirs })
}

#[cfg(test)]
mod tests;
