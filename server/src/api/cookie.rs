//! The two cookies. Their names begin with `__Host-`, which makes browsers insist that they are
//! `Secure`, belong to this host alone and were set by it.

use std::time::Duration;

use axum::http::{HeaderMap, HeaderValue, header::COOKIE};

use crate::types::{CookieSecret, SecretHash};

/// Who is signed in.
pub const SESSION: &str = "__Host-rusterisk";
/// That someone has signed in with this browser before. It gives no access.
pub const BROWSER: &str = "__Host-rusterisk-browser";

const YEAR: Duration = Duration::from_secs(365 * 24 * 60 * 60);

/// The hash of a cookie. `None` if it is missing, malformed, or there twice.
pub fn read(headers: &HeaderMap, name: &str) -> Option<SecretHash> {
    let mut found = headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|header| header.to_str().ok())
        .flat_map(|header| header.split(';'))
        .filter_map(|cookie| cookie.trim().split_once('='))
        .filter(|(given, _)| *given == name);
    let (_, value) = found.next()?;
    if found.next().is_some() {
        return None;
    }
    CookieSecret::parse(value).map(|secret| SecretHash::of(secret.expose()))
}

/// Ends with the browser, unless the session has ended before.
pub fn session(secret: &CookieSecret) -> HeaderValue {
    set(SESSION, secret.expose(), None)
}

pub fn browser(secret: &CookieSecret) -> HeaderValue {
    set(BROWSER, secret.expose(), Some(YEAR))
}

pub fn end_session() -> HeaderValue {
    set(SESSION, "", Some(Duration::ZERO))
}

fn set(name: &str, value: &str, life: Option<Duration>) -> HeaderValue {
    let mut text = format!("{name}={value}; Path=/; Secure; HttpOnly; SameSite=Strict");
    if let Some(life) = life {
        text.push_str(&format!("; Max-Age={}", life.as_secs()));
    }
    let mut value = HeaderValue::try_from(text).expect("a cookie is made of plain characters");
    value.set_sensitive(true);
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookies_are_out_of_reach_for_scripts_other_sites_and_plain_http() {
        let secret = CookieSecret::generate();
        for (cookie, name) in [
            (session(&secret), SESSION),
            (browser(&secret), BROWSER),
            (end_session(), SESSION),
        ] {
            let text = cookie.to_str().unwrap();
            assert!(name.starts_with("__Host-") && text.starts_with(&format!("{name}=")));
            for part in ["Path=/", "Secure", "HttpOnly", "SameSite=Strict"] {
                assert!(text.split("; ").any(|p| p == part), "{text}: {part}");
            }
            assert!(!text.contains("Domain"));
        }
    }

    #[test]
    fn only_one_well_formed_cookie_counts() {
        let secret = CookieSecret::generate();
        let value = secret.expose();
        let read = |headers: &[&str]| {
            let mut map = HeaderMap::new();
            for header in headers {
                map.append(COOKIE, header.parse().unwrap());
            }
            super::read(&map, SESSION).is_some_and(|hash| hash.matches(&SecretHash::of(value)))
        };
        let good = format!("{SESSION}={value}");
        assert!(read(&[&good]));
        assert!(read(&[&format!("a=b; {good}; {BROWSER}={value}")]));
        assert!(read(&["a=b", &good]));
        for bad in [
            vec![],
            vec![format!("{SESSION}=")],
            vec![format!("{SESSION}={}", &value[1..])],
            vec![format!("{SESSION}={}", value.to_uppercase())],
            vec![format!("{BROWSER}={value}")],
            vec![format!("x{good}")],
            vec![good.clone(), good.clone()],
            vec![format!("{good}; {SESSION}=x")],
        ] {
            let bad: Vec<&str> = bad.iter().map(String::as_str).collect();
            assert!(!read(&bad), "{bad:?}");
        }
    }
}
