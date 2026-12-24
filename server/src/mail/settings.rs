//! What the site says about its mail server.

use std::{fmt, str::FromStr};

use crate::types::MailAddress;

pub const SMTP_SERVER: &str = "RUSTERISK_SMTP_SERVER";
pub const SMTP_TLS: &str = "RUSTERISK_SMTP_TLS";
pub const SMTP_USER: &str = "RUSTERISK_SMTP_USER";
pub const SMTP_PASSWORD_FILE: &str = "RUSTERISK_SMTP_PASSWORD_FILE";
pub const SMTP_CA_FILE: &str = "RUSTERISK_SMTP_CA_FILE";
pub const MAIL_FROM: &str = "RUSTERISK_MAIL_FROM";
pub const WARNING_MAIL: &str = "RUSTERISK_WARNING_MAIL";

/// The settings as far as they are valid. Whether they are enough is found out later, because
/// mail must not keep the service from starting.
#[derive(Debug, Clone, Default)]
pub struct MailSettings {
    /// A mail server is named, even if not in a way that makes sense. Then mail is not just off.
    pub is_wanted: bool,
    pub server: Option<MailServer>,
    pub encryption: Encryption,
    pub user: Option<String>,
    pub password_file: Option<String>,
    pub ca_file: Option<String>,
    pub from: Option<MailAddress>,
    /// Whoever looks after the site. Warnings go there.
    pub warnings: Option<MailAddress>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailServer {
    pub host: String,
    pub port: u16,
}

/// There is no third one: a mail that cannot be encrypted is not sent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Encryption {
    /// Starts in the clear, and turns to TLS before anything is said that matters.
    #[default]
    StartTls,
    Tls,
}

/// Says what a setting has to look like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unclear(&'static str);

impl fmt::Display for Unclear {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl FromStr for MailServer {
    type Err = Unclear;

    fn from_str(value: &str) -> Result<Self, Unclear> {
        let unclear = Unclear("must be host:port, such as mail.example:587");
        let (host, port) = value.rsplit_once(':').ok_or(unclear)?;
        // An IPv6 address has brackets here, and nowhere else.
        let bare = host.strip_prefix('[').and_then(|h| h.strip_suffix(']'));
        let host = match bare {
            Some(address) => address.parse::<std::net::Ipv6Addr>().ok().map(|_| address),
            None => Some(host).filter(|host| {
                !host.is_empty()
                    && host
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
            }),
        };
        let port = port.parse().ok().filter(|port| *port != 0);
        match (host, port) {
            (Some(host), Some(port)) => Ok(Self {
                host: host.to_owned(),
                port,
            }),
            _ => Err(unclear),
        }
    }
}

impl FromStr for Encryption {
    type Err = Unclear;

    fn from_str(value: &str) -> Result<Self, Unclear> {
        match value {
            "starttls" => Ok(Self::StartTls),
            "tls" => Ok(Self::Tls),
            _ => Err(Unclear("must be starttls or tls")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mail_servers() {
        for (text, host, port) in [
            ("mail.example:587", "mail.example", 587),
            ("192.0.2.1:25", "192.0.2.1", 25),
            ("[2001:db8::1]:465", "2001:db8::1", 465),
        ] {
            let server: MailServer = text.parse().unwrap();
            assert_eq!((server.host.as_str(), server.port), (host, port));
        }
        for bad in [
            "",
            "mail.example",
            ":587",
            "mail.example:",
            "mail.example:0",
            "mail.example:70000",
            "2001:db8::1:465",
            "[mail.example]:587",
            "user@mail.example:587",
            "smtp://mail.example:587",
            "mail.example:587\r\n",
        ] {
            assert!(bad.parse::<MailServer>().is_err(), "{bad:?}");
        }
    }
}
