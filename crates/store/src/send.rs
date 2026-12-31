use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde_json::Value;

use crate::{Error, Record, Store, SurfaceChange, SurfaceKey, put_record, put_surface};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingSend {
    pub marker: u32,
    pub origin: String,
    pub place: String,
    pub nonce: String,
    pub created_ms: i64,
    /// When Discord may first have received it. None while no request can have reached Discord.
    pub attempted_ms: Option<i64>,
    pub body: Option<String>,
    pub message: Option<String>,
    pub uncertain: bool,
    /// The session in whose name it is posted. None for the bot itself.
    pub speaker: Option<String>,
}

impl Store {
    /// Lists messages with session controls, newest first. Older versions sent one per page.
    ///
    /// # Errors
    /// SQLite could not read a send.
    pub fn session_panels(&self, place: &str) -> Result<Vec<PendingSend>, Error> {
        let mut query = self.connection.prepare(
            "SELECT marker, origin, place, nonce, created_ms, attempted_ms, body, message, uncertain, speaker
             FROM sends WHERE place=?1 AND message IS NOT NULL
             AND (origin GLOB 'sessions:panel:*' OR origin GLOB 'sessions:list:*')
             AND json_array_length(body, '$.components') > 1 ORDER BY marker DESC")?;
        Ok(query
            .query_map([place], read_send)?
            .collect::<Result<_, _>>()?)
    }

    /// Lists the boards that still follow the work, newest first. Such a board is a box of
    /// several texts, or several texts without one as earlier versions sent it. An ended one is
    /// a single text.
    ///
    /// # Errors
    /// SQLite could not read a send.
    pub fn boards(&self) -> Result<Vec<PendingSend>, Error> {
        let mut query = self.connection.prepare(
            "SELECT marker, origin, place, nonce, created_ms, attempted_ms, body, message, uncertain, speaker
             FROM sends WHERE origin GLOB 'board:*' AND message IS NOT NULL
             AND (json_array_length(body, '$.components[0].components') > 1
                  OR json_array_length(body, '$.components') > 1) ORDER BY marker DESC")?;
        Ok(query.query_map([], read_send)?.collect::<Result<_, _>>()?)
    }

    /// Keeps what Discord accepted, so that stale button presses can be rejected and a board is
    /// not edited without a change.
    ///
    /// # Errors
    /// A SQLite or serialization failure.
    pub fn save_panel(&self, marker: u32, body: &Value) -> Result<(), Error> {
        self.connection.execute(
            "UPDATE sends SET body=?2 WHERE marker=?1 AND message IS NOT NULL
             AND (origin GLOB 'sessions:panel:*' OR origin GLOB 'sessions:list:*' OR origin GLOB 'board:*')",
            params![marker, serde_json::to_string(body)?],
        )?;
        Ok(())
    }

    /// Discord supplies a locale on a button press but omits it on typed messages.
    ///
    /// # Errors
    /// SQLite could not read the owner's last session control.
    pub fn session_locale(&self, owner: &str) -> Result<Option<String>, Error> {
        Ok(self.connection.query_row(
            "SELECT json_extract(body,'$.session_locale') FROM records
             WHERE json_extract(body,'$.session_locale') IS NOT NULL AND json_extract(body,'$.author_id')=?1
             ORDER BY ordinal DESC LIMIT 1", [owner],|row|row.get(0)).optional()?)
    }

    /// The session that posted the message being answered, in this place only.
    ///
    /// # Errors
    /// A SQLite read failure.
    pub fn speaker_of(&self, place: &str, message: &str) -> Result<Option<String>, Error> {
        Ok(self.connection.query_row(
            "SELECT COALESCE(speaker, fallback_speaker) FROM sends WHERE place = ?1 AND message = ?2 AND (speaker IS NOT NULL OR fallback_speaker IS NOT NULL)",
            params![place, message], |row| row.get(0),
        ).optional()?)
    }

    /// Reads an existing reserved send.
    ///
    /// # Errors
    /// SQLite could not read the reservation.
    pub fn send(&self, marker: u32) -> Result<Option<PendingSend>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT marker, origin, place, nonce, created_ms, attempted_ms, body, message, uncertain, speaker
             FROM sends WHERE marker = ?1",
                [marker],
                read_send,
            )
            .optional()?)
    }

    /// Reserves a non-reused marker and saves the nonce for this origin before rendering.
    ///
    /// # Errors
    /// A SQLite failure or an exhausted marker space.
    pub fn reserve_send(
        &mut self,
        origin: &str,
        place: &str,
        nonce: &str,
        created_ms: i64,
        speaker: Option<&str>,
    ) -> Result<PendingSend, Error> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = transaction
            .query_row(
                "SELECT marker, origin, place, nonce, created_ms, attempted_ms, body, message, uncertain, speaker
             FROM sends WHERE origin = ?1",
                [origin],
                read_send,
            )
            .optional()?;
        let send = if let Some(existing) = existing {
            existing
        } else {
            transaction.query_row(
                "INSERT INTO sends (origin, place, nonce, created_ms, speaker)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 RETURNING marker, origin, place, nonce, created_ms, attempted_ms, body, message, uncertain, speaker",
                params![origin, place, nonce, created_ms, speaker],
                read_send,
            )?
        };
        transaction.commit()?;
        Ok(send)
    }

