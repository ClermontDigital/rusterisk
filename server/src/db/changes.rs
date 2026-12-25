//! Changes that need a confirmation. Each can be tried without one, and leaves nothing then.

use ::types::OfficeId;
use serde_json::{Value, json};
use sqlx::SqliteConnection;

use super::{
    Action, Caller, Db, DbError, Office, Proof, found, mail::insert_line_notice, offices::office,
};
use crate::{mail::Caretaker, types::AreaCode};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    AreaCode {
        office: OfficeId,
        to: Option<AreaCode>,
    },
}

/// What one has done, for the audit record and for the mail about it.
#[derive(Debug)]
pub struct Changed {
    pub(super) action: Action,
    pub office: Office,
    /// Only what is different now.
    pub fields: Vec<Field>,
}

#[derive(Debug)]
pub struct Field {
    pub what: What,
    pub from: Option<String>,
    pub to: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    AreaCode,
}

impl What {
    fn as_str(self) -> &'static str {
        match self {
            Self::AreaCode => "area_code",
        }
    }

    /// At the beginning of a line.
    pub fn in_words(self) -> &'static str {
        match self {
            Self::AreaCode => "Area code",
        }
    }
}

impl Changed {
    fn note(&mut self, what: What, from: Option<&str>, to: Option<&str>) {
        if from != to {
            self.fields.push(Field {
                what,
                from: from.map(Into::into),
                to: to.map(Into::into),
            });
        }
    }

    pub(super) fn to_json(&self) -> String {
        let fields = self.fields.iter();
        let fields = fields.map(
            |Field { what, from, to }| json!({ "what": what.as_str(), "from": from, "to": to }),
        );
        Value::Array(fields.collect()).to_string()
    }
}

/// How saving one has ended.
#[derive(Debug)]
pub enum Saved {
    Done,
    /// The proof was used by somebody else meanwhile, or is none any more.
    NotConfirmed,
    /// The proof was right, but the change cannot be made any more. Nothing has happened, and the
    /// proof can be used again.
    Refused(DbError),
}

impl DbError {
    /// Whether the change itself is what is wrong.
    fn is_about_the_change(&self) -> bool {
        match self {
            Self::NotFound
            | Self::AlreadyExists
            | Self::Taken(_)
            | Self::NoSuchMember(_)
            | Self::NoSuchTarget
            | Self::InUse(_)
            | Self::TooManyDevices
            | Self::LastAccount
            | Self::BreaksRule(_) => true,
            Self::NotLetIn
            | Self::InvalidLink
            | Self::LinkExpired
            | Self::Create(_)
            | Self::Migrate(_)
            | Self::FromNewerRelease
            | Self::BrokenReferences(_)
            | Self::Held
            | Self::Sql(_)
            | Self::Corrupt(_)
            | Self::LastRevision => false,
        }
    }
}

impl Change {
    async fn make(&self, connection: &mut SqliteConnection) -> Result<Changed, DbError> {
        match self {
            Self::AreaCode { office: id, to } => {
                let before = office(connection, *id).await?;
                let to = to.map(AreaCode::as_str);
                let result = sqlx::query("UPDATE offices SET area_code = ? WHERE id = ?")
                    .bind(to)
                    .bind(id.0)
                    .execute(connection)
                    .await?;
                found(result.rows_affected())?;
                let from = before.area_code.map(AreaCode::as_str);
                let mut changed = Changed {
                    action: Action::ChangeOffice,
                    office: before,
                    fields: Vec::new(),
                };
                changed.note(What::AreaCode, from, to);
                Ok(changed)
            }
        }
    }
}

impl Db {
    /// Makes this change, looks what is wrong with it, and takes it back.
    pub async fn try_out(&self, by: &Caller, change: &Change) -> Result<(), DbError> {
        let mut site = self.begin_site_change(by).await?;
        change.make(&mut site.tx).await?;
        site.check().await?;
        site.tx.rollback().await?;
        Ok(())
    }

    /// Uses the proof up and makes this change, or does neither. The proof comes first, so that a
    /// change that is refused says nothing about one that is not right.
    pub async fn save(
        &self,
        by: &Caller,
        change: &Change,
        proof: &Proof,
        caretaker: Option<&Caretaker>,
    ) -> Result<Saved, DbError> {
        let Some(session) = &by.session else {
            return Ok(Saved::NotConfirmed);
        };
        let mut site = match self.begin_site_change(by).await {
            Err(DbError::NotLetIn) => return Ok(Saved::NotConfirmed),
            begun => begun?,
        };
        if !self.confirm_in(&mut site.tx, by, proof, session).await? {
            return Ok(Saved::NotConfirmed);
        }
        let saved = async {
            let changed = change.make(&mut site.tx).await?;
            if !changed.fields.is_empty() {
                self.record_changed(&mut site.tx, by, &changed).await?;
                if let Some(caretaker) = caretaker {
                    let letter = caretaker.changed(&proof.name, by.address, &changed);
                    insert_line_notice(&mut site.tx, &caretaker.address, &letter).await?;
                }
            }
            site.commit().await
        };
        match saved.await {
            Ok(()) => Ok(Saved::Done),
            Err(error) if error.is_about_the_change() => Ok(Saved::Refused(error)),
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests;
