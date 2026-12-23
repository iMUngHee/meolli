-- The session whose name a message carries. NULL for a message in the bot's own name.
ALTER TABLE sends ADD COLUMN speaker TEXT;
