//! Stand-ins for the people who use the web GUI: a browser with cookies, and an authenticator app.

use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};
use sqlx::{ConnectOptions, SqliteConnection, sqlite::SqliteConnectOptions};
use totp_rs::{Builder, Secret, Totp};

use crate::support::{HERE, Response, TestServer, exchange};

pub const SITE: &str = "https://pbx.example";
pub const PASSWORD: &str = "correct horse battery";
pub const SESSION: &str = "__Host-rusterisk";
pub const BROWSER: &str = "__Host-rusterisk-browser";

/// The service with the web GUI on. The call engine is not needed for signing in.
pub async fn site() -> TestServer {
    TestServer::without_engine(|config| config.url = Some(SITE.parse().unwrap())).await
}

/// Keeps cookies and says which site it is on, like a real one.
#[derive(Clone, Default)]
pub struct Browser {
    pub cookies: BTreeMap<String, String>,
    /// On this machine, if nothing else is said.
    pub address: Option<String>,
}

impl Browser {
    pub async fn call(
        &mut self,
        test: &TestServer,
        method: &str,
        path: &str,
        body: Value,
    ) -> Response {
        let headers = format!("Origin: {SITE}\r\nContent-Type: application/json\r\n");
        self.send(test, method, path, &headers, body).await
    }

    /// The same with headers of your choice.
    pub async fn send(
        &mut self,
        test: &TestServer,
        method: &str,
        path: &str,
        headers: &str,
        body: Value,
    ) -> Response {
        let body = if body.is_null() {
            String::new()
        } else {
            body.to_string()
        };
        let cookies: Vec<_> = self
            .cookies
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: test\r\nConnection: close\r\n{headers}\
             Cookie: {}\r\nContent-Length: {}\r\n\r\n{body}",
            cookies.join("; "),
            body.len()
        );
        let client = self.address.as_deref().unwrap_or(HERE);
        let response = exchange(test.connect_for(client).await, request.as_bytes()).await;
        self.keep_cookies(&response);
        response
    }

    pub fn keep_cookies(&mut self, response: &Response) {
        for line in response.head.lines() {
            // The head was turned into lower case, which changes nothing but the names.
            let Some(cookie) = line.strip_prefix("set-cookie: ") else {
                continue;
            };
            let (name, value) = cookie.split(';').next().unwrap().split_once('=').unwrap();
            let name = name.replace("__host-", "__Host-");
            if cookie.contains("max-age=0") {
                self.cookies.remove(&name);
            } else {
                self.cookies.insert(name, value.to_owned());
            }
        }
    }

    pub async fn state(&mut self, test: &TestServer) -> String {
        let session = self.call(test, "GET", "/api/v1/session", Value::Null).await;
        assert_eq!(session.status, 200);
        session.json()["state"].as_str().unwrap().to_owned()
    }

    /// Whether the session in the cookie still opens a door.
    pub async fn is_in(&mut self, test: &TestServer) -> bool {
        let list = self.call(test, "GET", "/api/v1/extensions", Value::Null);
        match list.await.status {
            200 => true,
            401 => false,
            other => panic!("{other}"),
        }
    }
}

pub struct Authenticator(Totp);

impl Authenticator {
    /// From the answer to a request that starts an enrolment.
    pub fn from(enrolment: &Value) -> Self {
        let secret = enrolment["totp_secret"].as_str().unwrap();
        let secret = Secret::try_from_base32(secret).unwrap();
        Self(Builder::new().with_secret(secret).build().unwrap())
    }

    /// The code that it shows now.
    pub fn code(&self) -> String {
        self.after(0)
    }

    /// The code that it will show next. It is accepted already, and is another one than `code`.
    pub fn next_code(&self) -> String {
        self.after(1)
    }

    pub fn after(&self, half_minutes: u64) -> String {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        self.0
            .generate(now.as_secs() + 30 * half_minutes)
            .to_string()
    }
}

pub struct Person {
    pub name: String,
    pub browser: Browser,
    pub authenticator: Authenticator,
    pub recovery_codes: Vec<String>,
}

impl Person {
    /// Makes an account with a setup code. The person is signed in afterwards, and no code from
    /// the authenticator has been used that another request could need.
    pub async fn join(test: &TestServer, name: &str, code: &str) -> Self {
        let mut browser = Browser::default();
        let body = json!({"code": code, "name": name, "password": PASSWORD});
        let started = browser
            .call(test, "POST", "/api/v1/setup/start", body)
            .await;
        assert_eq!(started.status, 200, "{started:?}");
        let started = started.json();
        let authenticator = Authenticator::from(&started);
        let body = json!({"enrolment": started["enrolment"], "totp": authenticator.code()});
        let finished = browser
            .call(test, "POST", "/api/v1/setup/finish", body)
            .await;
        assert_eq!(finished.status, 201, "{finished:?}");
        let codes = finished.json()["recovery_codes"].clone();
        let person = Self {
            name: name.to_owned(),
            browser,
            authenticator,
            recovery_codes: serde_json::from_value(codes).unwrap(),
        };
        wait_for_the_next_code(test).await;
        person
    }

    /// The first account of a new service.
    pub async fn first(test: &TestServer, name: &str) -> Self {
        Self::join(test, name, &setup_code(test)).await
    }

    /// What a confirmed route wants to see.
    pub fn confirm(&self) -> Value {
        json!({"password": PASSWORD, "totp": self.authenticator.code()})
    }

    pub fn credentials(&self) -> Value {
        json!({"name": self.name, "password": PASSWORD, "totp": self.authenticator.code()})
    }

    pub async fn call(
        &mut self,
        test: &TestServer,
        method: &str,
        path: &str,
        body: Value,
    ) -> Response {
        self.browser.call(test, method, path, body).await
    }

    pub async fn sign_in(&mut self, test: &TestServer) -> Response {
        let body = self.credentials();
        sign_in(test, &mut self.browser, body).await
    }

    /// Makes a setup code for one more person.
    pub async fn offer(&mut self, test: &TestServer) -> String {
        let body = json!({"confirm": self.confirm()});
        let offer = self.call(test, "POST", "/api/v1/accounts", body).await;
        assert_eq!(offer.status, 201, "{offer:?}");
        wait_for_the_next_code(test).await;
        offer.json()["setup_code"].as_str().unwrap().to_owned()
    }
}

pub fn setup_code(test: &TestServer) -> String {
    test.read("data/setup-code").trim().to_owned()
}

pub async fn database(test: &TestServer) -> SqliteConnection {
    let path = test.path("data/rusterisk.db");
    let options = SqliteConnectOptions::new().filename(path);
    options.connect().await.unwrap()
}

/// Changes the database, for what would take too long to wait for.
pub async fn change(test: &TestServer, sql: &str) {
    let changed = sqlx::query(sql).execute(&mut database(test).await).await;
    assert!(changed.unwrap().rows_affected() > 0, "{sql}");
}

/// Lets the current code of every authenticator be used once more, which saves half a minute.
pub async fn wait_for_the_next_code(test: &TestServer) {
    change(test, "UPDATE accounts SET totp_step = 0").await;
}

/// Ages every session as if this much time had passed.
pub async fn let_pass(test: &TestServer, seconds: u32) {
    let sql = format!(
        "UPDATE sessions SET created_at = created_at - {seconds}, \
         last_used_at = last_used_at - {seconds}"
    );
    change(test, &sql).await;
}

pub async fn sign_in(test: &TestServer, browser: &mut Browser, body: Value) -> Response {
    browser.call(test, "POST", "/api/v1/session", body).await
}
