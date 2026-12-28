//! Whether a new certificate is due, and what is done then.
//!
//! Nothing is remembered from one look to the next. Everything is read from the disk again, so a
//! program that has just started does the same as one that has run for a year, and a restart uses
//! up nothing.

use std::{fmt::Display, io, path::PathBuf, time::Duration};

use front::{CURRENT, Life, Refused, Role, check, check_current, read};
use rcgen::KeyPair;
use tokio::time::timeout;
use types::{CertificateOrders, Timestamp, limits::CERTIFICATE_STATE_BYTES};

use crate::{
    files, limits,
    order::{Authority, Failed, new_key, read_key},
};

/// How the orders go, for the server and for the next look.
pub const STATE: &str = "state.json";
/// The key of our account with the authority.
const ACCOUNT: &str = "account.pem";

pub struct Renewal<'a> {
    /// The name that the certificate is for.
    pub name: String,
    /// The folder of the front that shows it.
    pub front: PathBuf,
    /// Where the key of the account is. Nobody else can look into it.
    pub account: PathBuf,
    /// Where `state.json` is. The server reads it.
    pub state: PathBuf,
    pub authority: Authority,
    pub clock: &'a dyn Fn() -> Timestamp,
    /// The log. No secret goes there, and nothing that the authority has written.
    pub say: &'a dyn Fn(&dyn Display),
}

/// The seconds since 1970 that a front reckons with.
fn seconds(now: Timestamp) -> u64 {
    u64::try_from(now.as_second()).unwrap_or(0)
}

/// After a third of its life. Certificates get shorter from year to year, and a third stays right.
fn is_due_at(life: Life) -> u64 {
    let whole = life.ends.saturating_sub(life.begins);
    life.begins.saturating_add(whole / 3)
}

impl Renewal<'_> {
    /// Looks whether a new certificate is due, and orders it. Gives how long until the next look
    /// has something to do.
    pub async fn look(&self) -> Duration {
        let now = (self.clock)();
        let why = match self.current(now) {
            Ok(life) => {
                let left = is_due_at(life).saturating_sub(seconds(now));
                if left > 0 {
                    let left = Duration::from_secs(left);
                    return self.write_down(now).map_or(left, |soon| soon.min(left));
                }
                "a third of the life of the present one is over".to_owned()
            }
            Err(refused) => format!("{CURRENT} {refused}"),
        };

        let mut orders = self.orders();
        let wait = orders.web.wait(&self.name, now);
        if !wait.is_zero() {
            return wait;
        }
        // The try is on the disk before there is an order. Otherwise a program that fails each time
        // would use up in minutes what the authority gives out in a week.
        orders.web.begin(&self.name, now);
        if let Err(failed) = self.save(&orders) {
            (self.say)(&format_args!("makes no order, because {failed}"));
            return limits::LOOK;
        }
        let name = &self.name;
        (self.say)(&format_args!(
            "orders a certificate for {name}, because {why}"
        ));

        let ordered = timeout(self.authority.patience.order, self.order()).await;
        let after = (self.clock)();
        match ordered.unwrap_or(Err(Failed::Late)) {
            Ok(life) => {
                let ends = i64::try_from(life.ends).unwrap_or(i64::MAX);
                let ends = Timestamp::from_second(ends).unwrap_or(Timestamp::MAX);
                (self.say)(&format_args!(
                    "the new certificate for {name} is in use. It ends at {ends}"
                ));
                orders.web.has_worked(after);
                if let Err(failed) = self.save(&orders) {
                    (self.say)(&failed);
                }
            }
            Err(failed) => {
                (self.say)(&format_args!("the order has brought nothing: {failed}"));
            }
        }
        orders.web.wait(&self.name, after)
    }

    /// The certificate is good and no new one is due, so no order is failing. If the state says
    /// otherwise, the last order has worked and could not be written down then, such as on a full
    /// disk, and whoever reads the state would take it for one that has failed ever since. Gives
    /// when to look again if it cannot be written down now either.
    fn write_down(&self, now: Timestamp) -> Option<Duration> {
        // What nobody can read is put right by the next order.
        let mut orders = self.read_orders().ok()?;
        if !orders.web.is_trying(&self.name) {
            return None;
        }
        orders.web.has_worked(now);
        match self.save(&orders) {
            Ok(()) => {
                (self.say)(&"has written down that the last order has worked");
                None
            }
            Err(failed) => {
                (self.say)(&failed);
                Some(limits::LOOK)
            }
        }
    }

    fn current(&self, now: Timestamp) -> Result<Life, Refused> {
        check_current(Role::Web, &self.name, &self.front, seconds(now))
    }

    /// Orders one, and puts it into use if the front takes it.
    async fn order(&self) -> Result<Life, Failed> {
        let account = self.account()?;
        let order = self.authority.order(&self.name, &account, &self.front);
        let file = order.await?;
        let now = (self.clock)();
        let life = check(
            Role::Web,
            &self.name,
            &self.front,
            file.as_bytes(),
            seconds(now),
        );
        let life = life.map_err(Failed::Refused)?;
        files::replace(&self.front, file.as_bytes(), self.current(now).is_ok())
            .map_err(|error| Failed::Disk(CURRENT, error.kind()))?;
        Ok(life)
    }

    /// The key of the account. Without one there is a new account, which is as good as the old one.
    fn account(&self) -> Result<KeyPair, Failed> {
        match read(&self.account.join(ACCOUNT)) {
            Ok(file) => {
                if let Some(key) = read_key(&file) {
                    return Ok(key);
                }
                (self.say)(&format_args!(
                    "makes a new account, because {ACCOUNT} has no key of the right kind"
                ));
            }
            Err(Refused::Missing) => {}
            Err(refused) => {
                (self.say)(&format_args!(
                    "makes a new account, because {ACCOUNT} {refused}"
                ));
            }
        }
        let key = new_key()?;
        let file = key.serialize_pem();
        files::put(
            &self.account,
            ACCOUNT,
            file.as_bytes(),
            files::FOR_NOBODY_ELSE,
        )
        .map_err(|error| Failed::Disk(ACCOUNT, error.kind()))?;
        Ok(key)
    }

    /// How the orders went until now. If nobody can tell, they begin anew.
    fn orders(&self) -> CertificateOrders {
        self.read_orders().unwrap_or_else(|why| {
            (self.say)(&format_args!(
                "forgets how the orders went, because {STATE} {why}"
            ));
            CertificateOrders::default()
        })
    }

    /// How the orders went, as the disk has it. `Err`: why nobody can tell.
    fn read_orders(&self) -> Result<CertificateOrders, String> {
        match read(&self.state.join(STATE)) {
            Ok(file) if file.len() > CERTIFICATE_STATE_BYTES => Err("is too large".to_owned()),
            Ok(file) => serde_json::from_slice(&file)
                .map_err(|_| "is not in the form that this release knows".to_owned()),
            Err(Refused::Missing) => Ok(CertificateOrders::default()),
            Err(refused) => Err(refused.to_string()),
        }
    }

    fn save(&self, orders: &CertificateOrders) -> Result<(), Failed> {
        let json = serde_json::to_vec_pretty(orders).map_err(io::Error::from);
        let saved =
            json.and_then(|json| files::put(&self.state, STATE, &json, files::FOR_EVERYBODY));
        saved.map_err(|error| Failed::Disk(STATE, error.kind()))
    }
}

#[cfg(test)]
mod tests;
