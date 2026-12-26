-- Remember the source Telegram sticker set name so imported packs can be synced later.
ALTER TABLE sticker_packs ADD COLUMN telegram_set TEXT;
