# Chat UI features

[← Developer guide](../DEVELOPMENT.md)

Features that change what the chat shows: Intelligent UI widgets and canvases, sharing, stickers, the
languages of the UI, the usage and budget pages, Mission Control, and code navigation in the workspace editor.

## Where the code lives

| Path | What it does |
|---|---|
| `crates/widgets`, `crates/server/src/canvas.rs` | The `render_widget` and `render_canvas` contracts |
| `crates/server/src/canvas_file.rs`, `web/src/components/canvas/useLiveCanvasFile.ts` | Live canvases: `render_canvas(path, root?)` renders a workspace file instead of `content` / `patches` (kind inferred from `.html`/`.htm`, `.svg`, `.mmd`/`.mermaid`, `.md`/`.markdown`; mixing modes is refused). The tool checks the file at once (inside the workspace, not a secret file, UTF-8, at most 2 MiB); the pane reads it from `GET /api/sessions/:id/canvas/file?path=&root=&etag=` every 1.5 s while visible, and an unchanged file (same `etag`) comes back without `content` |
| `web/src/widgets/` | The cards widgets are drawn with |
| `crates/share`, `crates/server/src/share/`, `web/src/components/share/`, `web/src/lib/share/` | Sharing: sanitizing and files, the API and links, the dialogs, drawing pictures |
| `crates/stickers`, `crates/server/src/stickers/` | Sticker catalog, packs, markers, tagging and Telegram import; the REST API and what a session may use |
| `crates/server/src/metering.rs, analytics_api.rs` | Usage ledger, budget and prices |
| `crates/server/src/mission_control/` | Mission Control board and batch approvals |
| `web/src/components/workspace/workbench/`, `crates/workbench`, `crates/server/src/workspace_wb.rs`, `crates/lsp` | The workspace pane, its API and the language server client |
| `web/src/i18n/` | UI strings (en, ja, ko) |

## Intelligent UI widgets

New sessions get a read-only `render_widget` tool. Its arguments *are* the widget, so widgets are stored in the append-only history like any tool call. Interactions come back as ordinary user messages (`[widget_response id=<call id> …]` + JSON); `approval_diff` always waits for the approval buttons, whatever the approval policy.

| `widget_type` | Notes |
|---|---|
| `metrics_chart`, `data_table`, `interactive_form`, `action_chips`, `approval_diff` | A form with `kpis` / `series` is a calculator: it stays editable and sending its values is optional |
| `columns`, `tabs`, `accordion` | `panels` of Markdown and nested blocks |
| `interactive_diagram` | Node-edge graph laid out in the browser; "Ask about this part" sends a response |
| `quiz`, `stepper` | Quiz answers are checked locally and sent once, when finished |
| `media_cards` | `{layout?: list\|grid, items: [{title, subtitle?, description?, image_url?, url?, badge?}]}` (1–24, also a panel block). `image_url` is http(s) or `/api/attachments/…`, `url` http(s) only; anything else is refused by the server and dropped by `widgets/mediaCards.ts`. Images load lazily with `referrerPolicy="no-referrer"`, open in the `Lightbox`, and an image that fails to load leaves no frame (`widgets/MediaCards.tsx`, `styles/media-cards.css`). The Auto visual policy asks for it for introductions and lists, with image URLs from `web_search` only |

- **Reactive values.** `controls`, `computed`, `presets`, `expr` and `{{ expr }}` are evaluated in the browser by `web/src/widgets/expr.ts`, a small parser (never `eval`).
- **Streaming.** The agent relays the argument text of tools named in `AgentBuilder::stream_tool_arguments` as `tool_args_delta` events; the hub keeps them in `LiveTurn.tool_drafts` for reconnects. The web UI reads the unfinished JSON with `partialJson.ts` and keeps the same card when the call is committed. History and the provider prefix are unaffected. Every other call gets only `tool_call_draft {call_id, name, target?, args_bytes}` (a few dozen bytes): when it starts, once its target is known (`target` is `[key, value]` for `path`, `file_path`, `command`, `query`, `url`, …, read from the first 512 bytes), and at most every 500 ms as its size grows; its argument text is never relayed. The hub keeps those calls in `LiveTurn.drafting` until the commit. The tool row appears at once with a spinner, its target and the bytes written so far, and keeps the same `call.id` through the commit, `tool_started` and `tool_finished`.
- **Visual preference.** `visuals` (`auto` / `minimal` / `off`) on a preset or a new session. `auto` and `minimal` add a short fixed section to the system prompt when the catalog has `render_widget`; `off` removes the tool, also under `core_ux`. Both are frozen at creation, so existing sessions do not change.
- The schema, validation and prompt section are in `crates/widgets`. The offline mock renders samples for `widget:<widget_type>`.

