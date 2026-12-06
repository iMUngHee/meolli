//! SQLite state for committed Discord events and effects that survive process exit.

mod interaction;
mod relay;
mod send;
pub use relay::{
    IncomingPosition, IncomingState, Projection, RelayIdentity, RelayMail, ReplyState,
};

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use interaction::{CallbackEffect, CallbackState, SurfaceChange};
pub use send::PendingSend;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Sql(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("unsupported database schema version {0}")]
    Schema(u32),
    #[error("invalid persisted interaction state {0}")]
    InteractionState(u32),
}

#[derive(Debug)]
pub struct Store {
    connection: Connection,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    pub session: String,
    pub resume_url: String,
    pub bot: String,
    pub sequence: i64,
    pub needs_history: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub origin: String,
    pub place: String,
    pub body: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SurfaceKey {
    pub owner: String,
    pub place: String,
    pub name: String,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct DispatchCommit<'a> {
    pub checkpoint: Option<&'a Checkpoint>,
    pub record: Option<&'a Record>,
    pub cursor: Option<(&'a str, &'a str)>,
}

impl Store {
    /// Opens the store, initializing a new database.
    ///
    /// # Errors
    /// An inaccessible file, incompatible schema or SQLite setup failure.
    pub fn open(path: &Path) -> Result<Self, Error> {
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(2))?;
        connection.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;")?;
        let transaction = connection.transaction()?;
        let version: u32 =
            transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version > 3 {
            return Err(Error::Schema(version));
        }
        if version == 0 {
            transaction.execute_batch(include_str!("schema.sql"))?;
        }
        if version < 2 {
            transaction.execute_batch(include_str!("relay-schema.sql"))?;
        }
        if version < 3 {
            transaction.execute_batch(include_str!("reply-schema.sql"))?;
            transaction.pragma_update(None, "user_version", 3)?;
        }
        transaction.commit()?;
        Ok(Self { connection })
    }

    /// Loads the durable Gateway checkpoint, if present.
    ///
    /// # Errors
    /// A SQLite or stored-row decoding failure.
    pub fn checkpoint(&self) -> Result<Option<Checkpoint>, Error> {
        Ok(self.connection.query_row(
            "SELECT session, resume_url, bot, sequence, needs_history FROM gateway WHERE singleton = 1",
            [],
            |row| Ok(Checkpoint {
                session: row.get(0)?,
                resume_url: row.get(1)?,
                bot: row.get(2)?,
                sequence: row.get(3)?,
                needs_history: row.get(4)?,
            }),
        ).optional()?)
    }

