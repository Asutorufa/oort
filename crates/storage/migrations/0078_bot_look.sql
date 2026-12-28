-- The look of a bot's chats (#309): NULL follows the app's own setting.
ALTER TABLE presets ADD COLUMN accent TEXT;
ALTER TABLE presets ADD COLUMN chat_scene TEXT;
