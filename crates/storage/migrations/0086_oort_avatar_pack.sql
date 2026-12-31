-- The built-in bot shows its animated pack (#328), which is in the binary, unless it was given
-- another avatar. `builtin1` is `VERSION` in crates/server/src/bots/avatar/builtin.rs.
UPDATE presets
SET avatar_ref = '/api/bots/oort/avatar/anchor?v=builtin1',
    avatar_pack_version = 'builtin1'
WHERE id = 'oort'
  AND avatar_kind = 'image'
  AND avatar_ref = '/api/stickers/oort-mascot/idle/file';
