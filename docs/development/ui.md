# Chat UI features

[← Developer guide](../DEVELOPMENT.md)

Features that change what the chat shows: Intelligent UI widgets and canvases, sharing, chat scenes, stickers, the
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
| `web/src/components/chat/scene/` | Chat scenes: which one shows, the overlay, what it and the scene tell each other, the built-in scenes |
| `web/src/components/everyday/BotStage.tsx`, `web/src/lib/avatarPack.ts`, `web/src/views/bots/BotAvatarPack.tsx` | Animated avatar packs of bots (#328): the figure that plays the clips (crossfade, at rest off screen, the still picture with reduced motion), and the bot editor's uploads, which are saved at once and apart from the form |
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

- **Entry points.** Conversation: "Share…" in the menu of a chat (sidebar and header). Canvas: the `···` menu of the pane. Widget card: the button in its corner (Copy as PNG, Download standalone HTML). Bot, preset and prompt template: "Share…" on the bot card, in Settings → Presets and Settings → Skills (skills made in the app). "Import" is on the same three pages, which also take a dropped `.oort-share.json` or card. Any component opens a dialog with `openShare` (`components/share/events.ts`); `ShareHost` in `App.tsx` loads it.
- **Cleaning.** `oort_share::Sanitizer` takes out the API keys and tokens the server knows, text shaped like a credential, workspace roots and personal paths. The system prompt, memories and the blocks the host adds to user messages (referenced files, attached context) are never in a snapshot; thinking and tool calls are off by default. Paths can be kept, credentials cannot. In HTML, SVG and Mermaid sources only known folders, files in a home folder and unmistakable credentials are replaced, by words without `<>`, so the markup stays intact. Nothing is resolved from `env:NAME`. No filter knows every secret: the preview shows exactly what leaves.
- **Same look as the chat.** A page has the accent theme, surface tone and language of the app it is shared from (`look`), in light or dark; what comes from a chat with a bot that has its own accent theme has that one. Its styles are the app's own files: `crates/share/src/style.rs` includes `theme/tokens.css` (only the values of the chosen theme are written out), `styles/message.css` and `styles/tool-timeline.css`, and the markup uses the same classes. So a change to one of them changes shared pages too, and `message.css` holds only what a page without the app can use. A selector in `tokens.css` that `style.rs` cannot read fails its test. The chat's mark or the bot's avatar and name stand next to each answer.
- **One page for all.** `POST /api/share/html` makes one HTML file whose only script of its own sets the height of its frames; the preview, the PNG and `/s/<token>` are all this page. HTML and SVG canvases and inline HTML/SVG run in `<iframe sandbox="allow-scripts">` inside it and tell the page how tall they are (`canvas::Fit`): SVG and inline markup are as tall as their content, HTML canvases start at 520px and only grow, up to a limit; code is highlighted and math is MathML. Mermaid diagrams and widgets are drawn in the browser first (`lib/share/diagram.ts`, `WidgetStage.tsx`) and sent along as pictures; without them the source or the title stands in. A picture cannot be pressed, so `StaticContext` (`widgets/WidgetCard.tsx`) makes widgets show all they have (every tab, section, step, question and row detail) and leave out most of their controls. What scrolls in a card is drawn in full (`unrolled` in `lib/share/capture.ts`), and a picture wider than the column scrolls in the page. A `data_table` is a real table in the page (`tables` of the source: its cells as the widget shows them), which scrolls like in the chat; a PNG is made without `tables` and has its picture. A browser may not copy the pictures of `media_cards` from most sites, so the server reads them (`POST /api/share/picture`, `lib/share/pictures.ts`); a card whose picture cannot be read is drawn without.
- **Diagrams without a web client (#324).** A script or a bot that calls `POST /api/share/html` or `POST /api/shares` sends no pictures. `Snapshot::missing_diagrams` (`crates/share/src/diagrams.rs`) finds the Mermaid sources nobody drew, and `share/render.rs` starts a local Chromium-based browser (`--share-browser`) for the length of the request: one for all diagrams of a page, at most two at a time, 20 seconds each. It opens `web/mermaid-render.html` (`src/mermaidRender.ts`), a second entry of the web build that draws with the same `drawDiagram` as the client in the `look` of the page, and posts each diagram back as it is done. Page and job come from a listener of its own on a random loopback port, the only address the browser can reach; the job is behind a random ticket and handed out once. The browser has a throwaway profile and its own process group, which is killed when the work is done, late or cancelled. Nothing is cached. Without a browser or a web UI (`embed-web` or `--web-dist`), or when drawing fails, the source stays as a code block. The web client sends an empty string for a diagram with a mistake, so sharing from it starts no browser.
- **Bot pictures.** A page loads nothing, so `share/pictures.rs` puts the bot's picture into it as a square of at most 256px, once per page. A picture at a web address is fetched by the server with the guard of `web_fetch` (no private addresses unless `--web-fetch-allow-private`) and kept for ten minutes; one that cannot be read leaves the initial. Built-in icons are copied in `AVATAR_ICONS` (`crates/share/src/html.rs`), and a test compares them with the app's.
- **PNG.** `capturePage` (`lib/share/capture.ts`) loads a page into a hidden sandboxed frame with `captureScript.ts`, which answers with the page as one SVG (`foreignObject`, canvases as pictures, animations stopped); the app only draws that as an image, at 2x. A page larger than a browser canvas is drawn in strips that `lib/share/png.ts` encodes one after the other, so long conversations stay at 2x; only above 240M pixels (`scale.ts`) does the scale go down. Pictures above 100M pixels are downloaded instead of copied, because the clipboard unpacks them and the tab can crash. Cards of the app (widgets, share cards) are drawn with `modern-screenshot`, loaded on first use. Pictures and fonts a page loads from other sites may be missing.
- **Share files.** `.oort-share.json` is `{schema_version: 1, kind, meta, payload, dependencies}` (`crates/share/src/schema.rs`). Skills and MCP servers are named, never included. Importing always shows a dry run first: what is missing, which tools reach beyond the chat, the provider and model here, and what happens to an existing name. Only what is ticked is granted; the approval policy starts at Auto read-only, whatever the file asks for.
- **Links.** A link is a frozen snapshot in `shared_snapshots`, opened by a random 256-bit token; later messages and edits do not reach it. Settings → General → Shared links copies, extends, revokes and deletes them. `/s/<token>` is read-only and has an opaque origin, so its scripts cannot reach the app or its API. Anyone who can reach the server and has the link can open it; Oort does not make the server public. The service worker leaves `/s/` alone, so a revoked page is not served from a cache.

## Picking from lists that grow (#327)

Providers, projects, channels and other lists the user makes have no upper size, so they never become a row of pills that scrolls sideways: a mouse can't reach its end. Where there is no room for the list, use `EntityPicker` (`components/ui/EntityPicker.tsx`): a button with the current item and a popover with all of them, searchable from six items on, grouped, and walked with the arrow keys.

- Settings pages with a list beside the details describe their items once and hand them to `MasterList` (`components/settings/MasterDetail.tsx`). It draws the list, or the picker at 900px and below. The page itself is a [`SplitView`](#settings-pages-with-a-list).
- `compact` is the form for a filter in a toolbar, such as the projects in Mission Control or the packs in the sticker picker.
- A picker may open inside another popover (the providers in the model menu on a phone). Esc closes only the topmost one.
- Rows of a few fixed, short labels stay `SegmentedControl` or tabs.
- The accent theme, the shell tone and the chat scene are a `Select` with a swatch as the icon (`AccentSelect`, `SceneSelect`), in the settings and for a bot.
- A page whose items come in kinds or from presets has one add button that opens a menu of them (`AddMenu`): external agents, remote hosts, presets, skills and channels. Importing is one of its entries, and there is no second button for adding beside it.

## Fields and menu buttons

One family of soft, see-through faces, in `theme/tokens.css` for all themes:

- **What is typed into** is the lightest tint of the text's color, `--field`, with a hairline (`--border-subtle`). In focus it is a little lighter (`--field-focus`).
- **What opens a menu** (`.select-trigger`, `.entity-pick`) has no line: a neutral tint, `--control-fill`, darker when it is pointed at or open (`--control-fill-hover`). Both kinds of button end at 420px, so that those under each other are equally wide.

Both are `--control-h` high with corners of `--control-r`: 34px and 8px with a mouse on a wide window (Native: 30px and 6px), 40px and 10px for touch. A `textarea` has 10px and 12px of room inside and no grip; in forms it grows with its text from the height of its `rows` up to 60% of the window (`field-sizing`, in browsers that have it).

In every theme a field, or search box in focus changes the color of its 1px line to `--focus-line`, and gets no ring or glow (`box-shadow`) around it. That color is the accent (`--check`), amber and blue where the accent is black (Observatory, Monochrome), and the system blue in Native. The composer, in focus nearly always, only gets a darker gray line. A field without a line of its own leaves that to the box it is in (`:focus-within`). Buttons, links, check boxes and sliders keep an outline for the keyboard (`:focus-visible`).

## Settings pages with a list

Projects, Models, Presets, Tools & MCP, Skills and every other settings page with items is a `SplitView` (`components/settings/MasterDetail.tsx`, `styles/split-view.css`), the same in every accent theme. A page that is one column of settings is listed in `COLUMN_PAGES` (`SettingsWorkspace.tsx`).

- The list is a column of 232px from the header to the bottom of the window, on its own tone behind a 1px line. The details scroll beside it, in one centered column of at most 760px, so fields and the bar with Save and Delete end at the same edges on every page.
- What adds an item goes into `HeaderActions` as children: it stands on top of the list, in the accent color of the theme (in Native it is a plain row, like "New chat"). `more` is what concerns the page (import, reload) and stays in the header. Without a list (no items, or 900px and below) both are in the header.
- A section of the details has a title and a line above it, no fill. Boxes are left for warnings and for places to drop files.
- In a `.form` a section is a `FormSection` (`components/forms`), and every control with a name is a `Field` or a `Switch` with a label. Names are words in the language of the UI, not config keys. General groups its rows the same way with `SettingsGroup` (`views/settings/Row.tsx`).
- A project root (`ProjectRootRow`) has its name and what may be changed on one line, and the whole path on the next.

## Floating panels, menus and bars

`styles/surfaces.css` has the material that all themes share; a theme only brings its colors. The files of single panels say how large they are and what is in them, not how they are framed.

- **Panels.** Popovers, menus, dialogs and the command palette have no border: `--panel-edge` draws a light hairline inside and a dark one outside, in the shadow. They are glass (`--panel-opacity`, `--panel-blur`) where the blur is drawn, and opaque with reduced motion or reduced transparency. What stands at the edge of a panel (its search field, its footer) has no background, or it would paint over the inner hairline.
- **Corners** are concentric: 13px around a popover, 6px of padding, 7px for a row. Dialogs and the command palette have 14px.
- **Rows** (`.menu-item`, `.pop-row`, `.add-row`, `.cmdk-item`, `.wb-ctx-item`) are 32px high, 40px for touch. One line each: the name, a word or two in muted text at the end (`tag`, or `state` for "Off"; never a badge) and the check mark, which is `--check`, a color also in themes whose accent is black or white. A second line (`description`) only explains what the name cannot. An icon only where it tells the items apart. The picked one keeps a tint of the accent (`--accent-soft`), the one pointed at takes `--bg-menu-active`. Icons have the color of the label; shortcuts, counts and chevrons are muted. Lines are inset by 10px.
- **Width and button.** `Select` and `EntityPicker` give their `Popover` a `cap` (`MENU_CAP`, 420px), so a wide field does not stretch the menu; so do the buttons themselves. The button says the name and at most one word of state. In light mode panels are 97% opaque (`--panel-opacity`).
- **Headers of panes** (canvas, Library item; `styles/pane-bar.css`) follow the chat header: a title with room, then icons of one size (28px, 26px in native) with one line between the groups. What is seldom used is in the `···` menu; a Library bar without room (`compact`) moves more of its buttons there. `Ctrl/⌘+E` goes between reading and editing a Library item.
- **Bars of the workspace pane.** `.wb-header` has only the tabs and the window buttons. What belongs to one tab is in a bar of that tab: the Git tab's (`GitBranchSyncBar.tsx`, 36px) has the worktree, the branch, Fetch / Pull / Push and reload as quiet `.wb-bar-btn`s, and a count (`↑2`) tints the one that is due; the Files tab has the worktree over the tree, in a repository with several. The Git list has text tabs, and a clean tree is said once, beside the list, over its latest commit.
- **Fields of tokens** (tags, ids) use `.token-field`, `.token` and `.token-x` (`styles/token-field.css`). Only the field has a line; a token is a 22px face without one, and its `×` stays faint until the pointer is on the token.
- **Buttons in a bar** are a tint of the bar, without a line or shadow.
- **Dark neutrals** in `theme/tokens.css` are gray without a tint: a trace of blue reads as violet next to an accent. Observatory has its own warm ones.

## Chat header

`views/ChatHeader.tsx` is one row of 48px (44px in Native) in every theme, however narrow the chat gets beside a pane: `title · state · environment ▾ … running work · panes | context · More`. What is new goes into the environment or the More menu, not into the row.

- **State.** One mark at a time: a dot while a turn runs, a dot with words for what waits for the user (approval, plan review, error), which scrolls there. Plan mode is an icon.
- **Environment** (`components/chat/SessionEnvPopover.tsx`). A button names the project (or folder) and the external agent; its popover has a row for the project and its roots, the Git branch or worktree, remote hosts, the agent with its Stop button, its sessions, each of its modes and options, and the automation that started the chat. It is absent when there is nothing to name.
- **Running work.** The plan and background tasks show a count while they have something left; afterwards More opens them.
- **Panes.** Icon buttons of 28px with a small count. The name and shortcut are in the tooltip (`data-tip`, as the count is text) and in `aria-label`.
- **More** has share, routine, hand off, fork, refresh.
- Below 640px of chat width the state is only a dot, below 440px the environment is only its icon. Phones show a two-line title and the same content in a `BottomSheet`.

## The Native theme (#325)

Accent themes change colors; `native` also changes the layout, in CSS only. It should read as a desktop app: panes meet edge to edge at 1px lines, every bar is 44px high, controls use the system's fonts, the arrow cursor and no text selection.

- **Planes, not cards.** Three planes stand behind the text: the shell (sidebar), the columns beside a page, and the canvas. Groups on settings pages without a list and widgets share one fill, `--bg-surface`, without a frame, and nothing inside a group gets another box.
- **Black and white.** `--accent` marks what is on or acts: primary buttons, switches, checkboxes, progress. It is black in light and white in dark mode. A selected row is gray. Color only tells a state, such as the green (`--ok`) of something that runs. The one other color is the system blue of the focus (`--ring` around a button, `--focus-line` of a field) and of the check mark in a menu (`--check`). Colors are in `theme/tokens.css` and are the same with every "Shell & surface" tone. A bot with another accent keeps its accent, on the planes of this theme.
- **Monospace is for code.** In the interface `--mono` is the system's font with figures of one width; places that show code take `--font-code` back (`styles/native/shell.css`).
- **Files.** `styles/message.css` has what shared pages need as well: fonts, corners, message bubbles, code, tables. The rest is in `styles/native/`: `shell.css` (planes, bars, sidebar, text and cursor), `controls.css` (buttons, switches, fields), `pages.css` (settings, Mission Control, Library) and `chat.css` (thread, composer, widgets).
- **Scope.** `:root[data-theme="native"]` is the whole app. `[data-theme="native"]` alone also matches the chat of a bot with that accent in an app of another theme, so rules for the shell must not use it.
- **Controls.** The rules for buttons and fields in `index.css` read their size from `--btn-*` and `--field-*`, with the usual sizes as fallbacks. The theme sets those: 28px high, 24px for small ones, 30px for fields. `--face*` is the material of a raised button. A new button class with a fill of its own joins one of the lists in `controls.css`. `#native` in an `:is()` there matches nothing: it only lends its specificity, so that rules of single pages need no `!important`.
- **No box in a box.** A button inside a bar is a tint of the bar, without a line or shadow: add its class to the rule in `controls.css` that sets `--face*` for those.
- **Settings** fade in over the app instead of sliding up from below ([Moving between pages](#moving-between-pages)).
- Phones keep the usual layout, and touch screens the large targets. Layout rules are inside `(min-width: 768px) and (pointer: fine)`.

## Chat scenes (#309)

An animated, interactive scene over the thread and the composer, chosen in Settings → General & appearance: Off (the default), Auto (the scene whose season it is) or one scene. The choice stays in the browser (`oort.chatScene`). `scenes.ts` lists the scenes with their `schedule` (`MM-DD..MM-DD`, both days included, by the calendar of the device; the first one wins when two overlap). Active plugins add theirs (`[[chat_scenes]]`, see [Plugins](plugins.md#plugins-43)) in front of the built-in ones, saved as `plugin:<plugin>/<scene>`; a chosen one whose plugin is off shows nothing and comes back with it. The start page of a new chat has no scene. What is chosen for a bot (`chat_scene`, see [Named Bots](#named-bots-256)) goes before that in its chats, `off` included; there it can also be [the bot's own scene](#a-bots-own-scene).

- **Isolation.** A scene is one HTML page in `<iframe sandbox="allow-scripts">` that says itself, with a CSP, that it loads nothing (`page.ts`). A page can navigate itself away in spite of its CSP, so a plugin's scene comes from `GET /api/plugins/:id/scene` in a second frame inside the page the server makes, as [renderers](plugins.md#plugins-43) do; a relay in that page hands the messages on. What browsers put under no CSP stays open, WebRTC above all.
- **No keyboard.** The frame is `inert`: otherwise a scene could take the focus and with it what is typed.
- **It never takes the pointer** (`pointer-events: none`), so scrolling, selecting and clicking reach the chat. That also means a scene could draw something else over a button. `ChatSceneOverlay` therefore removes it while the chat has pending approvals or questions, and does not leave that to the scene.
- **When it is gone.** Also under `prefers-reduced-motion`. When the tab is hidden or the settings or another view cover the chat, it pauses, and after a minute it is removed, too.
- **Hotspots.** For what can be clicked, the app puts transparent buttons where the scene asks: at most 4, each at most 96px wide and high and with a label (`checkHotspots`).
- **See-through frames.** A browser gives a frame an opaque background when its color scheme differs from that of its page. The app keeps `color-scheme: light` on the frame in both modes, and a scene must not declare one.

Messages (`bridge.ts`), in CSS pixels from the top left of the stage and pixels per second. Nothing of the conversation is in them:

| Direction | Message |
|---|---|
| app → scene | `{type: "layout", stage: {w, h}, dock: {x, y, w, h, radius}, theme: {mode, accent, bgCanvas, bgElevated}, lang, bot?}`: at the start and after every change; `dock` includes the bars above the composer |
| | `{type: "pointer", x, y, vx, vy, down}`: at most once per frame, not for touch |
| | `{type: "hotspot_click", id, x, y}`, `{type: "event", kind: "message_sent" \| "turn_done"}`, `{type: "pause", paused}` |
| scene → app | `{type: "ready"}`, then `{type: "hotspots", items: [{id, x, y, w, h, label, cursor?: "pointer" \| "grab"}]}`, which replaces the last ones |

The built-in scenes, one per season of the northern half of the world, so Auto always has one:

| Scene | Auto | On the composer | The pointer | A click on the mascot |
|---|---|---|---|---|
| Spring petals (`spring.js`) | March to May | Cherry petals heap up | Whirls them up | The cat wakes up |
| Summer water (`summer.js`) | June to August | Water; bubbles rise in light mode, fireflies wander in dark mode | Makes waves, pops bubbles | The duck sends up fireworks |
| Autumn leaves (`autumn.js`) | September to November | Leaves heap up | Whirls them up | The hedgehog rolls through them |
| Winter snow (`winter.js`) | December to February | Snow piles up | Sweeps it away | The snowman throws a snowball |

Each is a plain script in `builtin/` that calls `scene({start, resize, step, back, front, sweep, spot, click, said})`. `page.ts` puts it behind `kit.js` (canvas, clock, pausing, messages, the mascot's hotspot) and, for petals and leaves, `litter.js` (what tumbles down, heaps up and is swept). They are loaded as text when the scene is shown. A new scene needs its script, an entry in `scenes.ts` and `page.ts`, a name in `i18n/chatScene.ts` and a swatch in `chat-scene.css`. `builtin.test.ts` runs every scene without a browser and fails on a drawing call with a number that is not finite.

### A bot's own scene

Every bot has one, `chat_scene: "own"`; the user turns it on in the bot's editor ("Use this bot's own scene"), and it is off until then.

- **The standard one** (`builtin/own.js`): the bot lives on the composer, with its avatar for a face. It looks at the pointer, takes a walk now and then, thinks from a message to the end of the turn and greets when clicked. What floats around it (8 shapes, 4 directions, in the accent color) follows from the bot's id, so it needs no setting and stays the same.
- **One the bot made**: `save_bot` takes a whole page as `scene_html` (at most 128 KB), kept with the bot, and turns the own scene on with it. The approval card and the editor show its code but never run it before it is approved. `GET /api/presets/:id/scene` serves it as it does a plugin's scene, in a second frame; `scene_page` on the session's `bot` says that there is one and changes when the bot does. The editor's "Back to the standard scene", or an empty `scene_html`, removes it. `get_bot` gives only its size without `include_scene`. Share files leave it out, as they carry nothing that runs: the imported bot has the standard one.
- **Who it is about** (`cast.ts`): only these scenes get `bot: {name, face, image?, seed}` in `layout`. `face` is an emoji or the initial. `image` is an `ImageBitmap` that the app makes, because a scene cannot load anything; an avatar on another site that does not allow this (CORS) becomes the initial.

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

The chat, Mission Control, My Bots, Connect My Apps and settings stand one below the other in that order (`SHELL_PAGES` in `web/src/lib/pager.ts`), and so do the settings pages, in the order of their navigation: the navigation is vertical, so pages move the same way as its highlight. Changing pages slides the old and the new one together, on phones and desktops alike (`layout/Pager.tsx`: `PagerPane` for pages that mount, `useAway` for the chat and the shell, which stay mounted). The slide itself is a browser animation of `transform` (`Glider` in `lib/glide.ts`), so it runs on the compositor and goes on while a page renders or lays out; `motion` would take it back to the main thread each time a `layout` or `layoutId` element inside is measured. For the same reason what is in a `SlidingPage` does not hear from `motion` that it leaves: use `usePagePresent`, not `useIsPresent`. The navigation highlight uses the same spring (`glide` in `lib/motion.ts`), so it travels with the page. In the Native theme settings do not slide, as a desktop window does not: they fade in and out over the shell in 130ms (`fade` of `SlidingPage`, `under` of `useAway`). With reduced motion pages swap at once.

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

The chat behind a page is skipped (`content-visibility: hidden`), not removed from layout, so it is there at once when it comes back. It still has a size: ask for `inert` or `visible` to tell whether it is shown. What can wait for a slide waits for `pagesStill()`: refreshed data (`useResource`) and what a view reloads when it is back (`useOnReturn`).

A page stays mounted while it slides out, so an effect that corrects the route must first check that the address is still its own (as `useAutoSelect` does), and a page's window-level shortcuts must stop with `usePagePresent`.

## Images in Markdown

An image in Markdown (`![alt](url)`) is as wide as the text at most (`.markdown img` in `styles/message.css`, which shared pages use too) and opens in the `Lightbox` with a click or the keyboard. In a chat it opens among the other images of the thread: `Thread` collects those of the answers with `markdownImages` (`lib/markdownImages.ts`), a small scan, since the Markdown parser is a chunk of its own. One the gallery does not have (an answer still being written, a reference-style image, a skill, a side question) opens alone. An image in a link follows the link. A layer that takes Escape in the capture phase must leave it to the image while `lightboxOpen()`.

## Composer toolbar

New and existing chats share one row (`components/chat/Composer.tsx`): `+` (`ComposerAddMenu`: attach, stickers, Plan mode), pills for what differs from the default (`StatePill`: Plan, a picked preset; a click undoes it) and the settings popover (`ComposerSettings`: preset, tools, web search, approval) on the left; the model (`ModelPicker` / `ModelMenu`: provider or external agent, model, thinking level), voice and send on the right. A new option becomes a section of the settings popover, not a button in the row.

Everything that floats over the composer (the `/` and `@` menus, the MCP prompt form, the sticker picker, a context mention's preview) goes through `components/ui/Popover.tsx`, which portals to `document.body` and limits the height to the room there is. An absolutely positioned layer inside `.dock-wrap` cannot rise above the chat header: `will-change: transform` makes the dock a stacking context of its own.

## Everyday mode (#255)

The interface has two modes, `everyday` and `workbench`, stored as `ui_mode` in `desktop_settings` (`PUT /api/desktop/ui-mode`), cached in `localStorage` and synced across tabs (`web/src/lib/uiMode.ts`). `<html data-ui-mode>` / `data-ui-advanced` drive `styles/everyday.css`, which hides developer surfaces (file explorer, Git, worktrees, terminal, inspector, projects, protocol/model/thinking/policy pickers). Advanced (Everyday header, this tab only) reveals just the composer's model, thinking, approval and plan controls (`.adv-ctl`); on the new-chat screen it also offers the picked bot's model and thinking, sent as per-chat overrides only when changed (`components/chat/useBotOverride.ts`); the Everyday sidebar and the rest of the chrome stay. In Everyday the chat header keeps one row: the turn status sits beside the title, and the workspace, Git and agent context (and the phone sheet's Files, Git, Terminal and Inspector tiles) stay hidden, even for a chat made in Workbench. A new chat with a bot shows the bot's avatar, name and bio. The expanded sidebar keeps its chrome to two small rows so the conversation list gets the height: search and the notifications bell sit in the header next to the collapse button (`layout/SidebarHeader.tsx`; the search icon turns the row into a field that filters the list, and it stays open while there is a query), and the footer is one row (`layout/SidebarFooter.tsx`): the local agent's status, which opens a menu with the switch to the other mode and the version, then Archive and Settings as icons. Switching to Workbench from My Bots or Connect My Apps returns to the chat. The collapsed rail has the mode switch as an icon above Settings. The mode switch is also in Settings → General and the command palette. Everyday mode has its own sidebar (`layout/EverydayNav.tsx`, no "Conversations" entry since the list is right below), a Connect My Apps page (`#/apps`, `views/apps/`: one-click MCP/OAuth connectors from `lib/connectors.ts` and Git URL plugin install with a permission review) and the Bot roster (`#/bots`). With no provider configured, the first run asks Personal Assistant vs Developer Workbench (`components/onboarding/FirstRunChoice.tsx`).

## Named Bots (#256)

A Bot is a preset with `is_bot` (`views/bots/`: roster, editor and starter templates in `lib/bots.ts`). At session creation (`manager/create.rs`) the server freezes the persona prompt, clamps built-in groups and MCP servers to the bot's caps (`bots::Cap`) and wraps the memory store by `memory_scope` (a `bot_only` / `custom` bot writes `bot_only` memories naming itself; a `bot_only` bot reads only memories naming it); later edits never touch running sessions. IM channels bind to a bot through `chat_policy.default_preset_id`. The agent can read and write bots with `list_bots`, `get_bot` and `save_bot` (`bots/tools.rs`, builtin group `self_config`); `save_bot` is always asked, under `auto_all` too, with a card that shows the full prompt for a new bot or the prompt diff plus any widened tools, apps or memory scope for an update, and offers to start a new chat with the saved bot. `save_bot` sets the avatar with one of `avatar_emoji`, `avatar_icon` (a built-in icon, `bots::tools::AVATAR_ICONS`) or `avatar_url` (an http(s) picture, checked like the editor's `bots::check_avatar`). With `accent`, `chat_scene` and `scene_html` it sets the look of the bot's chats (`default` unsets one; `bots/look.rs`); a scene of a plugin must be there then, and the error names those that are.

## Named Bots in Everyday (#256)

- A bot session keeps the bot's face: `bot` on the session (list and detail) drives a small avatar on its sidebar row, an avatar + name pill in the chat header (opens `#/bots/<id>`) and the bot's name above each reply.
- My Bots (`views/bots/`): the first bot is the default one (new chats start with it); cards move up, down or to the front (`lib/bots` `reorder` writes only the changed `sort_order`s). "Design a bot in chat" opens a bot-less new chat with `self_config` (for `save_bot`) and a draft. The editor offers Chat, Duplicate, a Memory Notebook link for `custom` memory, warns when an IM channel already belongs to another bot, and asks before leaving unsaved edits.
- The look of a bot's chats (`views/bots/BotLook.tsx`, #309): an accent theme (`accent`) and a chat scene (`chat_scene`; [its own](#a-bots-own-scene) or another one), each unset by default, which follows the app. They are kept on the server with the bot, so they are the same on every device, reach running chats and travel in share files (a plugin's scene shows only where that plugin is active). `bot` on the session carries them. The chat, and the new-chat screen with that bot picked, is an `AccentScope` (`theme/ThemeProvider.tsx`): its root has its own `data-theme`, and `useTheme().theme` is the bot's below it. Whatever can stand in a chat therefore reads colors with `token(name, mode, theme)`, and a layer it puts on the body spreads `useScopeLook()` on its root. The sidebar and the settings keep the app's theme.
- Avatars (`views/bots/BotAvatarPicker.tsx`, `lib/avatarImage.ts`): preset or typed emoji, icons, or a picture: uploaded or dropped (centred square, at most 256 px, WebP/JPEG/PNG data URL under 192 KB) or an http(s) address. `BotAvatar` falls back to the initial when a picture fails to load.
- Animated packs (#328): one figure moves in a chat, that of the latest reply (`Turn` in `ThreadUserBubble.tsx`, 68 px over the text); earlier replies, the sidebar and pickers have the still picture. `lib/botStage.ts` works out what it does from the live session: waiting for the user, then tools and subagents, then thinking. `done` shows for 4 s after a run that ended well while the chat was open, never after a stop, an error or on opening a chat. The new-chat screen shows `idle` at 104 px, a roster card on hover.
- The built-in Oort bot is the only one whose pack is in the binary (`crates/server/src/bots/avatar/builtin.rs`). Its files are made by `crates/server/assets/oort-avatar/gen_oort_avatar.py`; new ones need a new `VERSION` and a migration. The first change in the editor makes a copy in the data directory; clearing that brings the built-in pack back.
- Local connector cards (Web & RSS reader, Documents, Browser) start once before they are saved (`views/apps/ConnectProgress.tsx`, #262): `GET /api/apps/preflight` checks `npx` / `uvx` (and Chrome for the browser) and links to an installer when one is missing, then `POST /api/mcp-servers/test?timeout_secs=120` lets the first start download its package, under an indeterminate progress bar (static with reduced motion) and the stages checking → downloading → starting → done; a failure shows the server's last stderr lines. The Browser card runs `npx -y chrome-devtools-mcp@latest` with `--browserUrl <url>` (a Chrome elsewhere; no local Chrome needed), else `--autoConnect` (the person's running Chrome) when chosen, else `--headless` with `--viewport=1280x720` and SwiftShader WebGL `--chromeArg` flags.
- Settings → General → Web search (`views/settings/WebSearchSettings.tsx`) picks the `web_search` backend, its key, SearXNG URL or Google Search Engine ID, and tests it.
- Connect My Apps also lists installed community connectors and other MCP servers (`views/apps/InstalledApps.tsx`) with on/off, settings and remove. Everyday's settings list only everyday pages until "Show all settings"; closing settings returns to the chat or main view they were opened from. The command palette offers My Bots, Connect My Apps and "Chat with <bot>".

## Memory Notebook (#257)

`#/memories` (Everyday sidebar → Memory, Workbench → Settings → Memory; `views/MemoriesView.tsx`, `views/memories/`, `lib/memories.ts`) lists every memory unfiltered: category tabs (only those that hold something), a "Visible to" bot filter (`GET /api/memories?bot=`), full-text search, and per entry an on/off switch, category, project scope, tags, "Who can see this" (every assistant, or chosen bots: one bot is `bot_only`, more is `selected_bots`), who wrote it last and a "From conversation" link to `source_session_id`. **Add note** creates one by hand. Saving an edit to what a memory says marks it `updated_by: user`; `memory_save` then refuses to overwrite it unless the user asked (`user_requested`). Agents never see a switched-off memory or one their bot may not read (`bots::MemoryPolicy`, applied to every builtin tool context). After a successful `memory_save` the chat shows a non-blocking "Remembered: … · Edit" chip (`components/chat/plugins/RememberedChips.tsx`) that opens the entry.

## Notes & Artifacts Library (#318)

`#/library` (`views/library/`, `api/library.ts`, `crates/storage/src/library/`, `crates/server/src/library/`) unifies persistent Markdown notes and promoted Canvas artifacts (`markdown`, `html`, `svg`, `mermaid`) in a OneNote-style `Notebook → Section → Page` hierarchy (with 1-level sub-pages and a seeded `Inbox` for one-click saving).

- **Hot/cold SQLite storage:** `library_items` stores compact metadata and a short excerpt; versioned bodies live in `library_versions` (manual edits within 5 minutes coalesce into the current version), indexed by FTS5 `trigram` (`library_items_fts`) and paginated by keyset cursor.
- **Chat & Canvas integration:** the `···` menu of a canvas offers **Save to Library / Update in Library** (`CanvasMoreMenu.tsx`, `useSaveToLibrary.ts`); message actions offer **Save as note**; Composer `@` mentions resolve `@library:<id>` / `@note:<id>` into `<referenced_library_item>` blocks; HTML micro-apps persist `window.oort.saveState` per `library_item_id`; `session_canvas_index` backs the **Recent Canvases** recovery view without scanning `messages`.
- **Quick picker:** the Library button of the chat header and of the pane beside the chat open `LibraryQuickPicker.tsx`. Without a query it is browsed in two columns: All / Pinned / Inbox and the notebooks with their sections (`LibraryQuickNav.tsx`), and the items of the chosen one, starting where the open item is. Typing searches every notebook at once, and Enter opens the first match. **New note** goes into the chosen section. Up to 560px wide the notebooks are a page of their own. `lib/libraryScope.ts` holds what a scope means, shared with `LibraryView`.
- **Private chats:** their canvases stay out of `session_canvas_index` and their agent has no `save_library_item`; only the user's own **Save to Library** writes anything.
- **Editing:** `useItemDraft.ts` autosaves only the fields that changed, one request at a time, and keeps a failed edit for the next save. `notifyLibraryChanged` / `onLibraryChanged` (`api/library.ts`) tell the other views, with bursts merged into one refresh. `useAppBridge.ts` is the `postMessage` side of saved micro-apps and only listens to its own frame.
- **Agent tools:** Sessions with discovery enabled get `list_library_notebooks`, `search_library`, `read_library_item` (line ranges + outline), and `save_library_item` (Create, atomic `patches`, `append`/`prepend`, metadata-only, or Replace, with `base_version` optimistic locking and `updated_by: user` overwrite protection; read-only in private chats).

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

- **Without a language server** (none for the file type, one that failed, workspaces on other machines) definitions and references are found by searching the text, and the result says so. The status bar shows which of the two is in use.
- **Unsaved text** goes with each request, so answers match the buffer. Saving sends `didSave`, closing a tab `didClose`.
- **Files changed elsewhere** (the agent, git, uploads, a terminal) are found by comparing modification times: at once after a change made through Oort, otherwise at most every 10 s while the server is being asked something. There is no file watcher.
- **Diagnostics and status** come from `POST …/workspace/lsp/sync`, which with `since` waits up to 20 s for something new instead of being polled.
