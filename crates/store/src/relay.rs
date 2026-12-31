//! Durable pager sequence allocation, origin deduplication and acknowledgements.

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};

use crate::{Error, Notice, Record, Store, SurfaceChange, put_notice, put_surface};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayIdentity {
    pub local_store: String,
    pub pager_store: String,
    pub link: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomingPosition {
    pub link: String,
    pub sequence: i64,
    pub source_store: String,
    pub origin: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum IncomingState {
    Pending,
    Finished(String),
    Gap,
    Conflict,
}

#[derive(Debug)]
pub struct Projection {
    pub surface: SurfaceChange,
    pub send: Option<(u32, Value)>,
}

#[derive(Debug)]
pub struct RelayMail<'a> {
    pub origin: &'a str,
    pub from: &'a str,
    pub to: &'a str,
    pub label: &'a str,
    pub body: &'a str,
    /// Tells the place that `to` receives its conversation from here on.
    pub handover: Option<&'a Notice>,
}

/// What a session besides the first gets of a message.
#[derive(Debug)]
pub struct MailCopy<'a> {
    pub to: &'a str,
    pub body: &'a str,
    /// The person wrote to everyone in the conversation and did not name this session.
    pub to_all: bool,
}

#[derive(Debug)]
pub struct ReplyState {
    pub origin: String,
    pub place: String,
    pub address: String,
    pub desired: String,
    pub shown: Option<String>,
    pub reason: Option<String>,
}

