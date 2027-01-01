-- Animated avatar packs of bots (#328): the revision of the pack a bot shows. NULL: it shows none,
-- though the files of one may still be there (`<data dir>/bots/<id>/avatar`).
ALTER TABLE presets ADD COLUMN avatar_pack_version TEXT;
