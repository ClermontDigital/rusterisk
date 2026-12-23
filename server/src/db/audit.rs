//! The record of who changed what, and from where.
//!
//! An entry is written together with the change it describes, so there is never one without the
//! other. Nothing in it is secret.

use std::{net::IpAddr, time::SystemTime};

use sqlx::SqliteConnection;

use super::{Db, DbError, unix_seconds};
use crate::types::DeviceUsername;

/// Who is asking, and from where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    pub who: Who,
    pub address: IpAddr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Who {
    Admin,
    Device(DeviceUsername),
    /// Someone with a pairing code, which may turn out not to be valid.
    PairingCode,
}

impl Who {
    fn as_str(&self) -> &str {
        match self {
            Self::Admin => "admin",
            Self::Device(username) => username.as_str(),
            Self::PairingCode => "pairing-code",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    CreateExtension,
    RenameExtension,
    DeleteExtension,
    AddDeskPhone,
    OfferPairing,
    Pair,
    /// By the admin, or by the device itself when it signs out.
    DeleteDevice,
}

impl Action {
    fn as_str(self) -> &'static str {
        match self {
            Self::CreateExtension => "create_extension",
            Self::RenameExtension => "rename_extension",
            Self::DeleteExtension => "delete_extension",
            Self::AddDeskPhone => "add_desk_phone",
            Self::OfferPairing => "offer_pairing",
            Self::Pair => "pair",
            Self::DeleteDevice => "delete_device",
        }
    }
}

/// What someone tried without a valid token or code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    AdminSignIn,
    DeviceSignIn,
    Pair,
}

impl Refusal {
    fn as_str(self) -> &'static str {
        match self {
            Self::AdminSignIn => "admin_sign_in",
            Self::DeviceSignIn => "device_sign_in",
            Self::Pair => "pair",
        }
    }
}

/// How many of the newest entries are kept. Refusals are counted apart, because anyone can cause
/// them, and they must not push out the changes.
#[derive(Debug, Clone, Copy)]
pub(super) struct Keep {
    pub changes: u32,
    pub refusals: u32,
}

impl Default for Keep {
    fn default() -> Self {
        Self {
            changes: 10_000,
            refusals: 1_000,
        }
    }
}

struct Entry<'a> {
    refused: bool,
    action: &'static str,
    who: &'a str,
    address: IpAddr,
    extension: Option<&'a str>,
    device: Option<&'a str>,
}

impl Db {
    /// Give this the transaction of the change itself. The number is as it is stored, because an
    /// invalid one must not keep a phone from being removed.
    pub(super) async fn record(
        &self,
        connection: &mut SqliteConnection,
        by: &Caller,
        action: Action,
        extension: &str,
        device: Option<&DeviceUsername>,
    ) -> Result<(), DbError> {
        let entry = Entry {
            refused: false,
            action: action.as_str(),
            who: by.who.as_str(),
            address: by.address,
            extension: Some(extension),
            device: device.map(DeviceUsername::as_str),
        };
        write(connection, &entry, self.keep.changes).await
    }

    pub async fn record_refusal(&self, refusal: Refusal, address: IpAddr) -> Result<(), DbError> {
        let entry = Entry {
            refused: true,
            action: refusal.as_str(),
            who: "unknown",
            address,
            extension: None,
            device: None,
        };
        let mut tx = self.begin().await?;
        write(&mut tx, &entry, self.keep.refusals).await?;
        tx.commit().await?;
        Ok(())
    }
}

