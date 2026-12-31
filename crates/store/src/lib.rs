//! SQLite state for committed Discord events and effects that survive process exit.

mod interaction;
mod relay;
mod rooms;
mod send;
pub use relay::{
    IncomingPosition, IncomingState, MailCopy, Projection, RelayIdentity, RelayMail, ReplyState,
};

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use interaction::{CallbackEffect, CallbackState, SurfaceChange};
pub use rooms::Room;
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

/// A text meolli itself has for the people in a place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// Posting the same origin twice shows it once.
    pub origin: String,
    pub place: String,
    pub text: String,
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
    /// A message whose place has yet to be checked. Its cursor follows the check.
    pub arrival: Option<&'a Record>,
    pub record: Option<&'a Record>,
    /// Public notice saved atomically with a private report.
    pub notice: Option<&'a Notice>,
    pub cursor: Option<(&'a str, &'a str)>,
    /// The state of a surface that changes with the record.
    pub surface: Option<&'a SurfaceChange>,
}

impl Store {
    /// Opens the store, initializing a new database.
    ///
    /// # Errors
    /// An inaccessible file, incompatible schema or SQLite setup failure.
    pub fn open(path: &Path) -> Result<Self, Error> {
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(2))?;
        // Taking the write lock first lets a second connection wait. A transaction that reads
        // first fails at its first write when another connection wrote in between.
        connection.set_transaction_behavior(TransactionBehavior::Immediate);
        connection.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;")?;
        let transaction = connection.transaction()?;
        let version: u32 =
            transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version > 8 {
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
        }
        if version < 4 {
            transaction.execute_batch(include_str!("arrival-schema.sql"))?;
        }
        if version < 5 {
            transaction.execute_batch("ALTER TABLE relay_outgoing DROP COLUMN fallback")?;
        }
        if version < 6 {
            transaction.execute_batch(include_str!("room-schema.sql"))?;
        }
        if version < 7 {
            transaction.execute_batch(include_str!("speaker-schema.sql"))?;
        }
        if version < 8 {
            transaction.execute_batch(include_str!("membership-schema.sql"))?;
            transaction.pragma_update(None, "user_version", 8)?;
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
    /// Returns false when a live message still waits for its place to be read.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn finish_history(&mut self, session: &str) -> Result<bool, Error> {
        let changed = self.connection.execute(
            "UPDATE gateway SET needs_history = 0
             WHERE session = ?1 AND NOT EXISTS (SELECT 1 FROM buffered_messages)",
            [session],
        )?;
        Ok(changed != 0)
    }

    /// Queues the live messages held back while a place's older history was read.
    ///
    /// # Errors
    /// A SQLite or stored JSON decoding failure.
    pub fn finish_place_history(&mut self, place: &str) -> Result<(), Error> {
        let transaction = self.connection.transaction()?;
        release_buffer(&transaction, place)?;
        transaction.commit()?;
        Ok(())
    }