## Sharing (#305)

Everything is made locally: the server reads and cleans, the browser draws. Nothing is sent to an outside service.

- **Entry points.** Conversation: "Share…" in the menu of a chat (sidebar and header). Canvas: the share button of the pane. Widget card: the button in its corner (Copy as PNG, Download standalone HTML). Bot, preset and prompt template: "Share…" on the bot card, in Settings → Presets and Settings → Skills (skills made in the app). "Import" is on the same three pages, which also take a dropped `.oort-share.json` or card. Any component opens a dialog with `openShare` (`components/share/events.ts`); `ShareHost` in `App.tsx` loads it.
- **Cleaning.** `oort_share::Sanitizer` takes out the API keys and tokens the server knows, text shaped like a credential, workspace roots and personal paths. The system prompt, memories and the blocks the host adds to user messages (referenced files, attached context) are never in a snapshot; thinking and tool calls are off by default. Paths can be kept, credentials cannot. In HTML, SVG and Mermaid sources only known folders, files in a home folder and unmistakable credentials are replaced, by words without `<>`, so the markup stays intact. Nothing is resolved from `env:NAME`. No filter knows every secret: the preview shows exactly what leaves.
- **Same look as the chat.** A page has the accent theme, surface tone and language of the app it is shared from (`look`), in light or dark. Its styles are the app's own files: `crates/share/src/style.rs` includes `theme/tokens.css` (only the values of the chosen theme are written out), `styles/message.css` and `styles/tool-timeline.css`, and the markup uses the same classes. So a change to one of them changes shared pages too, and `message.css` holds only what a page without the app can use. A selector in `tokens.css` that `style.rs` cannot read fails its test. The chat's mark or the bot's avatar and name stand next to each answer.
- **One page for all.** `POST /api/share/html` makes one HTML file without scripts of its own; the preview, the PNG and `/s/<token>` are all this page. HTML canvases run in `<iframe sandbox="allow-scripts">` inside it, code is highlighted and math is MathML. Mermaid diagrams and widgets are drawn in the browser first (`lib/share/diagram.ts`, `WidgetStage.tsx`) and sent along as pictures; without them the source or the title stands in.
- **PNG.** `capturePage` (`lib/share/capture.ts`) loads a page into a hidden sandboxed frame with `captureScript.ts`, which answers with the page as one SVG (`foreignObject`, canvases as pictures, animations stopped); the app only draws that as an image, at 2x. Very tall pages get a lower scale, since a browser canvas has a maximum size. Cards of the app (widgets, share cards) are drawn with `modern-screenshot`, loaded on first use. Pictures and fonts a page loads from other sites may be missing.
- **Share files.** `.oort-share.json` is `{schema_version: 1, kind, meta, payload, dependencies}` (`crates/share/src/schema.rs`). Skills and MCP servers are named, never included. Importing always shows a dry run first: what is missing, which tools reach beyond the chat, the provider and model here, and what happens to an existing name. Only what is ticked is granted; the approval policy starts at Auto read-only, whatever the file asks for.
- **Links.** A link is a frozen snapshot in `shared_snapshots`, opened by a random 256-bit token; later messages and edits do not reach it. Settings → General → Shared links copies, extends, revokes and deletes them. `/s/<token>` is read-only and has an opaque origin, so its scripts cannot reach the app or its API. Anyone who can reach the server and has the link can open it; Oort does not make the server public. The service worker leaves `/s/` alone, so a revoked page is not served from a cache.

## Stickers (#45)

A sticker is a whole-line marker `[sticker:<pack>/<id>]` in ordinary message text (not inside code blocks): no new content part and no provider changes. The UI draws the line as the sticker (PNG/WebP/GIF as an image, WebM as a muted looping video, TGS with a lazily loaded `lottie_light`); an unknown one shows as a quiet pill. Titles, the sidebar and search results show `[label]` instead.

