
ALTER TABLE message_events
ALTER COLUMN guild_id
SET EXPRESSION AS ((raw_data ->> 'guild_id')::BIGINT);

ALTER TABLE message_events
ALTER COLUMN guild_id
SET EXPRESSION AS (COALESCE((additional_data #>> '{guild_id}')::BIGINT, (raw_data ->> 'guild_id')::BIGINT));
