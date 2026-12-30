use rusqlite::{OptionalExtension, Row, params};

use crate::{Error, Notice, Record, Store, put_notice, put_record};

/// A thread and its original opener. A closed one stays known, so that nothing written
/// there later reaches another session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Room {
    pub place: String,
    pub owner: String,
    /// The mail that opened it.
    pub origin: String,
    pub closed: bool,
}

impl Store {
    /// Remembers a thread as the open room of a session, which has no other.
    ///
    /// # Errors
    /// The session has an open room, or a SQLite write failure.
    pub fn open_room(&self, place: &str, owner: &str, origin: &str) -> Result<(), Error> {
        self.connection.execute(
            "INSERT INTO rooms (place, owner, origin) VALUES (?1, ?2, ?3)",
            params![place, owner, origin],
        )?;
        Ok(())
    }

    /// Finds the room a place is, open or closed.
    ///
    /// # Errors
    /// A SQLite read failure.
    pub fn room(&self, place: &str) -> Result<Option<Room>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT place, owner, origin, closed FROM rooms WHERE place = ?1",
                [place],
                read_room,
            )
            .optional()?)
    }

    /// Finds the open room of a session.
    ///
    /// # Errors
    /// A SQLite read failure.
    pub fn room_of(&self, owner: &str) -> Result<Option<Room>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT place, owner, origin, closed FROM rooms WHERE place = (SELECT place FROM room_members WHERE alias = ?1)",
                [owner],
                read_room,
            )
            .optional()?)
    }

    /// Lists sessions in joining order. For a queued message, exclude sessions that
    /// joined after it was recorded, even if delivery was delayed.
    ///
    /// # Errors
    /// A SQLite read failure.
    pub fn room_members(&self, place: &str, origin: Option<&str>) -> Result<Vec<String>, Error> {
        let mut statement = self.connection.prepare(
            "SELECT alias FROM room_members WHERE place = ?1 AND
             (?2 IS NULL OR after_record < (SELECT ordinal FROM records WHERE origin = ?2))
             ORDER BY position",
        )?;
        Ok(statement
            .query_map(params![place, origin], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    }

    /// Admits a session once, together with both sides' confirmation of the join.
    ///
    /// # Errors
    /// The alias is in another room, or a SQLite or serialization failure.
    pub fn join_room(
        &mut self,
        alias: &str,
        notice: &Notice,
        address: &Record,
    ) -> Result<bool, Error> {
        let tx = self.connection.transaction()?;
        let changed = tx.execute(
            "INSERT INTO room_members(place, alias, after_record)
             SELECT place, ?2, COALESCE((SELECT MAX(ordinal) FROM records), 0)
             FROM rooms WHERE place = ?1 AND closed = 0",
            params![notice.place, alias],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        put_notice(&tx, notice)?;
        put_record(&tx, address, true)?;
        tx.commit()?;
        Ok(true)
    }

    /// Removes a member without closing the room of the remaining sessions.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn leave_room(&self, place: &str, alias: &str) -> Result<(), Error> {
        self.connection.execute(
            "DELETE FROM room_members WHERE place = ?1 AND alias = ?2
             AND EXISTS (SELECT 1 FROM room_members WHERE place = ?1 AND alias != ?2)",
            params![place, alias],
        )?;
        Ok(())
    }

    /// Closes a room for good.
    ///
    /// # Errors
    /// A SQLite write failure.
    pub fn close_room(&self, place: &str) -> Result<(), Error> {
        self.connection
            .execute("UPDATE rooms SET closed = 1 WHERE place = ?1", [place])?;
        Ok(())
    }
}

fn read_room(row: &Row<'_>) -> rusqlite::Result<Room> {
    Ok(Room {
        place: row.get(0)?,
        owner: row.get(1)?,
        origin: row.get(2)?,
        closed: row.get(3)?,
    })
}