impl Store {
    /// Reads the pair identity saved for this Discord runtime.
    ///
    /// # Errors
    /// A SQLite read failure.
    pub fn relay_identity(&self) -> Result<Option<RelayIdentity>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT local_store, pager_store, link FROM relay_peer WHERE singleton = 1",
                [],
                |row| {
                    Ok(RelayIdentity {
                        local_store: row.get(0)?,
                        pager_store: row.get(1)?,
                        link: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    /// Saves the first supplied identity. An existing pair is kept verbatim.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn install_relay(&self, identity: &RelayIdentity) -> Result<(), Error> {
        self.connection.execute(
            "INSERT INTO relay_peer (singleton, local_store, pager_store, link) VALUES (1, ?1, ?2, ?3)
             ON CONFLICT (singleton) DO NOTHING",
            params![identity.local_store, identity.pager_store, identity.link],
        )?;
        Ok(())
    }

    /// Allocates one outgoing sequence and exact serialized record for a durable source origin.
    ///
    /// # Errors
    /// A SQLite or serialization failure.
    pub fn stage_relay_mail(
        &mut self,
        identity: &RelayIdentity,
        mail: &RelayMail<'_>,
    ) -> Result<bool, Error> {
        self.stage_conversation(identity, mail, &[])
    }

    /// Gives each recipient a durable sequence in one transaction. Only the first
    /// packet uses the source's origin, so it alone drives the reply reaction. The origin of a
    /// copy says whether its session was meant itself or only heard a message to everyone.
    ///
    /// # Errors
    /// A SQLite or serialization failure.
    pub fn stage_conversation(
        &mut self,
        identity: &RelayIdentity,
        mail: &RelayMail<'_>,
        copies: &[MailCopy<'_>],
    ) -> Result<bool, Error> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists = transaction.query_row(
            "SELECT EXISTS (SELECT 1 FROM relay_outgoing WHERE origin = ?1)",
            [mail.origin],
            |row| row.get::<_, bool>(0),
        )?;
        if exists {
            return Ok(false);
        }
        let copies = copies.iter().enumerate().map(|(index, copy)| {
            let kind = if copy.to_all { "all" } else { "copy" };
            let origin = format!("{kind}:{}:{}", index + 1, mail.origin);
            (origin, copy.to, copy.body)
        });
        let first = (mail.origin.to_owned(), mail.to, mail.body);
        for (origin, to, body) in std::iter::once(first).chain(copies) {
            let sequence = next_sequence(&transaction)?;
            let packet = json!({
                "v":1, "kind":"msg",
                "link":{"store":identity.local_store,"id":identity.link,"seq":sequence},
                "origin":{"store":identity.local_store,"id":sequence},
                "dst_store":identity.pager_store,"from":mail.from,"to":to,
                "label":mail.label,"body":body,"hop":0,
            });
            transaction.execute(
                "INSERT INTO relay_outgoing (origin, sequence, packet) VALUES (?1, ?2, ?3)",
                params![origin, sequence, serde_json::to_string(&packet)?],
            )?;
        }
        if let Some(notice) = mail.handover {
            put_notice(&transaction, notice)?;
            put_binding(&transaction, &notice.place, mail.to)?;
        }
        transaction.commit()?;
        Ok(true)
    }

    /// Settles a record that no session can receive, and tells the people in the place why.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn refuse_record(&mut self, origin: &str, notice: &Notice) -> Result<(), Error> {
        let transaction = self.connection.transaction()?;
        put_notice(&transaction, notice)?;
        transaction.execute(
            "UPDATE records SET delivered = 1 WHERE origin = ?1",
            [origin],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// The alias that a person's words went to last.
    ///
    /// # Errors
    /// A SQLite read failure.
    pub fn last_receiver(&self) -> Result<Option<String>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT json_extract(o.packet, '$.to') FROM relay_outgoing o
                 JOIN records r ON r.origin = o.origin
                 WHERE json_type(r.body, '$.text') = 'text' AND o.terminal IS NOT 'rejected'
                 ORDER BY o.sequence DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The address of the conversation where a person last wrote to a session.
    ///
    /// # Errors
    /// A SQLite read failure.
    pub fn last_conversation(&self, person: &str) -> Result<Option<String>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT json_extract(o.packet, '$.from') FROM relay_outgoing o
                 JOIN records r ON r.origin = o.origin
                 WHERE json_type(r.body, '$.text') = 'text' AND json_extract(r.body, '$.author_id') = ?1
                 ORDER BY o.sequence DESC LIMIT 1",
                [person],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The alias that a person's words went to last in one conversation.
    ///
    /// # Errors
    /// A SQLite read failure.
    pub fn last_receiver_in(&self, address: &str) -> Result<Option<String>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT json_extract(o.packet, '$.to') FROM relay_outgoing o
                 JOIN records r ON r.origin = o.origin
                 WHERE json_extract(o.packet, '$.from') = ?1 AND json_type(r.body, '$.text') = 'text'
                 ORDER BY o.sequence DESC LIMIT 1",
                [address],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The sessions that wrote in a conversation or whom a person wrote to there, the latest
    /// first. Some of them may have ended.
    ///
    /// # Errors
    /// A SQLite read failure.
    pub fn participants(&self, place: &str) -> Result<Vec<String>, Error> {
        let mut statement = self.connection.prepare(
            "SELECT name FROM (
                 SELECT coalesce(speaker, fallback_speaker) AS name, CAST(message AS INTEGER) AS at
                 FROM sends WHERE place = ?1 AND message IS NOT NULL
                 UNION ALL
                 SELECT json_extract(o.packet, '$.to'), CAST(r.origin AS INTEGER)
                 FROM relay_outgoing o
                 JOIN records r ON r.origin = CASE WHEN o.origin LIKE 'copy:%:%'
                     THEN substr(o.origin, 6 + instr(substr(o.origin, 6), ':')) ELSE o.origin END
                 WHERE json_extract(o.packet, '$.from') = 'c' || ?1
                 AND json_type(r.body, '$.text') = 'text' AND o.terminal IS NOT 'rejected')
             WHERE name IS NOT NULL GROUP BY name ORDER BY max(at) DESC",
        )?;
        Ok(statement
            .query_map([place], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    }

    /// The message to everyone in a conversation that a session heard and has yet to answer
    /// there. Anything else that reached it from there since ends this.
    ///
    /// # Errors
    /// A SQLite read failure.
    pub fn unanswered_call(&self, place: &str, alias: &str) -> Result<Option<String>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT r.origin FROM relay_outgoing o
                 JOIN records r ON o.origin LIKE 'all:%:' || r.origin
                 WHERE o.sequence = (SELECT max(sequence) FROM relay_outgoing
                     WHERE json_extract(packet, '$.from') = 'c' || ?1
                     AND json_extract(packet, '$.to') = ?2)
                 AND NOT EXISTS (SELECT 1 FROM sends
                     WHERE place = ?1 AND coalesce(speaker, fallback_speaker) = ?2
                     AND CAST(message AS INTEGER) > CAST(r.origin AS INTEGER))",
                [place, alias],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Whether a person ever wrote to a session itself in a conversation. A press is no
    /// writing, and a message to everyone is meant for no session in particular.
    ///
    /// # Errors
    /// A SQLite read failure.
    pub fn was_addressed(&self, address: &str, alias: &str) -> Result<bool, Error> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM relay_outgoing o
             WHERE json_extract(o.packet, '$.from') = ?1 AND json_extract(o.packet, '$.to') = ?2
             AND EXISTS (SELECT 1 FROM records r WHERE json_type(r.body, '$.text') = 'text'
                 AND (r.origin = o.origin OR o.origin LIKE 'copy:%:' || r.origin)))",
            [address, alias],
            |row| row.get(0),
        )?)
    }