    /// Saves the exact initial body once, before the first create request.
    ///
    /// # Errors
    /// A SQLite or serialization failure.
    pub fn stage_send(
        &mut self,
        marker: u32,
        body: &Value,
        surface: Option<&SurfaceChange>,
    ) -> Result<(), Error> {
        let transaction = self.connection.transaction()?;
        let staged = transaction.execute(
            "UPDATE sends SET body = ?1 WHERE marker = ?2 AND body IS NULL",
            params![serde_json::to_string(body)?, marker],
        )?;
        if staged == 1
            && let Some(surface) = surface
        {
            put_surface(&transaction, surface)?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Records the first create request before it is made, or None once Discord turned it down.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn set_send_attempt(&self, marker: u32, attempted_ms: Option<i64>) -> Result<(), Error> {
        self.connection.execute(
            "UPDATE sends SET attempted_ms = ?1 WHERE marker = ?2 AND message IS NULL",
            params![attempted_ms, marker],
        )?;
        Ok(())
    }

    /// Leaves a message that Discord turned down under its session's name to the bot.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn drop_speaker(&self, marker: u32) -> Result<(), Error> {
        self.connection.execute(
            "UPDATE sends SET fallback_speaker = COALESCE(speaker, fallback_speaker), speaker = NULL, attempted_ms = NULL
             WHERE marker = ?1 AND message IS NULL",
            [marker],
        )?;
        Ok(())
    }

    /// Stores the Discord receipt and any surface update together.
    ///
    /// # Errors
    /// A SQLite or serialization failure.
    pub fn finish_send(
        &mut self,
        marker: u32,
        message: &str,
        surface: Option<&SurfaceChange>,
    ) -> Result<(), Error> {
        let transaction = self.connection.transaction()?;
        let updated = transaction.execute(
            "UPDATE sends SET message = ?1 WHERE marker = ?2 AND body IS NOT NULL
             AND message IS NULL AND uncertain = 0",
            params![message, marker],
        )?;
        if updated == 1
            && let Some(surface) = surface
        {
            put_surface(&transaction, surface)?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Marks an ambiguous create for reporting without another POST.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn mark_send_uncertain(&self, marker: u32) -> Result<(), Error> {
        close_send(&self.connection, marker)
    }

    /// Ends a surface that has no message, with the report to its owner and the end of its send.
    ///
    /// # Errors
    /// A SQLite or serialization failure.
    pub fn abandon_surface(
        &mut self,
        marker: u32,
        scope: &SurfaceKey,
        report: &Record,
        notice: &crate::Notice,
    ) -> Result<(), Error> {
        let transaction = self.connection.transaction()?;
        put_record(&transaction, report, true)?;
        crate::put_notice(&transaction, notice)?;
        close_send(&transaction, marker)?;
        put_surface(
            &transaction,
            &SurfaceChange {
                scope: scope.clone(),
                body: None,
            },
        )?;
        transaction.commit()?;
        Ok(())
    }
}

fn close_send(connection: &Connection, marker: u32) -> Result<(), Error> {
    connection.execute(
        "UPDATE sends SET uncertain = 1 WHERE marker = ?1 AND message IS NULL",
        [marker],
    )?;
    Ok(())
}

fn read_send(row: &Row<'_>) -> rusqlite::Result<PendingSend> {
    Ok(PendingSend {
        marker: row.get(0)?,
        origin: row.get(1)?,
        place: row.get(2)?,
        nonce: row.get(3)?,
        created_ms: row.get(4)?,
        attempted_ms: row.get(5)?,
        body: row.get(6)?,
        message: row.get(7)?,
        uncertain: row.get(8)?,
        speaker: row.get(9)?,
    })
}
