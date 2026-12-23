//! Hands mails to the mail server of the site, over TLS and in no other way.
//!
//! What that server says is never logged or shown, because it can repeat addresses.

use std::{error::Error, io, time::Duration};

use lettre::{
    Address, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{
        Attachment, Mailbox, MultiPart, SinglePart,
        header::{ContentType, HeaderName, HeaderValue},
    },
    transport::smtp::{
        self,
        authentication::Credentials,
        client::{Certificate, CertificateStore, Tls, TlsParameters},
        extension::ClientId,
    },
};
use rustls::CertificateError;
use thiserror::Error;
use tokio::time::timeout;

use super::{
    Encryption, MAIL_FROM, MailSettings, SMTP_CA_FILE, SMTP_PASSWORD_FILE, SMTP_SERVER, SMTP_USER,
    letter::Letter,
};
use crate::{
    push::{Setting, read_file},
    random,
    signin::site::SiteUrl,
    types::MailAddress,
};

/// For opening the connection. The rest is up to whoever sends the mail.
const CONNECT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum MailError {
    #[error("the mail server cannot be reached")]
    Unreachable,
    #[error("the mail server does not answer in time")]
    TimedOut,
    #[error("the mail server has no valid certificate: {0}")]
    Certificate(&'static str),
    #[error("the mail server does not offer TLS or a way to sign in, or both speak differently")]
    Unusable,
    #[error("the mail server refuses the user name or the password (code {0})")]
    SignIn(u16),
    #[error("the mail server refuses the mail (code {0})")]
    Refused(u16),
}

impl MailError {
    /// Whether every other mail would fail in the same way.
    pub fn is_general(self) -> bool {
        // 421 is how a server says goodbye.
        !matches!(self, Self::Refused(code) if code != 421)
    }
}

pub struct Sender {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Address,
}

impl Sender {
    /// Reads the files. Connects nowhere. The error names a setting, and never what is in it.
    pub fn new(settings: &MailSettings, url: Option<&SiteUrl>) -> Result<Self, String> {
        let missing = |name| format!("{name} is missing or not valid");
        let server = settings.server.as_ref();
        let server = server.ok_or_else(|| missing(SMTP_SERVER))?;
        let from = settings.from.as_ref();
        let from = from.and_then(|from| from.expose().parse::<Address>().ok());
        let from = from.ok_or_else(|| missing(MAIL_FROM))?;
        let url =
            url.ok_or("RUSTERISK_URL is missing or not valid, and mails need it for links")?;

        let tls = TlsParameters::builder(server.host.clone());
        let tls = match setting(SMTP_CA_FILE, settings.ca_file.as_ref()) {
            None => tls.certificate_store(CertificateStore::WebpkiRoots),
            Some(file) => {
                let authority = Certificate::from_pem(&read_file(&file)?)
                    .map_err(|_| file.problem("does not hold a certificate"))?;
                tls.certificate_store(CertificateStore::None)
                    .add_root_certificate(authority)
            }
        };
        let tls = tls.build().map_err(|_| match settings.ca_file {
            Some(_) => format!("{SMTP_CA_FILE} does not hold a valid certificate"),
            None => missing(SMTP_SERVER),
        })?;
        // Without the word "dangerous" there is only a fixed port. Both of these need TLS.
        let transport = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&server.host)
            .port(server.port)
            .tls(match settings.encryption {
                Encryption::StartTls => Tls::Required(tls),
                Encryption::Tls => Tls::Wrapper(tls),
            })
            .timeout(Some(CONNECT))
            .hello_name(client_id(url.host()));

        let user = setting(SMTP_USER, settings.user.as_ref());
        let password = setting(SMTP_PASSWORD_FILE, settings.password_file.as_ref());
        let transport = match (user, password) {
            (None, None) => transport,
            (Some(user), Some(file)) => {
                let password = password_in(&read_file(&file)?)
                    .ok_or_else(|| file.problem("does not hold a password in one line"))?;
                transport.credentials(Credentials::new(user.value.to_owned(), password))
            }
            (Some(_), None) => return Err(missing(SMTP_PASSWORD_FILE)),
            (None, Some(_)) => return Err(missing(SMTP_USER)),
        };
        Ok(Self {
            transport: transport.build(),
            from,
        })
    }

    pub async fn send(
        &self,
        to: &MailAddress,
        letter: Letter,
        within: Duration,
    ) -> Result<(), MailError> {
        // An address that this library does not accept is refused before it gets here.
        let to = to.expose().parse::<Address>();
        let to = to.map_err(|_| MailError::Unusable)?;
        let mail = self.write(to, letter).map_err(|_| MailError::Unusable)?;
        // A server can take the connection and never say anything.
        match timeout(within, self.transport.send(mail)).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(error)) => Err(kind_of(&error)),
            Err(_) => Err(MailError::TimedOut),
        }
    }

    fn write(&self, to: Address, letter: Letter) -> Result<Message, lettre::error::Error> {
        let id = format!("<{}@{}>", random::hex::<16>(), self.from.domain());
        // So that nobody's holiday message comes back.
        let name = HeaderName::new_from_ascii_str("Auto-Submitted");
        let mail = Message::builder()
            .from(Mailbox::new(None, self.from.clone()))
            .to(Mailbox::new(None, to))
            .subject(letter.subject)
            .message_id(Some(id))
            .raw_header(HeaderValue::new(name, "auto-generated".into()));
        let text = SinglePart::plain(letter.text);
        let Some(recording) = letter.recording else {
            return mail.singlepart(text);
        };
        let sound = ContentType::parse("audio/wav").unwrap_or(ContentType::TEXT_PLAIN);
        let recording = Attachment::new(recording.name).body(recording.bytes, sound);
        mail.multipart(MultiPart::mixed().singlepart(text).singlepart(recording))
    }
}

