-- rooms.owner remains the original opener, including for archived threads.
DROP INDEX open_rooms;
CREATE TABLE room_members (
    position INTEGER PRIMARY KEY,
    place TEXT NOT NULL REFERENCES rooms(place),
    alias TEXT NOT NULL UNIQUE,
    after_record INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX members_by_room ON room_members(place, position);
INSERT INTO room_members(place, alias) SELECT place, owner FROM rooms WHERE closed = 0;

CREATE TRIGGER room_opens AFTER INSERT ON rooms WHEN NEW.closed = 0 BEGIN
    INSERT INTO room_members(place, alias) VALUES (NEW.place, NEW.owner);
END;
CREATE TRIGGER room_closes AFTER UPDATE OF closed ON rooms WHEN NEW.closed = 1 BEGIN
    DELETE FROM room_members WHERE place = NEW.place;
END;

-- A bot fallback changes how a message looks, not who should receive replies.
ALTER TABLE sends ADD COLUMN fallback_speaker TEXT;
CREATE INDEX speaker_by_message ON sends(place, message);