    /// Finds the record an outgoing sequence was made from.
    ///
    /// # Errors
    /// A SQLite read or JSON decoding failure.
    pub fn relay_source(&self, sequence: i64) -> Result<Option<Record>, Error> {
        self.connection
            .query_row(
                "SELECT r.origin, r.place, r.body FROM relay_outgoing o
                 JOIN records r ON r.origin = o.origin WHERE o.sequence = ?1",
                [sequence],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?
            .map(|(origin, place, body)| {
                Ok(Record {
                    origin,
                    place,
                    body: serde_json::from_str(&body)?,
                })
            })
            .transpose()
    }

    /// Returns the unacknowledged outgoing prefix in sequence order.
    ///
    /// # Errors
    /// A SQLite read or JSON decoding failure.
    pub fn relay_mail(&self, limit: u32) -> Result<Vec<Value>, Error> {
        let mut statement = self.connection.prepare(
            "SELECT packet FROM relay_outgoing WHERE terminal IS NULL ORDER BY sequence LIMIT ?1",
        )?;
        statement
            .query_map([limit], |row| row.get::<_, String>(0))?
            .map(|row| Ok(serde_json::from_str(&row?)?))
            .collect()
    }

    /// Stores a validated terminal result and releases the corresponding Discord source record.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn finish_relay_mail(
        &mut self,
        sequence: i64,
        terminal: &str,
        at: i64,
        reason: Option<&str>,
    ) -> Result<(), Error> {
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "INSERT INTO relay_replies (origin, state, since, reason)
             SELECT o.origin, CASE WHEN ?1 = 'rejected' THEN 'rejected' ELSE 'sent' END, ?2, ?3
             FROM relay_outgoing o JOIN records r ON r.origin = o.origin
             WHERE o.sequence = ?4 AND o.terminal IS NULL AND json_type(r.body, '$.text') = 'text'
             ON CONFLICT (origin) DO NOTHING",
            params![terminal, at, reason, sequence],
        )?;
        transaction.execute(
            "UPDATE records SET delivered = 1 WHERE origin IN
             (SELECT origin FROM relay_outgoing WHERE sequence = ?1)",
            [sequence],
        )?;
        transaction.execute(
            "UPDATE relay_outgoing SET terminal = ?1 WHERE sequence = ?2 AND terminal IS NULL",
            params![terminal, sequence],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Finds messages with a reply state that Discord has yet to display.
    ///
    /// # Errors
    /// A SQLite read failure.
    pub fn pending_replies(&self, now: i64, limit: u32) -> Result<Vec<ReplyState>, Error> {
        let mut statement = self.connection.prepare(
            "SELECT q.origin, r.place, json_extract(o.packet, '$.from'), q.desired, q.shown, q.reason
             FROM (SELECT *, CASE WHEN state = 'sent' AND since <= ?1 - 600000
                   THEN 'waiting' ELSE state END AS desired FROM relay_replies) q
             JOIN relay_outgoing o ON o.origin = q.origin JOIN records r ON r.origin = q.origin
             WHERE q.desired IS NOT q.shown AND q.retry_at <= ?1 ORDER BY q.since, r.ordinal LIMIT ?2",
        )?;
        Ok(statement
            .query_map(params![now, limit], |row| {
                Ok(ReplyState {
                    origin: row.get(0)?,
                    place: row.get(1)?,
                    address: row.get(2)?,
                    desired: row.get(3)?,
                    shown: row.get(4)?,
                    reason: row.get(5)?,
                })
            })?
            .collect::<Result<_, _>>()?)
    }

    /// Records the displayed reaction or the time when its update can be retried.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn save_reply(
        &self,
        origin: &str,
        shown: Option<&str>,
        retry_at: i64,
    ) -> Result<(), Error> {
        self.connection.execute(
            "UPDATE relay_replies SET shown = ?1, retry_at = ?2 WHERE origin = ?3",
            params![shown, retry_at, origin],
        )?;
        Ok(())
    }