- **Packs.** The built-in `oort-basic` pack (20 animated TGS stickers drawn by `crates/stickers/packs/gen_oort_basic.py`; edit the script, not the files) is compiled into the binary; only its rows live in SQLite. Imported packs live in `sticker_packs` / `stickers` with their files under `<data dir>/stickers/<pack>/`. Settings → Sticker packs imports a `.zip` or loose files (with or without `pack.toml`; ids come from file names), or a Telegram set (`t.me/addstickers/<name>`, Bot API `getStickerSet` + `getFile`, token saved in `sticker_settings`, `env:NAME` allowed), and exports `pack.toml` + media as a `.zip`.
- **Validation.** PNG, WebP, GIF, WebM and TGS only (never SVG): the extension must match the magic bytes; TGS must inflate to at most 4 MiB of Lottie JSON without external assets; WebM must have a `webm` EBML DocType and last at most 10 s. Uploads are limited to 64 MiB (160 MiB unpacked, 2 MiB per sticker, 1000 stickers) and zip entries that leave the archive are refused.
- **Tagging.** The browser extracts one frame per sticker (video + canvas for WebM, lottie's SVG for TGS), draws 16 of them into a numbered 4×4 sheet (1024×1024 JPEG) and `POST /api/stickers/packs/:pack/tag` asks the chosen vision model for emoji, label, words, mood tags and a "when" hint per cell (`usage_ledger` purpose `sticker_tagging`). Telegram's emoji are kept.
- **Sending.** A click in the picker adds the sticker to the message being written (up to 3, shown above the input); on sending, each becomes a marker line after the text. Shift + click sends it alone at once (as a steer while a turn runs) without touching the draft. Before a request leaves, `StickerModel` expands the user's markers for the model only (`[sticker:p/id (😒 Side-eye「…」)]`); stored history keeps the marker.
- **AI stickers** are off by default: a pack's "Allow AI" switch, or a preset's / request's `sticker_packs`, chooses the packs. A new session freezes an L1 palette of up to 30 of their stickers into its system prompt (balanced across moods, starred and recent first, shuffled with the session id as seed, so the prompt cache stays stable). Larger libraries, and every `self_config` session, also get the read-only `search_stickers` tool (FTS5 trigram over emoji, label, text, mood, hint and pack name; short terms fall back to `LIKE`), which follows the current pack switches.
- **In chat.** With the `self_config` group the assistant can `list_sticker_packs` / `read_sticker_pack`, and with `save_sticker_pack` / `save_sticker` (both in `ALWAYS_ASK`, with an approval card showing the change) add stickers from workspace files or a Telegram link, edit metadata, switch packs and delete stickers or packs. Files pass the same checks as uploads and are read from the primary local workspace only. The running session's frozen palette is never rewritten; the catalog and FTS index change at once, so `search_stickers` and markers work in the same session.

## Web UI languages

The web UI is available in English, Japanese and Korean (`web/src/i18n`). The first visit follows the browser language; the choice is stored in `localStorage` (`oort.locale`) and sets `<html lang>`. The dictionaries are type-checked against each other, so a missing or extra key fails `tsc`. The UI language never changes prompts or history.

## Usage and budget

Every LLM call (conversation turns, subagents, compaction and title requests) and every executed tool call is appended to its own ledger (`usage_ledger`, `tool_usage_ledger`). Deleting a chat keeps those rows (`session_id` becomes `NULL`). Calls of [private chats](sessions.md#private-chats-278) are stored with `is_private` and without session or title; the report sums them up in `private_usage`, shown as one row that opens nothing. Recording only observes the streams: requests, history and the provider's prefix cache are unchanged. A stream that is interrupted before the provider reports usage is not counted.

Costs are estimates. A price is resolved from your override, then the [model catalog](architecture.md#model-catalog) by vendor and endpoint URL (`crates/storage/src/pricing.rs`), then `ollama` = free; the higher prices some models have for a long context are not counted; unknown models count as $0 until you set a price. The budget only warns (a dot in the settings navigation); it never stops a chat. Usage recorded before this feature is copied into the ledger once at startup.

| Endpoint | Meaning |
|---|---|
| `GET /api/analytics/usage?range=7d\|30d\|month\|20w&tz_offset_minutes=&calendar_month=YYYY-MM` | Summary, budget status, daily series, per model / tool / chat breakdown |
| `GET / PUT /api/analytics/budget` | `{monthly_budget_usd, warning_threshold_pct}` |
| `GET / PUT / DELETE /api/analytics/pricing` | Custom USD prices per 1M tokens (`model_pattern`, a trailing `*` matches a prefix); changes re-price recorded calls unless `recalculate` is `false` |

## Mission Control (#199)

Mission Control (`#/mission`, `web/src/views/mission/`) shows every top-level session (Native, ACP and Codex app-server) in one Focus layout: an upper zone with what waits for the user (approvals, questions, sessions halted in the last 24 hours) and what is running, over one dense list of everything at rest (scopes, multi-select archive and delete, `J`/`K`/`Enter`/`A`/`Esc`). It is filtered by project, backend and text, with a Quick Inspector drawer (answer, approve, steer, review and merge the worktree diff, change the approval policy) and a Dispatch modal. The backend lives in `crates/server/src/mission_control/`: a `MissionTap` on every session `Hub` marks a session dirty on coarse events only (never on text, thinking or tool-output deltas) and caches the latest reviewer verdict per pending call and a worktree diff summary (20 s while a session works, 10 min at rest; dropped when a tool finishes or the worktree is merged; at most 4 `git` runs at once); `card.rs` builds the cards, `batch.rs` decides batch eligibility. Subagent sessions are rolled up into their parent's card, not shown on their own.

The batch button appears from two pending approvals on and counts all of them, but batch approval only goes through for calls the server re-checks right before approving: an `approval` (never an `ask_user` question or a secret), a native session (external agents answer for themselves), not an always-ask tool or an approval widget, not an unsandboxed command, and a `ToolApprovalReviewer` verdict with `P(deny)` at most 0.05.

| Endpoint | Purpose |
|---|---|
| `GET /api/mission-control/snapshot?project_id=&protocol=&idle_limit=` | `{cards, account_quotas, counts, generated_at}`. Working, waiting and halted sessions always all appear; idle ones are paged by `idle_limit` (default 20; live processes and pinned first), with `counts.idle` the total and `counts.has_more_idle` set when some were left out. Cards carry a fixed `metrics.started_at` (working and waiting only) rather than a running duration, so a quiet board streams nothing |
| `GET /api/mission-control/events?idle_limit=` | SSE over every session at once: a `snapshot` first (also on every reconnect), then `card_upsert` / `card_removed` / `quota_updated` / `counts_updated` (debounced 300 ms, rechecked every 15 s); each message carries `kind` |
| `POST /api/mission-control/batch-approve` | `{items: [{session_id, request_id}]}` → `{approved, rejected, results}`; each item is re-validated, ineligible ones are rejected, not approved |
| `POST /api/mission-control/dispatch` | A `POST /api/sessions` body with a required `message` and an optional `goal` (needs `acp_agent_id`; set through the agent's goal control) → `{session_id, goal_error?}` |

## Moving between pages

The chat, Mission Control, My Bots, Connect My Apps and settings stand one below the other in that order (`SHELL_PAGES` in `web/src/lib/pager.ts`), and so do the settings pages, in the order of their navigation: the navigation is vertical, so pages move the same way as its highlight. Changing pages slides the old and the new one together, on phones and desktops alike (`layout/Pager.tsx`: `PagerPane` for pages that mount, `useAway` for the chat and the shell, which stay mounted). The navigation highlight uses the same spring (`glide` in `lib/motion.ts`), so it travels with the page. With reduced motion pages swap at once.

Content that is swapped inside a pane moves the same way: another chat, another item of a settings list, another file, diff, page or terminal tab of the workspace pane, another tab of the sticker picker, the sidebar's chats by project or by date, its archive (up from the button below the list), the editor of a bot (it stands to the right of My Bots, which is where it was left when you come back), another tab of a project, of the inspector or of a canvas (its versions go up and down). Everyday and Workbench stand side by side: `switchUiMode` (`lib/uiMode.ts`) slides the whole shell, or only the drawer's content on phones. The old content leaves on one side while the new one follows from the side its entry lies on (`slidePane` in `lib/paneSlide.ts`, `styles/pane-slide.css`). Only one of the two is mounted, so there are never two streams, forms or editors: the old one is a picture taken by a [view transition](https://developer.mozilla.org/docs/Web/API/View_Transition_API) of that pane alone, and everything else on the page stays live. Browsers without view transitions slide just the new content in; with reduced motion it is swapped at once.

A filter is not a swap: it is the same list, only shorter, so nothing slides past. On Mission Control, in the approval rules, the memories and the notification center the rows it leaves out fold away and the others close up (`Fold` in `components/ui/`; in a long list only those in sight), cards travel to their new place, and the list below them glides along.

What opens comes from what was pressed, and goes back there (`lib/motion.ts`): a `Popover` grows out of the middle of its anchor (`grow`; one as wide as its anchor only fades in with a few pixels of travel), a dialog out of the press (`ref={fromPress}`, `lib/press.ts`; opened with the keyboard, out of its own middle). On phones `.modal` is a sheet at the bottom edge and slides up and down like `BottomSheet` (`modalBackdrop` / `modalCard`); only the dimming behind it fades (`--dim`), never the sheet, and there is no blur on phones: it would have to be worked out for the whole screen with every frame. A panel that turns into another, like the composer's `+` menu into the stickers, grows from one size to the other (`Morph`; `useBoxResize` carries the box of both `Morph` and `SlideSwap`). The pages of the composer's `⚙` slide in a `SlideSwap`. Dialogs are rendered inside `AnimatePresence`, or closing them cannot animate.

On phones every settings page has the same bar: back, the page's name, which opens the list of pages, and the page's main button (`HeaderActions`). Anything else a page puts into its header (`more`) goes into a row below that bar.

The usage page swaps figures in place (`components/ui/SlideSwap.tsx`): for another period the numbers of the overview roll over (`Rolling`) and the lists slide with the pill (`SlideSwap`, for plain content that may be drawn twice for a moment; it also carries the box to its new height, and goes up and down for a choice made in a menu), another measure only changes the shades of the days and fades their figures in (a `Rolling` in every cell would be a month of springs at once), and what does not depend on the choice stays still. `Collapse` folds the gap of the column it stands in along with its height, so nothing jumps when it is gone.

- State that is picked by the route goes through `usePaneSlide` (`hooks/usePaneSlide.ts`), which draws the new pick as soon as the picture is taken: `SettingsPage` does it for every settings list, `useChatSlide` for chats. State that is set by a click is wrapped in `slidePane({ pane, side, change })`.
- `sideOfSelected(list, …)` measures the direction from the selected entry of the first list that shows one (`sideOfNext` for any other way to find it), so it follows when a narrow screen turns a list into a row of pills. The entries need `aria-current` (or `aria-selected`), and the details of a settings list `data-pane`, next to the list.
- What lies over a sliding pane has to be named in `pane-slide.css`, or the pane is drawn above it.
- `change` is called a moment later, never within `slidePane`, also without view transitions, so a layout effect may call it.
- An entrance animation of its own would play on top of the slide: skip it while `paneSliding()`.

The model menu marks a picked model or thinking level at once and shows a spinner while saving takes a moment (`hooks/usePendingPick.ts`); its handlers return a promise, `false` meaning that it failed and the mark goes back.

A page stays mounted while it slides out, so an effect that corrects the route must first check that the address is still its own (as `useAutoSelect` does), and a page's window-level shortcuts must stop with `useIsPresent`.

## Composer toolbar

New and existing chats share one row (`components/chat/Composer.tsx`): `+` (`ComposerAddMenu`: attach, stickers, Plan mode), pills for what differs from the default (`StatePill`: Plan, a picked preset; a click undoes it) and the settings popover (`ComposerSettings`: preset, tools, web search, approval) on the left; the model (`ModelPicker` / `ModelMenu`: provider or external agent, model, thinking level), voice and send on the right. A new option becomes a section of the settings popover, not a button in the row.

Everything that floats over the composer (the `/` and `@` menus, the MCP prompt form, the sticker picker, a context mention's preview) goes through `components/ui/Popover.tsx`, which portals to `document.body` and limits the height to the room there is. An absolutely positioned layer inside `.dock-wrap` cannot rise above the chat header: `will-change: transform` makes the dock a stacking context of its own.

## Everyday mode (#255)

The interface has two modes, `everyday` and `workbench`, stored as `ui_mode` in `desktop_settings` (`PUT /api/desktop/ui-mode`), cached in `localStorage` and synced across tabs (`web/src/lib/uiMode.ts`). `<html data-ui-mode>` / `data-ui-advanced` drive `styles/everyday.css`, which hides developer surfaces (file explorer, Git, worktrees, terminal, inspector, projects, protocol/model/thinking/policy pickers). Advanced (Everyday header, this tab only) reveals just the composer's model, thinking, approval and plan controls (`.adv-ctl`); on the new-chat screen it also offers the picked bot's model and thinking, sent as per-chat overrides only when changed (`components/chat/useBotOverride.ts`); the Everyday sidebar and the rest of the chrome stay. In Everyday the chat header keeps one row: the turn status sits beside the title, and the workspace, Git and agent context (and the phone sheet's Files, Git, Terminal and Inspector tiles) stay hidden, even for a chat made in Workbench. A new chat with a bot shows the bot's avatar, name and bio. The expanded sidebar keeps its chrome to two small rows so the conversation list gets the height: search and the notifications bell sit in the header next to the collapse button (`layout/SidebarHeader.tsx`; the search icon turns the row into a field that filters the list, and it stays open while there is a query), and the footer is one row (`layout/SidebarFooter.tsx`): the local agent's status, which opens a menu with the switch to the other mode and the version, then Archive and Settings as icons. Switching to Workbench from My Bots or Connect My Apps returns to the chat. The collapsed rail has the mode switch as an icon above Settings. The mode switch is also in Settings → General and the command palette. Everyday mode has its own sidebar (`layout/EverydayNav.tsx`, no "Conversations" entry since the list is right below), a Connect My Apps page (`#/apps`, `views/apps/`: one-click MCP/OAuth connectors from `lib/connectors.ts` and Git URL plugin install with a permission review) and the Bot roster (`#/bots`). With no provider configured, the first run asks Personal Assistant vs Developer Workbench (`components/onboarding/FirstRunChoice.tsx`).

## Named Bots (#256)

A Bot is a preset with `is_bot` (`views/bots/`: roster, editor and starter templates in `lib/bots.ts`). At session creation (`manager/create.rs`) the server freezes the persona prompt, clamps built-in groups and MCP servers to the bot's caps (`bots::Cap`) and wraps the memory store by `memory_scope` (a `bot_only` / `custom` bot writes `bot_only` memories naming itself; a `bot_only` bot reads only memories naming it); later edits never touch running sessions. IM channels bind to a bot through `chat_policy.default_preset_id`. The agent can read and write bots with `list_bots`, `get_bot` and `save_bot` (`bots/tools.rs`, builtin group `self_config`); `save_bot` is always asked, under `auto_all` too, with a card that shows the full prompt for a new bot or the prompt diff plus any widened tools, apps or memory scope for an update, and offers to start a new chat with the saved bot. `save_bot` sets the avatar with one of `avatar_emoji`, `avatar_icon` (a built-in icon, `bots::tools::AVATAR_ICONS`) or `avatar_url` (an http(s) picture, checked like the editor's `bots::check_avatar`).

## Named Bots in Everyday (#256)

- A bot session keeps the bot's face: `bot` on the session (list and detail) drives a small avatar on its sidebar row, an avatar + name pill in the chat header (opens `#/bots/<id>`) and the bot's name above each reply.
- My Bots (`views/bots/`): the first bot is the default one (new chats start with it); cards move up, down or to the front (`lib/bots` `reorder` writes only the changed `sort_order`s). "Design a bot in chat" opens a bot-less new chat with `self_config` (for `save_bot`) and a draft. The editor offers Chat, Duplicate, a Memory Notebook link for `custom` memory, warns when an IM channel already belongs to another bot, and asks before leaving unsaved edits.
- Avatars (`views/bots/BotAvatarPicker.tsx`, `lib/avatarImage.ts`): preset or typed emoji, icons, or a picture: uploaded or dropped (centred square, at most 256 px, WebP/JPEG/PNG data URL under 192 KB) or an http(s) address. `BotAvatar` falls back to the initial when a picture fails to load.
- Local connector cards (Web & RSS reader, Documents, Browser) start once before they are saved (`views/apps/ConnectProgress.tsx`, #262): `GET /api/apps/preflight` checks `npx` / `uvx` (and Chrome for the browser) and links to an installer when one is missing, then `POST /api/mcp-servers/test?timeout_secs=120` lets the first start download its package, under an indeterminate progress bar (static with reduced motion) and the stages checking → downloading → starting → done; a failure shows the server's last stderr lines. The Browser card runs `npx -y chrome-devtools-mcp@latest` with `--browserUrl <url>` (a Chrome elsewhere; no local Chrome needed), else `--autoConnect` (the person's running Chrome) when chosen, else `--headless` with `--viewport=1280x720` and SwiftShader WebGL `--chromeArg` flags.
- Settings → General → Web search (`views/settings/WebSearchSettings.tsx`) picks the `web_search` backend, its key, SearXNG URL or Google Search Engine ID, and tests it.
- Connect My Apps also lists installed community connectors and other MCP servers (`views/apps/InstalledApps.tsx`) with on/off, settings and remove. Everyday's settings list only everyday pages until "Show all settings"; closing settings returns to the chat or main view they were opened from. The command palette offers My Bots, Connect My Apps and "Chat with <bot>".

## Memory Notebook (#257)

`#/memories` (Everyday sidebar → Memory, Workbench → Settings → Memory; `views/MemoriesView.tsx`, `views/memories/`, `lib/memories.ts`) lists every memory unfiltered: category tabs (only those that hold something), a "Visible to" bot filter (`GET /api/memories?bot=`), full-text search, and per entry an on/off switch, category, project scope, tags, "Who can see this" (every assistant, or chosen bots: one bot is `bot_only`, more is `selected_bots`), who wrote it last and a "From conversation" link to `source_session_id`. **Add note** creates one by hand. Saving an edit to what a memory says marks it `updated_by: user`; `memory_save` then refuses to overwrite it unless the user asked (`user_requested`). Agents never see a switched-off memory or one their bot may not read (`bots::MemoryPolicy`, applied to every builtin tool context). After a successful `memory_save` the chat shows a non-blocking "Remembered: … · Edit" chip (`components/chat/plugins/RememberedChips.tsx`) that opens the entry.

## Code navigation and language servers (#268)

The editor of the workspace pane is a `<textarea>` under a highlighted layer. Language servers come from plugins ([`[[language_servers]]`](plugins.md#plugins-43)) and only the features the running server announces are offered. Completion, signature help, inlay hints and code actions are left out on purpose.

| Shortcut | Action |
|---|---|
| `F12`, `Ctrl/⌘`+click | Definition; on the definition itself, its references |
| `Shift+F12` | All references, without the one the cursor is on; a single one is opened directly |
| `Ctrl/⌘+F12` | Implementations |
| `F2` | Rename a symbol across the project (every open file has to be saved first) |
| `Shift+Alt+F` | Format the document (one undo step) |
| `Ctrl/⌘+Shift+O` | Symbols of the file; a leading `#` searches the project |
| `Alt+←` / `Alt+→` | Back / forward |

Type definitions, callers, called functions, clipboard actions, quoting to the chat and copying the path are in the context menu too. Resting the pointer on code shows its documentation, or the problem there with a button that sends it to the agent.

- **Without a language server** (none for the file type, one that failed, SSH workspaces) definitions and references are found by searching the text, and the result says so. The status bar shows which of the two is in use.
- **Unsaved text** goes with each request, so answers match the buffer. Saving sends `didSave`, closing a tab `didClose`.
- **Files changed elsewhere** (the agent, git, uploads, a terminal) are found by comparing modification times: at once after a change made through Oort, otherwise at most every 10 s while the server is being asked something. There is no file watcher.
- **Diagnostics and status** come from `POST …/workspace/lsp/sync`, which with `since` waits up to 20 s for something new instead of being polled.