    /// Clears a rejected session when it is still the current one.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn invalidate(&self, session: &str) -> Result<(), Error> {
        self.connection
            .execute("DELETE FROM gateway WHERE session = ?1", [session])?;
        Ok(())
    }

    /// Closes the history obligation for the current session.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn finish_history(&mut self, session: &str) -> Result<(), Error> {
        let transaction = self.connection.transaction()?;
        let changed = transaction.execute(
            "UPDATE gateway SET needs_history = 0 WHERE session = ?1",
            [session],
        )?;
        if changed != 0 {
            let messages = {
                let mut statement = transaction.prepare(
                    "SELECT place, message, record FROM buffered_messages
                     ORDER BY place, length(message), message",
                )?;
                statement
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, Option<String>>(2)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?
            };
            for (place, id, record) in messages {
                if let Some(record) = record {
                    put_record(&transaction, &serde_json::from_str(&record)?)?;
                }
                put_cursor(&transaction, &place, &id)?;
            }
            transaction.execute("DELETE FROM buffered_messages", [])?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Stores a live message durably while older history for its place is being recovered.
    ///
    /// # Errors
    /// A serialization or SQLite failure aborts the transaction.
    pub fn buffer_message(
        &mut self,
        place: &str,
        id: &str,
        record: Option<&Record>,
        checkpoint: &Checkpoint,
    ) -> Result<(), Error> {
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "INSERT INTO buffered_messages (message, place, record) VALUES (?1, ?2, ?3)
             ON CONFLICT (message) DO NOTHING",
            params![id, place, record.map(serde_json::to_string).transpose()?],
        )?;
        put_checkpoint(&transaction, checkpoint)?;
        transaction.commit()?;
        Ok(())
    }

    /// Saves the dispatch's evidence, place cursor and contiguous sequence together.
    ///
    /// # Errors
    /// A serialization or SQLite failure aborts the transaction.
    pub fn commit_dispatch(&mut self, commit: DispatchCommit<'_>) -> Result<(), Error> {
        let transaction = self.connection.transaction()?;
        if let Some(record) = commit.record {
            put_record(&transaction, record)?;
        }
        if let Some((place, message)) = commit.cursor {
            put_cursor(&transaction, place, message)?;
        }
        if let Some(checkpoint) = commit.checkpoint {
            put_checkpoint(&transaction, checkpoint)?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Reads a place's high-water mark.
    ///
    /// # Errors
    /// A SQLite read failure.
    pub fn cursor(&self, place: &str) -> Result<Option<String>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT message FROM cursors WHERE place = ?1",
                [place],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Reads places known from committed messages.
    ///
    /// # Errors
    /// A SQLite read failure.
    pub fn places(&self) -> Result<Vec<String>, Error> {
        let mut statement = self
            .connection
            .prepare("SELECT place FROM cursors ORDER BY place")?;
        Ok(statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    }

    /// Reads undelivered records in their original insertion order.
    ///
    /// # Errors
    /// A SQLite or JSON decoding failure.
    pub fn records(&self, limit: u32) -> Result<Vec<Record>, Error> {
        let mut statement = self.connection.prepare(
            "SELECT origin, place, body FROM records WHERE delivered = 0 ORDER BY ordinal LIMIT ?1",
        )?;
        let rows = statement.query_map([limit], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        rows.map(|row| {
            let (origin, place, body) = row?;
            Ok(Record {
                origin,
                place,
                body: serde_json::from_str(&body)?,
            })
        })
        .collect()
    }

    /// Acknowledges delivery while retaining the origin for replay deduplication.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn acknowledge(&self, origin: &str) -> Result<(), Error> {
        self.connection.execute(
            "UPDATE records SET delivered = 1 WHERE origin = ?1",
            [origin],
        )?;
        Ok(())
    }

    /// Loads persisted surfaces in stable order for restart rehydration.
    ///
    /// # Errors
    /// A SQLite or JSON decoding failure.
    pub fn surfaces(&self) -> Result<Vec<(SurfaceKey, Value)>, Error> {
        let mut statement = self
            .connection
            .prepare("SELECT owner, place, name, body FROM surfaces ORDER BY owner, place, name")?;
        let rows = statement.query_map([], |row| {
            Ok((
                SurfaceKey {
                    owner: row.get(0)?,
                    place: row.get(1)?,
                    name: row.get(2)?,
                },
                row.get::<_, String>(3)?,
            ))
        })?;
        rows.map(|row| {
            let (scope, body) = row?;
            Ok((scope, serde_json::from_str(&body)?))
        })
        .collect()
    }

    /// Stores or removes the requested surface.
    ///
    /// # Errors
    /// A SQLite or JSON serialization failure.
    pub fn save_surface(&mut self, change: &SurfaceChange) -> Result<(), Error> {
        let transaction = self.connection.transaction()?;
        put_surface(&transaction, change)?;
        transaction.commit()?;
        Ok(())
    }
}

fn put_checkpoint(transaction: &Transaction<'_>, checkpoint: &Checkpoint) -> Result<(), Error> {
    transaction.execute(
        "INSERT INTO gateway (singleton, session, resume_url, bot, sequence, needs_history)
         VALUES (1, ?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (singleton) DO UPDATE SET session = excluded.session,
           resume_url = excluded.resume_url, bot = excluded.bot, sequence = excluded.sequence,
           needs_history = CASE WHEN excluded.session = gateway.session THEN gateway.needs_history
                                ELSE excluded.needs_history END
         WHERE excluded.session <> gateway.session OR excluded.sequence >= gateway.sequence",
        params![
            checkpoint.session,
            checkpoint.resume_url,
            checkpoint.bot,
            checkpoint.sequence,
            checkpoint.needs_history
        ],
    )?;
    Ok(())
}

fn put_record(transaction: &Transaction<'_>, record: &Record) -> Result<(), Error> {
    transaction.execute(
        "INSERT INTO records (origin, place, body) VALUES (?1, ?2, ?3)
         ON CONFLICT (origin) DO NOTHING",
        params![
            record.origin,
            record.place,
            serde_json::to_string(&record.body)?
        ],
    )?;
    Ok(())
}

fn put_cursor(transaction: &Transaction<'_>, place: &str, message: &str) -> Result<(), Error> {
    transaction.execute(
        "INSERT INTO cursors (place, message) VALUES (?1, ?2)
         ON CONFLICT (place) DO UPDATE SET message = excluded.message
         WHERE (length(excluded.message), excluded.message) >
               (length(cursors.message), cursors.message)",
        params![place, message],
    )?;
    Ok(())
}

fn put_surface(transaction: &Transaction<'_>, change: &SurfaceChange) -> Result<(), Error> {
    let scope = &change.scope;
    if let Some(body) = &change.body {
        transaction.execute(
            "INSERT INTO surfaces (owner, place, name, body) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (owner, place, name) DO UPDATE SET body = excluded.body",
            params![
                scope.owner,
                scope.place,
                scope.name,
                serde_json::to_string(body)?
            ],
        )?;
    } else {
        transaction.execute(
            "DELETE FROM surfaces WHERE owner = ?1 AND place = ?2 AND name = ?3",
            params![scope.owner, scope.place, scope.name],
        )?;
    }
    Ok(())
}
