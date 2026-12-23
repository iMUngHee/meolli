use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    Checkpoint, Error, Record, Store, SurfaceKey, put_checkpoint, put_record, put_surface,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SurfaceChange {
    pub scope: SurfaceKey,
    pub body: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CallbackEffect {
    pub surface: Option<SurfaceChange>,
    pub record: Option<Record>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallbackState {
    Pending,
    Sending,
    Released,
    Discarded,
}

impl Store {
    /// Records an interaction before a callback can take effect. The secret stays in memory.
    ///
    /// # Errors
    /// A SQLite or serialization failure.
    pub fn stage_callback(
        &mut self,
        id: &str,
        deadline_ms: i64,
        effect: &CallbackEffect,
        checkpoint: Option<&Checkpoint>,
    ) -> Result<bool, Error> {
        let transaction = self.connection.transaction()?;
        let inserted = transaction.execute(
            "INSERT INTO interactions (id, deadline, effect) VALUES (?1, ?2, ?3)
             ON CONFLICT (id) DO NOTHING",
            params![id, deadline_ms, serde_json::to_string(effect)?],
        )?;
        if let Some(checkpoint) = checkpoint {
            put_checkpoint(&transaction, checkpoint)?;
        }
        transaction.commit()?;
        Ok(inserted == 1)
    }

    /// Returns an interaction's current durable state.
    ///
    /// # Errors
    /// A SQLite read failure or invalid stored state.
    pub fn callback_state(&self, id: &str) -> Result<Option<CallbackState>, Error> {
        self.connection
            .query_row(
                "SELECT state FROM interactions WHERE id = ?1",
                [id],
                |row| row.get::<_, u32>(0),
            )
            .optional()?
            .map(|n| match n {
                0 => Ok(CallbackState::Pending),
                1 => Ok(CallbackState::Sending),
                2 => Ok(CallbackState::Released),
                3 => Ok(CallbackState::Discarded),
                _ => Err(Error::InteractionState(n)),
            })
            .transpose()
    }

    /// Claims an unexpired pending callback immediately before the HTTP request.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn begin_callback(&self, id: &str, now_ms: i64) -> Result<bool, Error> {
        Ok(self.connection.execute(
            "UPDATE interactions SET state = 1 WHERE id = ?1 AND state = 0 AND deadline > ?2",
            params![id, now_ms],
        )? == 1)
    }

    /// Discards a confirmed never-accepted or expired callback.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn discard_callback(&self, id: &str) -> Result<(), Error> {
        self.connection.execute(
            "UPDATE interactions SET state = 3 WHERE id = ?1 AND state IN (0, 1)",
            [id],
        )?;
        Ok(())
    }

    /// Applies a sent callback's surface state and action atomically, once.
    ///
    /// # Errors
    /// A SQLite or stored JSON decoding failure.
    pub fn release_callback(&mut self, id: &str) -> Result<bool, Error> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let released = release(&transaction, id)?;
        transaction.commit()?;
        Ok(released)
    }

    /// Releases interrupted sends and discards pending entries whose deadline passed.
    ///
    /// # Errors
    /// A SQLite or stored JSON decoding failure.
    pub fn recover_callbacks(&mut self, now_ms: i64) -> Result<(), Error> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let outstanding = {
            let mut statement = transaction
                .prepare("SELECT id FROM interactions WHERE state = 1 ORDER BY length(id), id")?;
            statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        for id in outstanding {
            release(&transaction, &id)?;
        }
        transaction.execute(
            "UPDATE interactions SET state = 3 WHERE state = 0 AND deadline <= ?1",
            [now_ms],
        )?;
        transaction.commit()?;
        Ok(())
    }
}

fn release(transaction: &Transaction<'_>, id: &str) -> Result<bool, Error> {
    let effect = transaction
        .query_row(
            "SELECT effect FROM interactions WHERE id = ?1 AND state = 1",
            [id],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    let Some(effect) = effect else {
        return Ok(false);
    };
    let effect: CallbackEffect = serde_json::from_str(&effect)?;
    if let Some(surface) = effect.surface {
        put_surface(transaction, &surface)?;
    }
    if let Some(record) = effect.record {
        put_record(transaction, &record, true)?;
    }
    transaction.execute("UPDATE interactions SET state = 2 WHERE id = ?1", [id])?;
    Ok(true)
}
