use rusqlite::{OptionalExtension, Row, params};

use crate::{Error, Store};

/// A thread that belongs to one session. A closed one stays known, so that nothing written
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
                "SELECT place, owner, origin, closed FROM rooms WHERE owner = ?1 AND closed = 0",
                [owner],
                read_room,
            )
            .optional()?)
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