fn setting<'a>(name: &'static str, value: Option<&'a String>) -> Option<Setting<'a>> {
    value.map(|value| Setting { name, value })
}

/// Editors leave a line break at the end. Anything else that does not belong in a password is a
/// sign that this is another file.
fn password_in(file: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(file).ok()?;
    let text = text.strip_suffix('\n').unwrap_or(text);
    let text = text.strip_suffix('\r').unwrap_or(text);
    let is_password = !text.is_empty() && !text.contains(char::is_control);
    is_password.then(|| text.to_owned())
}

fn client_id(host: &str) -> ClientId {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    match (bare.parse(), bare.parse()) {
        (Ok(v4), _) => ClientId::Ipv4(v4),
        (_, Ok(v6)) => ClientId::Ipv6(v6),
        _ => ClientId::Domain(host.to_owned()),
    }
}

fn kind_of(error: &smtp::Error) -> MailError {
    if let Some(code) = error.status().map(u16::from) {
        // Those that RFC 4954 gives for signing in.
        return match code {
            432 | 454 | 530 | 534 | 535 | 538 => MailError::SignIn(code),
            _ => MailError::Refused(code),
        };
    }
    let mut source = error.source();
    while let Some(cause) = source {
        if let Some(reason) = cause.downcast_ref::<io::Error>().and_then(tls_problem) {
            return MailError::Certificate(reason);
        }
        source = cause.source();
    }
    if error.is_timeout() {
        MailError::TimedOut
    } else if error.is_client() || error.is_response() {
        MailError::Unusable
    } else if error.is_tls() {
        MailError::Certificate("the encryption could not be started")
    } else {
        MailError::Unreachable
    }
}

/// In our own words, because the library repeats names that are in the certificate.
fn tls_problem(error: &io::Error) -> Option<&'static str> {
    let error = error.get_ref()?.downcast_ref::<rustls::Error>()?;
    let rustls::Error::InvalidCertificate(reason) = error else {
        return Some("the encryption could not be started");
    };
    Some(match reason {
        CertificateError::UnknownIssuer => "nobody we know has issued it",
        CertificateError::Expired | CertificateError::ExpiredContext { .. } => "it has expired",
        CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => {
            "it is for another name"
        }
        _ => "it cannot be verified",
    })
}
