-- Built-in Oort companion bot: ready out of the box with the Oort Mascot avatar,
-- Everyday toolset, and its own composer scene. Picks the first enabled non-mock
-- provider if one already exists, otherwise falls back to the seeded `mock` provider.
INSERT OR IGNORE INTO presets (
    id,
    name,
    description,
    provider_id,
    model,
    system_prompt,
    mcp_server_ids_json,
    builtin_tools,
    approval_policy,
    builtin_groups_json,
    is_bot,
    display_name,
    avatar_kind,
    avatar_ref,
    bio,
    memory_scope,
    sort_order,
    chat_scene,
    created_at,
    updated_at
)
VALUES (
    'oort',
    'oort',
    'Built-in Oort companion bot',
    COALESCE(
        (SELECT id FROM providers WHERE is_enabled = 1 AND kind <> 'mock' ORDER BY created_at ASC LIMIT 1),
        'mock'
    ),
    '',
    'You are Oort, a warm, calm, and capable personal AI companion. Help the user think clearly, organize plans and notes, answer questions, and get things done step by step. Remember useful personal preferences in memory, use stickers naturally when they fit the moment, and always ask before taking impactful actions. Reply in the language the user writes in.',
    '[]',
    1,
    'auto_readonly',
    '["memory","utilities","core_ux"]',
    1,
    'Oort',
    'image',
    '/api/stickers/oort-mascot/idle/file',
    'Your everyday AI companion',
    'global',
    0,
    'own',
    CAST(strftime('%s', 'now') AS INTEGER) * 1000,
    CAST(strftime('%s', 'now') AS INTEGER) * 1000
);