async fn write(
    connection: &mut SqliteConnection,
    entry: &Entry<'_>,
    keep: u32,
) -> Result<(), DbError> {
    sqlx::query(
        "INSERT INTO audit (at, refused, action, who, address, extension, device) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(unix_seconds(SystemTime::now()))
    .bind(entry.refused)
    .bind(entry.action)
    .bind(entry.who)
    .bind(entry.address.to_string())
    .bind(entry.extension)
    .bind(entry.device)
    .execute(&mut *connection)
    .await?;
    // Finds nothing until there are more than `keep`.
    sqlx::query(
        "DELETE FROM audit WHERE refused = ?1 AND id <= \
         (SELECT id FROM audit WHERE refused = ?1 ORDER BY id DESC LIMIT 1 OFFSET ?2)",
    )
    .bind(entry.refused)
    .bind(keep)
    .execute(&mut *connection)
    .await?;
    Ok(())
}

#[cfg(test)]
impl Caller {
    pub fn admin() -> Self {
        Self {
            who: Who::Admin,
            address: IpAddr::from([192, 0, 2, 1]),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sqlx::Row;

    use super::{
        super::tests::{add, new_code, open, pair},
        *,
    };
    use crate::{
        db::MAX_DEVICES_PER_EXTENSION,
        types::{DisplayName, ExtensionNumber},
    };

    const MINUTE: Duration = Duration::from_secs(60);

    fn number(text: &str) -> ExtensionNumber {
        ExtensionNumber::parse(text).unwrap()
    }

    fn new_name() -> DisplayName {
        DisplayName::parse("New").unwrap()
    }

    /// The action and extension of each entry of one kind, oldest first.
    async fn entries(db: &Db, refused: bool) -> Vec<(String, Option<String>)> {
        sqlx::query("SELECT action, extension FROM audit WHERE refused = ? ORDER BY id")
            .bind(refused)
            .fetch_all(&db.pool)
            .await
            .unwrap()
            .iter()
            .map(|row| (row.get("action"), row.get("extension")))
            .collect()
    }

    #[tokio::test]
    async fn the_newest_entries_are_kept_and_refusals_do_not_push_out_changes() {
        let (_dir, mut db) = open().await;
        db.keep = Keep {
            changes: 3,
            refusals: 2,
        };
        for extension in ["101", "102", "103", "104"] {
            add(&db, extension).await.unwrap();
        }
        let address = IpAddr::from([192, 0, 2, 9]);
        for refusal in [Refusal::Pair, Refusal::AdminSignIn, Refusal::DeviceSignIn] {
            for _ in 0..5 {
                db.record_refusal(refusal, address).await.unwrap();
            }
        }
        let extensions: Vec<_> = entries(&db, false).await.into_iter().map(|e| e.1).collect();
        assert_eq!(
            extensions,
            ["102", "103", "104"].map(|e| Some(e.to_owned()))
        );
        let refusals = entries(&db, true).await;
        assert_eq!(refusals, vec![("device_sign_in".to_owned(), None); 2]);
        // And changes do not push out refusals.
        for _ in 0..5 {
            db.rename_extension(&Caller::admin(), &number("101"), &new_name())
                .await
                .unwrap();
        }
        assert_eq!(entries(&db, true).await.len(), 2);
        assert_eq!(entries(&db, false).await.len(), 3);
    }

    #[tokio::test]
    async fn a_change_that_does_not_happen_is_not_recorded() {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        for _ in 1..MAX_DEVICES_PER_EXTENSION {
            let code = new_code(&db, "101", MINUTE).await;
            pair(&db, &code).await.unwrap();
        }
        let code = new_code(&db, "101", MINUTE).await;
        let before = entries(&db, false).await;
        let by = Caller::admin();
        let nobody = DeviceUsername::generate();
        assert!(pair(&db, &code).await.is_err());
        assert!(add(&db, "101").await.is_err());
        assert!(db.delete_extension(&by, &number("102")).await.is_err());
        assert!(db.delete_device(&by, &nobody).await.is_err());
        assert_eq!(entries(&db, false).await, before);
    }

    /// No change without an entry either.
    #[tokio::test]
    async fn a_change_that_cannot_be_recorded_does_not_happen() {
        let (_dir, db) = open().await;
        let desk = add(&db, "101").await.unwrap();
        let code = new_code(&db, "101", MINUTE).await;
        let before = db.extensions().await.unwrap().extensions;
        sqlx::query("DROP TABLE audit")
            .execute(&db.pool)
            .await
            .unwrap();
        let by = Caller::admin();
        assert!(add(&db, "102").await.is_err());
        assert!(pair(&db, &code).await.is_err());
        assert!(db.delete_device(&by, &desk).await.is_err());
        assert!(db.delete_extension(&by, &number("101")).await.is_err());
        let renamed = db.rename_extension(&by, &number("101"), &new_name()).await;
        assert!(renamed.is_err());
        assert_eq!(db.extensions().await.unwrap().extensions, before);
    }
}
