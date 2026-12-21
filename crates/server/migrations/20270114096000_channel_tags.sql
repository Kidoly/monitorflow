-- A notification channel of a place may hear only of servers with a tag
-- (ADR-0240). It follows the tag, at each event, so the tag stays while a
-- channel names it: the API refuses and names the channels, and the key
-- stops the rest.
ALTER TABLE notification_channels ADD COLUMN tag_id uuid REFERENCES tags (id);
CREATE INDEX notification_channels_tag_id_idx ON notification_channels (tag_id)
    WHERE tag_id IS NOT NULL;