    /// Records new activity by the intended receiver in the conversation.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn advance_replies(&self, address: &str, sender: &str) -> Result<(), Error> {
        self.connection.execute(
            "UPDATE relay_replies SET state = 'active', retry_at = 0 WHERE state = 'sent' AND origin IN
             (SELECT origin FROM relay_outgoing WHERE json_extract(packet, '$.from') = ?1
              AND json_extract(packet, '$.to') = ?2)",
            params![address, sender],
        )?;
        Ok(())
    }

    /// Reserves the next position on a wire link or finds a terminal outcome from an earlier link.
    ///
    /// # Errors
    /// A SQLite read or write failure.
    pub fn begin_incoming(
        &mut self,
        position: &IncomingPosition,
        fingerprint: &str,
    ) -> Result<IncomingState, Error> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let queued: Option<(String, i64)> = transaction.query_row(
            "SELECT source_store, origin FROM relay_positions WHERE link = ?1 AND sequence = ?2",
            params![position.link, position.sequence], |row| Ok((row.get(0)?,row.get(1)?)),
        ).optional()?;
        if queued
            .as_ref()
            .is_some_and(|(store, id)| store != &position.source_store || *id != position.origin)
        {
            return Ok(IncomingState::Conflict);
        }
        if queued.is_none() {
            let last: i64 = transaction.query_row(
                "SELECT coalesce(max(p.sequence), 0) FROM relay_positions p JOIN relay_incoming i
                 ON p.source_store = i.source_store AND p.origin = i.origin
                 WHERE p.link = ?1 AND i.result IS NOT NULL",
                [&position.link],
                |row| row.get(0),
            )?;
            if last.checked_add(1) != Some(position.sequence) {
                return Ok(IncomingState::Gap);
            }
        }
        transaction.execute(
            "INSERT INTO relay_incoming (source_store, origin, fingerprint) VALUES (?1, ?2, ?3)
             ON CONFLICT (source_store, origin) DO NOTHING",
            params![position.source_store, position.origin, fingerprint],
        )?;
        let (original, result): (String, Option<String>) = transaction.query_row(
            "SELECT fingerprint, result FROM relay_incoming WHERE source_store = ?1 AND origin = ?2",
            params![position.source_store, position.origin], |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if original != fingerprint {
            return Ok(IncomingState::Conflict);
        }
        transaction.execute(
            "INSERT INTO relay_positions (link, sequence, source_store, origin) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (link, sequence) DO NOTHING",
            params![position.link, position.sequence, position.source_store, position.origin],
        )?;
        transaction.commit()?;
        Ok(result.map_or(IncomingState::Pending, IncomingState::Finished))
    }

    /// Stores the terminal outcome before acknowledging the current wire link.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn finish_incoming(&self, position: &IncomingPosition, result: &str) -> Result<(), Error> {
        self.connection.execute(
            "UPDATE relay_incoming SET result = ?1 WHERE source_store = ?2 AND origin = ?3 AND result IS NULL",
            params![result, position.source_store, position.origin],
        )?;
        Ok(())
    }

    /// Reports whether a mail part has its final local outcome.
    ///
    /// # Errors
    /// A SQLite read failure.
    pub fn relay_part_done(&self, position: &IncomingPosition, part: u32) -> Result<bool, Error> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM relay_parts WHERE source_store = ?1 AND origin = ?2 AND part = ?3)",
            params![position.source_store, position.origin, part], |row| row.get(0),
        )?)
    }

    /// Saves the part completion marker for a resolved external or local effect.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn finish_relay_part(&self, position: &IncomingPosition, part: u32) -> Result<(), Error> {
        put_relay_part(&self.connection, position, part)
    }

    /// Commits a validated surface block and the relay part that produced it.
    ///
    /// # Errors
    /// A SQLite write or serialization failure.
    pub fn stage_projections(
        &mut self,
        projections: &[Projection],
        part: Option<(&IncomingPosition, u32)>,
    ) -> Result<(), Error> {
        let transaction = self.connection.transaction()?;
        for projection in projections {
            if let Some((marker, body)) = &projection.send {
                transaction.execute(
                    "UPDATE sends SET body = ?1 WHERE marker = ?2 AND body IS NULL",
                    params![serde_json::to_string(body)?, marker],
                )?;
            }
            put_surface(&transaction, &projection.surface)?;
        }
        if let Some((position, part)) = part {
            put_relay_part(&transaction, position, part)?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Reads the alias for later messages from this conversation.
    ///
    /// # Errors
    /// A SQLite read failure.
    pub fn thread_receiver(&self, place: &str) -> Result<Option<String>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT receiver FROM thread_bindings WHERE place = ?1",
                [place],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Remembers the alias that takes part in the conversation.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn bind_thread(&self, place: &str, alias: &str) -> Result<(), Error> {
        put_binding(&self.connection, place, alias)
    }
}

fn put_binding(connection: &rusqlite::Connection, place: &str, alias: &str) -> Result<(), Error> {
    connection.execute(
        "INSERT INTO thread_bindings (place, receiver) VALUES (?1, ?2)
         ON CONFLICT (place) DO UPDATE SET receiver = excluded.receiver",
        params![place, alias],
    )?;
    Ok(())
}

fn next_sequence(connection: &rusqlite::Connection) -> Result<i64, Error> {
    Ok(connection.query_row(
        "UPDATE relay_peer SET last_sequence = last_sequence + 1 WHERE singleton = 1
         RETURNING last_sequence",
        [],
        |row| row.get(0),
    )?)
}

fn put_relay_part(
    connection: &rusqlite::Connection,
    position: &IncomingPosition,
    part: u32,
) -> Result<(), Error> {
    connection.execute(
        "INSERT INTO relay_parts (source_store, origin, part) VALUES (?1, ?2, ?3)
         ON CONFLICT (source_store, origin, part) DO NOTHING",
        params![position.source_store, position.origin, part],
    )?;
    Ok(())
}
