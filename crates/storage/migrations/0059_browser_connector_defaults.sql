-- Incrementally upgrade existing `chrome-devtools-mcp` stdio servers while preserving any
-- user-customised arguments:
-- 1. Remove `--slim` so the full toolset (resize, console, jpeg/fullPage screenshot, etc.) is exposed.
-- 2. In `--headless` mode, add `--viewport=1280x720` if no viewport flag is set.
-- 3. In `--headless` mode, add SwiftShader WebGL `--chromeArg` flags that are not already set.

UPDATE mcp_servers
SET args_json = COALESCE(
    (
        SELECT json_group_array(value)
        FROM (
            SELECT value
            FROM json_each(args_json)
            WHERE value != '--slim'
            ORDER BY key
        )
    ),
    '[]'
)
WHERE transport = 'stdio'
  AND command = 'npx'
  AND EXISTS (SELECT 1 FROM json_each(args_json) WHERE value LIKE 'chrome-devtools-mcp%')
  AND EXISTS (SELECT 1 FROM json_each(args_json) WHERE value = '--slim');

UPDATE mcp_servers
SET args_json = json_insert(args_json, '$[#]', '--viewport=1280x720')
WHERE transport = 'stdio'
  AND command = 'npx'
  AND EXISTS (SELECT 1 FROM json_each(args_json) WHERE value LIKE 'chrome-devtools-mcp%')
  AND EXISTS (SELECT 1 FROM json_each(args_json) WHERE value = '--headless')
  AND NOT EXISTS (
      SELECT 1 FROM json_each(args_json)
      WHERE value = '--viewport' OR value LIKE '--viewport=%'
  );

UPDATE mcp_servers
SET args_json = json_insert(args_json, '$[#]', '--chromeArg=--use-gl=angle')
WHERE transport = 'stdio'
  AND command = 'npx'
  AND EXISTS (SELECT 1 FROM json_each(args_json) WHERE value LIKE 'chrome-devtools-mcp%')
  AND EXISTS (SELECT 1 FROM json_each(args_json) WHERE value = '--headless')
  AND NOT EXISTS (SELECT 1 FROM json_each(args_json) WHERE value LIKE '%--use-gl%');

UPDATE mcp_servers
SET args_json = json_insert(args_json, '$[#]', '--chromeArg=--use-angle=swiftshader')
WHERE transport = 'stdio'
  AND command = 'npx'
  AND EXISTS (SELECT 1 FROM json_each(args_json) WHERE value LIKE 'chrome-devtools-mcp%')
  AND EXISTS (SELECT 1 FROM json_each(args_json) WHERE value = '--headless')
  AND NOT EXISTS (SELECT 1 FROM json_each(args_json) WHERE value LIKE '%--use-angle%');

UPDATE mcp_servers
SET args_json = json_insert(args_json, '$[#]', '--chromeArg=--enable-unsafe-swiftshader')
WHERE transport = 'stdio'
  AND command = 'npx'
  AND EXISTS (SELECT 1 FROM json_each(args_json) WHERE value LIKE 'chrome-devtools-mcp%')
  AND EXISTS (SELECT 1 FROM json_each(args_json) WHERE value = '--headless')
  AND NOT EXISTS (SELECT 1 FROM json_each(args_json) WHERE value LIKE '%--enable-unsafe-swiftshader%');

UPDATE mcp_servers
SET args_json = json_insert(args_json, '$[#]', '--chromeArg=--enable-webgl')
WHERE transport = 'stdio'
  AND command = 'npx'
  AND EXISTS (SELECT 1 FROM json_each(args_json) WHERE value LIKE 'chrome-devtools-mcp%')
  AND EXISTS (SELECT 1 FROM json_each(args_json) WHERE value = '--headless')
  AND NOT EXISTS (SELECT 1 FROM json_each(args_json) WHERE value LIKE '%--enable-webgl%');

UPDATE mcp_servers
SET args_json = json_insert(args_json, '$[#]', '--chromeArg=--ignore-gpu-blocklist')
WHERE transport = 'stdio'
  AND command = 'npx'
  AND EXISTS (SELECT 1 FROM json_each(args_json) WHERE value LIKE 'chrome-devtools-mcp%')
  AND EXISTS (SELECT 1 FROM json_each(args_json) WHERE value = '--headless')
  AND NOT EXISTS (SELECT 1 FROM json_each(args_json) WHERE value LIKE '%--ignore-gpu-blocklist%');
