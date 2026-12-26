//! The web GUI as a browser gets it.

use std::fs;

use serde_json::Value;

use crate::{people::SITE, support::TestServer};

async fn with_files(url: Option<&str>) -> TestServer {
    TestServer::without_engine(|config| {
        let dir = config.data_dir.with_file_name("web");
        fs::create_dir_all(dir.join("assets")).unwrap();
        fs::write(dir.join("index.html"), "<!doctype html>").unwrap();
        fs::write(dir.join("icon.svg"), "<svg/>").unwrap();
        fs::write(dir.join("assets/index-abc123.js"), "start()").unwrap();
        fs::write(dir.join("assets/index-abc123.css"), "body{}").unwrap();
        fs::write(dir.join("secret"), "not a page").ok();
        config.web_dir = dir;
        config.url = url.map(|url| url.parse().unwrap());
    })
    .await
}

const PAGES: [&str; 14] = [
    "/",
    "/setup",
    "/extensions/101",
    "/groups",
    "/numbers",
    "/hours",
    "/offices",
    "/lines",
    "/lines/add",
    "/lines/1767225600",
    "/activity",
    "/account",
    "/pair",
    "/voicemail",
];

#[tokio::test]
async fn pages_allow_only_their_own_files() {
    let test = with_files(Some(SITE)).await;
    for path in PAGES {
        let page = test.call("GET", path, "", Value::Null).await;
        assert_eq!(
            (page.status, page.body.as_str()),
            (200, "<!doctype html>"),
            "{path}"
        );
        assert!(page.head.contains("content-type: text/html; charset=utf-8"));
        let policy = page
            .head
            .lines()
            .find_map(|line| line.strip_prefix("content-security-policy: "));
        let policy: Vec<_> = policy.unwrap().split("; ").collect();
        for part in [
            "default-src 'none'",
            "script-src 'self'",
            "style-src 'self'",
            "connect-src 'self'",
            "media-src blob:",
            "form-action 'none'",
            "base-uri 'none'",
            "frame-ancestors 'none'",
        ] {
            assert!(policy.contains(&part), "{path}: {part}");
        }
        let text = policy.join(" ");
        for bad in ["unsafe", "*", "http", "data:"] {
            assert!(!text.contains(bad), "{path}: {bad}");
        }
        for header in [
            "cache-control: no-store",
            "x-content-type-options: nosniff",
            "referrer-policy: no-referrer",
            "cross-origin-opener-policy: same-origin",
            "x-robots-tag: noindex",
        ] {
            assert!(page.head.contains(header), "{path}: {header}");
        }
    }
}

#[tokio::test]
async fn scripts_and_styles_are_kept_and_nothing_else_is_served() {
    let test = with_files(Some(SITE)).await;
    for (path, kind) in [
        ("/assets/index-abc123.js", "text/javascript"),
        ("/assets/index-abc123.css", "text/css"),
    ] {
        let file = test.call("GET", path, "", Value::Null).await;
        assert_eq!(file.status, 200, "{path}");
        assert!(
            file.head
                .contains(&format!("content-type: {kind}; charset=utf-8"))
        );
        assert!(
            file.head
                .contains("cache-control: public, max-age=31536000, immutable")
        );
        assert!(file.head.contains("x-content-type-options: nosniff"));
        assert!(
            file.head
                .contains("cross-origin-opener-policy: same-origin")
        );
        assert!(file.head.contains("x-robots-tag: noindex"));
    }
    let icon = test.call("GET", "/icon.svg", "", Value::Null).await;
    assert!(icon.status == 200 && icon.head.contains("content-type: image/svg+xml"));
    for path in [
        "/assets/",
        "/assets/other.js",
        "/assets/../secret",
        "/assets/..%2fsecret",
        "/assets/%2e%2e%2f%2e%2e%2fdata%2fsetup-code",
        "/secret",
        "/index.html",
        "/data/setup-code",
        "/api/v1/nothing",
    ] {
        let missing = test.call("GET", path, "", Value::Null).await;
        assert_eq!(
            (missing.status, missing.error()),
            (404, "not_found".into()),
            "{path}"
        );
    }
}

/// They say that nobody can sign in. Without them people would think that the server is down.
#[tokio::test]
async fn the_pages_are_there_even_when_nobody_can_sign_in() {
    let test = with_files(None).await;
    for path in PAGES {
        let page = test.call("GET", path, "", Value::Null).await;
        assert_eq!(page.status, 200, "{path}");
    }
    let session = test.call("GET", "/api/v1/session", "", Value::Null).await;
    assert_eq!(session.json()["state"], "off");
}