    /// Stores a live message durably while older history for its place is being recovered.
    ///
    /// # Errors
    /// A serialization or SQLite failure aborts the transaction.
    pub fn buffer_message(
        &mut self,
        record: &Record,
        checkpoint: &Checkpoint,
    ) -> Result<(), Error> {
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "INSERT INTO buffered_messages (message, place, record) VALUES (?1, ?2, ?3)
             ON CONFLICT (message) DO NOTHING",
            params![record.origin, record.place, serde_json::to_string(record)?],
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
        if let Some(record) = commit.arrival {
            put_record(&transaction, record, false)?;
        }
        if let Some(record) = commit.record {
            put_record(&transaction, record, true)?;
        }
        if let Some(notice) = commit.notice {
            put_notice(&transaction, notice)?;
        }
        if let Some(surface) = commit.surface {
            put_surface(&transaction, surface)?;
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

    /// Reads places known from committed messages or from live ones waiting for older history.
    ///
    /// # Errors
    /// A SQLite read failure.
    pub fn places(&self) -> Result<Vec<String>, Error> {
        let mut statement = self.connection.prepare(
            "SELECT place FROM cursors UNION SELECT place FROM buffered_messages ORDER BY place",
        )?;
        Ok(statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    }

    /// Returns the message ID from which a home channel or a guild is served, set on the first
    /// call.
    ///
    /// # Errors
    /// A SQLite read or write failure.
    pub fn floor(&self, home: &str, first: &str) -> Result<String, Error> {
        self.connection.execute(
            "INSERT INTO floors (home, message) VALUES (?1, ?2) ON CONFLICT (home) DO NOTHING",
            [home, first],
        )?;
        Ok(self.connection.query_row(
            "SELECT message FROM floors WHERE home = ?1",
            [home],
            |row| row.get(0),
        )?)
    }

    /// Forgets from which message a guild is served, so that a later call sets it anew.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn close_floor(&self, home: &str) -> Result<(), Error> {
        self.connection
            .execute("DELETE FROM floors WHERE home = ?1", [home])?;
        Ok(())
    }

    /// Stops reading history for a place that no longer exists.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn forget_place(&self, place: &str) -> Result<(), Error> {
        self.connection
            .execute("DELETE FROM cursors WHERE place = ?1", [place])?;
        Ok(())
    }

    /// Reads messages waiting for their place to be checked, oldest first.
    ///
    /// # Errors
    /// A SQLite or JSON decoding failure.
    pub fn arrivals(&self, skip: &[String], limit: u32) -> Result<Vec<Record>, Error> {
        self.select_records(
            "SELECT origin, place, body FROM records
             WHERE verified = 0 AND place NOT IN (SELECT value FROM json_each(?1))
             ORDER BY ordinal LIMIT ?2",
            skip,
            limit,
        )
    }

    /// Accepts a message from a checked place and moves the place's cursor past it.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn accept_arrival(&mut self, record: &Record) -> Result<(), Error> {
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "UPDATE records SET verified = 1 WHERE origin = ?1",
            [&record.origin],
        )?;
        put_cursor(&transaction, &record.place, &record.origin)?;
        transaction.commit()?;
        Ok(())
    }

    /// Removes a message, with its content, from a place that is not served.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn refuse_arrival(&self, origin: &str) -> Result<(), Error> {
        self.connection.execute(
            "DELETE FROM records WHERE origin = ?1 AND verified = 0",
            [origin],
        )?;
        Ok(())
    }

    /// Reads undelivered records without wire mail in their original insertion order.
    ///
    /// Records in the skipped places, and those behind an unchecked message of the same
    /// place, wait without using up the limit.
    ///
    /// # Errors
    /// A SQLite or JSON decoding failure.
    pub fn records(&self, skip: &[String], limit: u32) -> Result<Vec<Record>, Error> {
        self.select_records(
            "SELECT origin, place, body FROM records r
             WHERE delivered = 0 AND verified = 1
               AND place NOT IN (SELECT value FROM json_each(?1))
               AND NOT EXISTS (SELECT 1 FROM relay_outgoing o WHERE o.origin = r.origin)
               AND NOT EXISTS (SELECT 1 FROM records u WHERE u.verified = 0
                               AND u.place = r.place AND u.ordinal < r.ordinal)
             ORDER BY ordinal LIMIT ?2",
            skip,
            limit,
        )
    }

    fn select_records(
        &self,
        query: &str,
        skip: &[String],
        limit: u32,
    ) -> Result<Vec<Record>, Error> {
        let mut statement = self.connection.prepare(query)?;
        let rows = statement.query_map(params![serde_json::to_string(skip)?, limit], |row| {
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

    /// Queues a text for the people in a place.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn post_notice(&self, notice: &Notice) -> Result<(), Error> {
        put_notice(&self.connection, notice)
    }

    /// Reads the notices that have yet to be posted.
    ///
    /// # Errors
    /// A SQLite read failure.
    pub fn notices(&self, skip: &[String], limit: u32) -> Result<Vec<Notice>, Error> {
        let mut statement = self.connection.prepare(
            "SELECT origin, place, text FROM notices
             WHERE posted = 0 AND place NOT IN (SELECT value FROM json_each(?1))
             ORDER BY rowid LIMIT ?2",
        )?;
        Ok(statement
            .query_map(params![serde_json::to_string(skip)?, limit], |row| {
                Ok(Notice {
                    origin: row.get(0)?,
                    place: row.get(1)?,
                    text: row.get(2)?,
                })
            })?
            .collect::<Result<_, _>>()?)
    }

    /// Closes a notice that was posted or cannot be.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn finish_notice(&self, origin: &str) -> Result<(), Error> {
        self.connection
            .execute("UPDATE notices SET posted = 1 WHERE origin = ?1", [origin])?;
        Ok(())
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

fn release_buffer(transaction: &Transaction<'_>, place: &str) -> Result<(), Error> {
    let records = {
        let mut statement = transaction.prepare(
            "SELECT record FROM buffered_messages
             WHERE record IS NOT NULL AND place = ?1
             ORDER BY length(message), message",
        )?;
        statement
            .query_map([place], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?
    };
    for record in records {
        put_record(transaction, &serde_json::from_str(&record)?, false)?;
    }
    transaction.execute("DELETE FROM buffered_messages WHERE place = ?1", [place])?;
    Ok(())
}

fn put_record(transaction: &Transaction<'_>, record: &Record, verified: bool) -> Result<(), Error> {
    transaction.execute(
        "INSERT INTO records (origin, place, body, verified) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (origin) DO NOTHING",
        params![
            record.origin,
            record.place,
            serde_json::to_string(&record.body)?,
            verified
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

fn put_notice(connection: &Connection, notice: &Notice) -> Result<(), Error> {
    connection.execute(
        "INSERT INTO notices (origin, place, text) VALUES (?1, ?2, ?3)
         ON CONFLICT (origin) DO NOTHING",
        [&notice.origin, &notice.place, &notice.text],
    )?;
    Ok(())
}
