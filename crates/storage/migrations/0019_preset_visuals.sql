-- Widget preference of a preset: how readily its chats answer with `render_widget` cards.
ALTER TABLE presets ADD COLUMN visuals TEXT NOT NULL DEFAULT 'auto' CHECK (visuals IN ('auto', 'minimal', 'off'));
