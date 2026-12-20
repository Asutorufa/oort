//! The `render_widget` contract: its schema, the validation that gives the model a precise
//! error to fix, and the visual policy frozen into new sessions' system prompt.
//!
//! Everything here is deterministic: the schema and the policy are part of the cached prefix.

use std::collections::HashSet;

use oort_agent::Visuals;
use serde_json::{Value, json};

mod media;

pub const WIDGET_TYPES: [&str; 14] = [
    "accordion",
    "action_chips",
    "approval_diff",
    "columns",
    "data_table",
    "inline_html",
    "inline_svg",
    "interactive_diagram",
    "interactive_form",
    "media_cards",
    "metrics_chart",
    "quiz",
    "stepper",
    "tabs",
];

const CONTROL_KINDS: [&str; 9] = [
    "text",
    "textarea",
    "number",
    "select",
    "checkbox",
    "slider",
    "stepper",
    "toggle",
    "segmented",
];
/// Widgets that may be nested as a block of a panel or a step.
const PANEL_BLOCKS: [&str; 6] = [
    "markdown",
    "metrics_chart",
    "data_table",
    "interactive_diagram",
    "stepper",
    "media_cards",
];
const STEP_BLOCKS: [&str; 4] = [
    "markdown",
    "metrics_chart",
    "data_table",
    "interactive_diagram",
];
const MAX_NODES: usize = 40;
const MAX_INLINE_BYTES: usize = 256 * 1024;

const AUTO_POLICY: &str = "## Interactive UI and visuals
Use the `render_widget` tool whenever a visual or interactive layout would help the user understand or decide more than prose:
- calculators, formulas and what-if exploration (loans, savings, unit or recipe scaling, trade-offs): `interactive_form` or `metrics_chart` with sliders and `expr` outputs, so it recalculates on the spot
- side-by-side comparisons and several variants: `columns` or `tabs` instead of long lists; dense reference material: `accordion`
- architecture, anatomy and structural breakdowns: `interactive_diagram` (or `inline_svg` for bespoke geometry/vector visuals)
- compact, one-shot custom interactive micro-widgets where declarative cards (`interactive_form`, `metrics_chart`, `data_table`, `tabs`, `stepper`) are too rigid: `inline_html` (prefer declarative cards whenever they fit—they use far fewer tokens)
- learning checks and practice drills: `quiz`; step-by-step walkthroughs and simulations: `stepper`
- introductions and lists of people, characters, places, works, products or spots (with pictures when they help): `media_cards` (`layout: list`, or `grid` for many short items), grouped with `tabs` or `columns` when there are categories. Get real image URLs first with `web_search` and `include_images: true`, and only use image URLs from its results or the user's attachments: never guess or invent one (leave `image_url` out instead)
- two to four natural follow-up actions: `action_chips`
- standalone interactive HTML/CSS/JS apps, playable games, full pages, complex SVGs, Mermaid diagrams, long-form Markdown reports, or anything likely to be iterated/edited across turns: use `render_canvas` instead of `render_widget` (it supports incremental `patches` so follow-up edits only send a small diff instead of resending the whole HTML)
Prefer a well-laid-out card to a long, flat Markdown answer whenever the content has structure (items, options, steps, numbers): the user reads it faster. Answer greetings, simple facts and pure code changes in plain prose or code blocks, without a widget. Around a widget, state the key insight instead of repeating its content in Markdown. Inside a widget, do not pack in long explanations: keep it terse so labels and numbers stand out.";

const MINIMAL_POLICY: &str = "## Interactive UI and visuals
Use `render_widget` only when the user asks for a visual or interactive card, or when you need their approval or structured input. Use `render_canvas` when the user asks for a standalone HTML app, SVG, Mermaid diagram, or long-form Markdown report in the side Canvas pane. Otherwise answer in plain Markdown.";

/// The system prompt section of a new session that has `render_widget`.
pub fn policy(visuals: Visuals) -> Option<&'static str> {
    match visuals {
        Visuals::Auto => Some(AUTO_POLICY),
        Visuals::Minimal => Some(MINIMAL_POLICY),
        Visuals::Off => None,
    }
}

pub const DESCRIPTION: &str = r#"Show a lightweight interactive UI card inline in the chat bubble (for standalone interactive HTML apps, complex SVGs, Mermaid diagrams, long-form Markdown reports, or any HTML/SVG you expect to iterate on across turns, use `render_canvas` instead so follow-up edits use small `patches` rather than resending the full HTML). Call once per card; once it returns `Displayed ...`, the card is visible (do not re-call to redraw it after an interaction). Pass an optional stable `id` (slug, e.g. `loan-calc`) if you may need to fix or update the card later: re-calling `render_widget` with the same `id` replaces the earlier card in place instead of rendering a duplicate.
Pick by intent: numbers over a range -> metrics_chart; records to scan or act on -> data_table; collect input or build a calculator -> interactive_form; compare 2-3 options side by side -> columns; alternative views -> tabs; optional detail -> accordion; parts and how they connect -> interactive_diagram; test understanding -> quiz; walk through a process -> stepper; bespoke inline interactive micro-widget -> inline_html; custom inline vector graphic -> inline_svg; introduce or list people, places, works or products with pictures -> media_cards; next steps -> action_chips; a change to approve -> approval_diff.
`data` by `widget_type`:
- metrics_chart: {"kpis": [{"label", "value", "delta"?}] (max 3), "series": [{"name": "Price", "points": [{"x": "11-01", "y": 3950}]}], "kind"?: "area"|"line"} (points are objects, never a flat array)
- data_table: {"columns": [{"key", "label", "expr"?}], "rows": [object], "row_actions"?: [{"id", "label"}], "multi_select"?: bool, "detail_key"?: string (row property shown when a row is expanded)}
- interactive_form: {"controls": [...] (non-empty), "submit_label"?} plus optional "kpis"/"series" that recalculate from the controls
- columns (2-3) / tabs / accordion: {"panels": [{"label", "text"?: markdown, "blocks"?: [{"type": "markdown"|"metrics_chart"|"data_table"|"interactive_diagram"|"stepper"|"media_cards", "title"?, "text"?, "data"?}]}]}
- media_cards: {"layout"?: "list" (default: thumbnail left, text right) | "grid" (2-3 columns, image on top), "items": [{"title", "subtitle"?: short label, "description"?: one or two sentences, "image_url"?: http(s) or /api/attachments/... address, "url"?: http(s) link, "badge"?: short pill}] (1-24). `image_url` MUST be a real address from web_search results (`include_images: true`) or an attachment of this chat; never guess or invent one, leave it out instead
- interactive_diagram: {"nodes": [{"id", "label", "description"?, "specs"?: [{"label", "value"}], "ask"?: follow-up question, "x"?: column, "y"?: row}], "edges": [{"from", "to", "label"?}]}
- quiz: {"questions": [{"prompt", "options": [{"text", "explanation"?}], "answer": option index (an array of indices for multiple choice), "explanation"?}]}
- stepper: {"steps": [{"title", "text"?: markdown, "blocks"?, "values"?: {name: value}}]}
- approval_diff: {"summary", "diff" (unified diff), "files"?: [string]} (the user approves or rejects; the result says which)
- inline_html: {"html": string (compact, DRY, data-driven HTML/CSS/JS: keep a small `DATA` array + loop/helper instead of repeating markup, handle interactions client-side with `window.oort.saveState/loadState` without re-calling `render_widget`, and use CSS vars `--bg`, `--surface`, `--text`, `--text-muted`, `--border`, `--accent`; if iterative edits are expected, use `render_canvas` with `patches` instead), "height"?: number (80-900)}
- inline_svg: {"svg": string (inline <svg> markup), "height"?: number (80-900)}
- action_chips: {"chips": [{"label", "prompt"?, "command"?: "compact"}]}

Reactive controls (recalculated in the browser, no round trip), usable in interactive_form, metrics_chart, data_table, columns, tabs, accordion and stepper: "controls": [{"name", "label", "kind": "text"|"textarea"|"number"|"select"|"checkbox"|"slider"|"stepper"|"toggle"|"segmented", "options"?, "min"?, "max"?, "step"?, "default"?, "unit"?, "prefix"?, "required"?}], "computed": [{"name", "expr"}] (in order), "presets": [{"label", "values": {name: value}}]. Nested blocks see the card's variables. Expressions use + - * / % ^, comparisons, && || !, a ? b : c and abs, min, max, round, floor, ceil, sqrt, pow, exp, log, log10, sin, cos, tan, clamp. Use "expr" instead of a fixed value in a kpi or table column (a column expr also sees the row's keys) with optional "format": "number"|"integer"|"currency"|"percent"|"compact", "currency", "decimals", "prefix", "suffix" (percent takes the percentage itself: 12.5 reads 12.5%); a series may be {"name", "expr", "x": {"from", "to", "step"?}} where expr uses x; Markdown in panels and steps may contain {{ expr }}.
Example calculator: {"widget_type": "interactive_form", "title": "Savings", "data": {"controls": [{"name": "monthly", "label": "Monthly", "kind": "slider", "min": 100, "max": 2000, "step": 100, "default": 500, "prefix": "$"}, {"name": "years", "label": "Years", "kind": "slider", "min": 1, "max": 30, "default": 10}], "kpis": [{"label": "Total", "expr": "monthly * 12 * years", "format": "currency", "currency": "USD"}], "series": [{"name": "Saved", "expr": "monthly * 12 * x", "x": {"from": "0", "to": "years"}}]}}

Layout: each card is a lightly tinted block in the answer. Keep table headers, cell values, row action labels (at most two per row) and diagram node and edge labels short; number, select, stepper and slider inputs are laid side by side automatically. Show computed results as `kpis` (a metrics_chart block inside panels and steps), not as Markdown bullet lists. When you show several independent widgets one after another, put a short sentence of explanation between them so the answer flows. Keep the inside of a card terse so labels and numbers stand out: no long explanations in it, and put units in `unit` / `prefix`, not in the label.

Currency & units: keep one consistent currency style across the whole widget (in Chinese, prefer trailing word units like `元` / `万元` across all controls, KPIs, tables and text). Word/CJK currency units (`元`, `万元`, `亿元`, `円`, `원`) MUST follow the number (e.g. `342,000 元`, never `元342,000`): use `unit` on controls, `format: "integer"` or `"number"` with `suffix: " 元"` on kpis/columns, or `{{ expr | integer }} 元` in Markdown, and NEVER put them in `prefix` or `format: "currency"`. Currency symbols (`¥`, `$`, `€`, `£`, `₩`) MUST precede the number (e.g. `¥1,500`, `$1,500`, never `1,500 ¥`): use `prefix` on controls/outputs or `format: "currency"` with an ISO code (`"USD"`, `"CNY"`, `"EUR"`, `"JPY"`) on kpis/columns, and NEVER put currency symbols in `unit` or `suffix`.

Cards that take input (data_table row actions, interactive_form, quiz, action_chips, an interactive_diagram question, a submit_label) answer later with a user message starting with `[widget_response id=<call id>`; end your turn and wait for it. A card may be answered several times: reply to the latest payload without re-rendering it."#;

pub fn schema() -> Value {
    let string = || json!({ "type": "string" });
    let number = || json!({ "type": "number" });
    let strings = || json!({ "type": "array", "items": { "type": "string" } });
    let objects = |properties: Value, required: Value| {
        json!({
            "type": "array",
            "items": { "type": "object", "properties": properties, "required": required }
        })
    };
    let format = |mut props: Value| {
        let map = props.as_object_mut().expect("an object literal");
        map.insert("expr".into(), string());
        map.insert(
            "format".into(),
            json!({ "type": "string", "enum": ["number", "integer", "currency", "percent", "compact"] }),
        );
        for k in ["currency", "prefix", "suffix"] {
            map.insert(k.into(), string());
        }
        map.insert("decimals".into(), number());
        props
    };
    let input = |kinds: &[&str]| {
        json!({
            "name": string(),
            "label": string(),
            "kind": { "type": "string", "enum": kinds },
            "options": strings(),
            "min": number(),
            "max": number(),
            "step": number(),
            "unit": string(),
            "prefix": string(),
            "required": { "type": "boolean" },
            "placeholder": string()
        })
    };
    let blocks = || {
        objects(
            json!({
                "type": { "type": "string", "enum": PANEL_BLOCKS },
                "title": string(),
                "text": string(),
                "data": { "type": "object" }
            }),
            json!(["type"]),
        )
    };
    json!({
        "type": "object",
        "properties": {
            "widget_type": { "type": "string", "enum": WIDGET_TYPES },
            "id": { "type": "string", "description": "Optional stable slug. Reusing the same id in a later render_widget call replaces the earlier card in place." },
            "title": string(),
            "data": {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["area", "line"] },
                    "kpis": objects(
                        format(json!({ "label": string(), "value": string(), "delta": string() })),
                        json!(["label"])
                    ),
                    "series": objects(
                        json!({
                            "name": string(),
                            "points": objects(json!({ "x": string(), "y": number() }), json!(["x", "y"])),
                            "expr": string(),
                            "x": {
                                "type": "object",
                                "properties": { "from": string(), "to": string(), "step": string() }
                            }
                        }),
                        json!(["name"])
                    ),
                    "columns": objects(
                        format(json!({ "key": string(), "label": string() })),
                        json!(["key", "label"])
                    ),
                    "rows": { "type": "array", "items": { "type": "object" } },
                    "row_actions": objects(json!({ "id": string(), "label": string() }), json!(["id", "label"])),
                    "multi_select": { "type": "boolean" },
                    "detail_key": string(),
                    "controls": objects(input(&CONTROL_KINDS), json!(["name", "label", "kind"])),
                    "computed": objects(json!({ "name": string(), "expr": string() }), json!(["name", "expr"])),
                    "presets": objects(
                        json!({ "label": string(), "values": { "type": "object" } }),
                        json!(["label", "values"])
                    ),
                    "submit_label": string(),
                    "summary": string(),
                    "diff": string(),
                    "files": strings(),
                    "chips": objects(
                        json!({ "label": string(), "prompt": string(), "command": string() }),
                        json!(["label"])
                    ),
                    "panels": objects(
                        json!({ "label": string(), "text": string(), "blocks": blocks() }),
                        json!(["label"])
                    ),
                    "nodes": objects(
                        json!({
                            "id": string(),
                            "label": string(),
                            "title": string(),
                            "description": string(),
                            "specs": objects(json!({ "label": string(), "value": string() }), json!(["label", "value"])),
                            "ask": string(),
                            "x": number(),
                            "y": number()
                        }),
                        json!(["id", "label"])
                    ),
                    "edges": objects(
                        json!({ "from": string(), "to": string(), "label": string() }),
                        json!(["from", "to"])
                    ),
                    "questions": objects(
                        json!({
                            "prompt": string(),
                            "options": objects(json!({ "text": string(), "explanation": string() }), json!(["text"])),
                            "explanation": string()
                        }),
                        json!(["prompt", "options"])
                    ),
                    "steps": objects(
                        json!({
                            "title": string(),
                            "text": string(),
                            "blocks": blocks(),
                            "values": { "type": "object" }
                        }),
                        json!(["title"])
                    ),
                    "layout": { "type": "string", "enum": ["list", "grid"] },
                    "items": objects(
                        json!({
                            "title": string(),
                            "subtitle": string(),
                            "description": string(),
                            "image_url": string(),
                            "url": string(),
                            "badge": string()
                        }),
                        json!(["title"])
                    ),
                    "html": string(),
                    "svg": string(),
                    "height": number()
                }
            }
        },
        "required": ["widget_type", "data"]
    })
}

// ----- validation ----------------------------------------------------------------------------

type Check = Result<(), String>;

fn arr<'a>(v: &'a Value, at: &str, key: &str) -> Result<&'a Vec<Value>, String> {
    v.get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("`{at}.{key}` must be an array"))
}

/// An optional array: absent is fine, any other type is not.
fn opt_arr<'a>(v: &'a Value, at: &str, key: &str) -> Result<&'a [Value], String> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(a)) => Ok(a),
        Some(_) => Err(format!("`{at}.{key}` must be an array")),
    }
}

fn each_has(items: &[Value], what: &str, keys: &[&str]) -> Check {
    for (i, it) in items.iter().enumerate() {
        for k in keys {
            if it.get(*k).is_none() {
                return Err(format!("{what}[{i}] is missing `{k}`"));
            }
        }
    }
    Ok(())
}

fn text_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
}

fn identifier(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A form field or a control: `kind` and what that kind needs.
fn input(f: &Value, what: &str, kinds: &[&str]) -> Check {
    let kind = f.get("kind").and_then(Value::as_str).unwrap_or("");
    if !kinds.contains(&kind) {
        return Err(format!(
            "{what}.kind `{kind}` must be one of {}",
            kinds.join(", ")
        ));
    }
    if matches!(kind, "select" | "segmented") {
        let opts = f.get("options").and_then(Value::as_array);
        if opts.is_none_or(|o| o.is_empty() || !o.iter().all(Value::is_string)) {
            return Err(format!(
                "{what} with kind `{kind}` requires a non-empty string array `options`"
            ));
        }
    }
    if kind == "slider" {
        let bound = |k: &str| f.get(k).and_then(Value::as_f64);
        if !matches!((bound("min"), bound("max")), (Some(a), Some(b)) if a < b) {
            return Err(format!(
                "{what} with kind `slider` requires numbers `min` < `max`"
            ));
        }
    }
    Ok(())
}

/// `controls`, `computed` and `presets`.
fn reactive(data: &Value, at: &str) -> Check {
    let controls = opt_arr(data, at, "controls")?;
    each_has(controls, "controls", &["name", "label", "kind"])?;
    for (i, c) in controls.iter().enumerate() {
        let what = format!("controls[{i}]");
        if !c["name"].as_str().is_some_and(identifier) {
            return Err(format!(
                "{what}.name must be an identifier usable in expressions"
            ));
        }
        input(c, &what, &CONTROL_KINDS)?;
    }
    for (i, c) in opt_arr(data, at, "computed")?.iter().enumerate() {
        if !c["name"].as_str().is_some_and(identifier) || text_of(c, "expr").is_none() {
            return Err(format!(
                "computed[{i}] must be {{\"name\": <identifier>, \"expr\": <string>}}"
            ));
        }
    }
    for (i, p) in opt_arr(data, at, "presets")?.iter().enumerate() {
        if p.get("label").is_none() || !p["values"].is_object() {
            return Err(format!(
                "presets[{i}] must have `label` and an object `values`"
            ));
        }
    }
    Ok(())
}

/// The `kpis` and `series` of a chart (or the outputs of a calculator form).
fn outputs(data: &Value, at: &str) -> Check {
    let kpis = opt_arr(data, at, "kpis")?;
    if kpis.len() > 3 {
        return Err("at most 3 `kpis`".into());
    }
    each_has(kpis, "kpis", &["label"])?;
    for (i, k) in kpis.iter().enumerate() {
        if k.get("value").is_none() && text_of(k, "expr").is_none() {
            return Err(format!("kpis[{i}] needs `value` or `expr`"));
        }
    }
    let series = opt_arr(data, at, "series")?;
    each_has(series, "series", &["name"])?;
    for (si, s) in series.iter().enumerate() {
        if text_of(s, "expr").is_some() {
            let x = &s["x"];
            if !x.is_object() || x.get("from").is_none() || x.get("to").is_none() {
                return Err(format!(
                    "series[{si}] with `expr` needs `x`: {{\"from\", \"to\", \"step\"?}}"
                ));
            }
            continue;
        }
        let pts = s.get("points").and_then(Value::as_array).ok_or_else(|| {
            format!("series[{si}].points must be an array of {{\"x\", \"y\"}} objects")
        })?;
        for (pi, p) in pts.iter().enumerate() {
            let ok = p.is_object()
                && p.get("x").is_some()
                && p.get("y").and_then(Value::as_f64).is_some();
            if !ok {
                return Err(format!(
                    "series[{si}].points[{pi}] must be an object {{\"x\": <string|number>, \"y\": <number>}}"
                ));
            }
        }
    }
    Ok(())
}

fn metrics_chart(data: &Value, at: &str) -> Check {
    if data.get("series").is_none() && data.get("kpis").is_none() {
        return Err(format!("`{at}.series` must be an array"));
    }
    reactive(data, at)?;
    outputs(data, at)
}

fn data_table(data: &Value, at: &str) -> Check {
    each_has(arr(data, at, "columns")?, "columns", &["key", "label"])?;
    for (i, r) in arr(data, at, "rows")?.iter().enumerate() {
        if !r.is_object() {
            return Err(format!(
                "rows[{i}] must be an object keyed by column `key` (not an array)"
            ));
        }
    }
    if let Some(a) = data.get("row_actions").and_then(Value::as_array) {
        each_has(a, "row_actions", &["id", "label"])?;
    }
    if data.get("multi_select").is_some_and(|v| !v.is_boolean()) {
        return Err(format!("`{at}.multi_select` must be a boolean"));
    }
    if data.get("detail_key").is_some() && text_of(data, "detail_key").is_none() {
        return Err(format!("`{at}.detail_key` must be a non-empty string"));
    }
    reactive(data, at)
}

fn interactive_form(data: &Value) -> Check {
    let controls = arr(data, "data", "controls")?;
    if controls.is_empty() {
        return Err("`data.controls` must not be empty".into());
    }
    reactive(data, "data")?;
    outputs(data, "data")
}

/// Blocks of a panel or a step; `allowed` keeps the nesting shallow.
fn blocks(holder: &Value, at: &str, allowed: &[&str]) -> Check {
    for (i, b) in opt_arr(holder, at, "blocks")?.iter().enumerate() {
        let at = format!("{at}.blocks[{i}]");
        let kind = b.get("type").and_then(Value::as_str).unwrap_or("");
        if !allowed.contains(&kind) {
            return Err(format!(
                "{at}.type `{kind}` must be one of {}",
                allowed.join(", ")
            ));
        }
        if kind == "markdown" {
            if text_of(b, "text").is_none() {
                return Err(format!("{at} of type `markdown` needs `text`"));
            }
            continue;
        }
        let data = b
            .get("data")
            .filter(|d| d.is_object())
            .ok_or_else(|| format!("{at}.data must be an object"))?;
        let at = format!("{at}.data");
        match kind {
            "metrics_chart" => metrics_chart(data, &at)?,
            "data_table" => {
                if data.get("row_actions").is_some() {
                    return Err(format!(
                        "{at}.row_actions is only available on a top-level data_table"
                    ));
                }
                data_table(data, &at)?;
            }
            "interactive_diagram" => diagram(data, &at)?,
            "media_cards" => media::media_cards(data, &at)?,
            _ => stepper(data, &at)?,
        }
    }
    Ok(())
}

fn panels(data: &Value, min: usize, max: usize) -> Check {
    let panels = arr(data, "data", "panels")?;
    if panels.len() < min || panels.len() > max {
        return Err(format!("`data.panels` must have {min} to {max} entries"));
    }
    each_has(panels, "panels", &["label"])?;
    for (i, p) in panels.iter().enumerate() {
        if text_of(p, "text").is_none() && opt_arr(p, "panels", "blocks")?.is_empty() {
            return Err(format!("panels[{i}] needs `text` or `blocks`"));
        }
        blocks(p, &format!("panels[{i}]"), &PANEL_BLOCKS)?;
    }
    reactive(data, "data")
}

fn diagram(data: &Value, at: &str) -> Check {
    let nodes = arr(data, at, "nodes")?;
    if nodes.is_empty() || nodes.len() > MAX_NODES {
        return Err(format!("`{at}.nodes` must have 1 to {MAX_NODES} entries"));
    }
    let mut ids = HashSet::new();
    for (i, n) in nodes.iter().enumerate() {
        let (Some(id), Some(_)) = (text_of(n, "id"), text_of(n, "label")) else {
            return Err(format!("nodes[{i}] needs string `id` and `label`"));
        };
        if !ids.insert(id) {
            return Err(format!("nodes[{i}].id `{id}` is used twice"));
        }
    }
    for (i, e) in opt_arr(data, at, "edges")?.iter().enumerate() {
        for end in ["from", "to"] {
            if !e[end].as_str().is_some_and(|id| ids.contains(id)) {
                return Err(format!("edges[{i}].{end} must be the `id` of a node"));
            }
        }
    }
    Ok(())
}

fn quiz(data: &Value) -> Check {
    let questions = arr(data, "data", "questions")?;
    if questions.is_empty() {
        return Err("`data.questions` must not be empty".into());
    }
    for (i, q) in questions.iter().enumerate() {
        if text_of(q, "prompt").is_none() {
            return Err(format!("questions[{i}] is missing `prompt`"));
        }
        let options = q.get("options").and_then(Value::as_array);
        let Some(options) = options.filter(|o| o.len() >= 2) else {
            return Err(format!("questions[{i}].options needs at least 2 options"));
        };
        if !options
            .iter()
            .all(|o| o.is_string() || text_of(o, "text").is_some())
        {
            return Err(format!("questions[{i}].options entries need `text`"));
        }
        let index = |v: &Value| v.as_u64().is_some_and(|n| (n as usize) < options.len());
        let ok = match q.get("answer") {
            Some(Value::Array(a)) => !a.is_empty() && a.iter().all(index),
            Some(v) => index(v),
            None => false,
        };
        if !ok {
            return Err(format!(
                "questions[{i}].answer must be an option index (0-based) or an array of them"
            ));
        }
    }
    Ok(())
}

fn inline_sandbox(data: &Value, field: &str) -> Check {
    let raw = data
        .get(field)
        .or_else(|| data.get("content"))
        .and_then(Value::as_str)
        .ok_or_else(|| format!("`data.{field}` must be a non-empty string"))?;
    if raw.trim().is_empty() {
        return Err(format!("`data.{field}` must not be empty"));
    }
    if raw.len() > MAX_INLINE_BYTES {
        return Err(format!(
            "`data.{field}` exceeds maximum size of {MAX_INLINE_BYTES} bytes"
        ));
    }
    if let Some(h) = data.get("height")
        && !h.is_null()
    {
        let n = h
            .as_f64()
            .ok_or_else(|| "`data.height` must be a number between 80 and 900".to_string())?;
        if !n.is_finite() || !(80.0..=900.0).contains(&n) {
            return Err("`data.height` must be between 80 and 900".into());
        }
    }
    Ok(())
}

fn stepper(data: &Value, at: &str) -> Check {
    let steps = arr(data, at, "steps")?;
    if steps.is_empty() {
        return Err(format!("`{at}.steps` must not be empty"));
    }
    each_has(steps, "steps", &["title"])?;
    for (i, s) in steps.iter().enumerate() {
        if s.get("values").is_some_and(|v| !v.is_object()) {
            return Err(format!("steps[{i}].values must be an object"));
        }
        blocks(s, &format!("steps[{i}]"), &STEP_BLOCKS)?;
    }
    reactive(data, at)
}

/// Validates a widget so the model gets a precise error to fix instead of a broken card.
pub fn validate(args: &Value) -> Result<(&str, &Value), String> {
    let kind = args
        .get("widget_type")
        .and_then(Value::as_str)
        .ok_or("`widget_type` is required")?;
    if let Some(id) = args.get("id")
        && !id.is_null()
    {
        let s = id
            .as_str()
            .ok_or("`id` must be a non-empty string without whitespace")?;
        if s.is_empty() || s.len() > 80 || s.chars().any(char::is_whitespace) {
            return Err("`id` must be a non-empty slug (max 80 chars, no whitespace)".into());
        }
    }
    let data = args
        .get("data")
        .filter(|d| d.is_object())
        .ok_or("`data` must be an object")?;
    match kind {
        "metrics_chart" => metrics_chart(data, "data")?,
        "data_table" => data_table(data, "data")?,
        "interactive_form" => interactive_form(data)?,
        "columns" => panels(data, 2, 3)?,
        "tabs" => panels(data, 2, 8)?,
        "accordion" => panels(data, 1, 12)?,
        "interactive_diagram" => diagram(data, "data")?,
        "quiz" => quiz(data)?,
        "stepper" => stepper(data, "data")?,
        "inline_html" => inline_sandbox(data, "html")?,
        "inline_svg" => inline_sandbox(data, "svg")?,
        "media_cards" => media::media_cards(data, "data")?,
        "approval_diff" => {
            for k in ["summary", "diff"] {
                if !data.get(k).is_some_and(Value::is_string) {
                    return Err(format!("`data.{k}` must be a string"));
                }
            }
            if let Some(files) = data.get("files")
                && !files
                    .as_array()
                    .is_some_and(|a| a.iter().all(Value::is_string))
            {
                return Err("`data.files` must be an array of strings".into());
            }
        }
        "action_chips" => {
            let chips = arr(data, "data", "chips")?;
            if chips.is_empty() {
                return Err("`data.chips` must not be empty".into());
            }
            each_has(chips, "chips", &["label"])?;
        }
        other => {
            return Err(format!(
                "unknown widget_type `{other}` (use one of {})",
                WIDGET_TYPES.join(", ")
            ));
        }
    }
    Ok((kind, data))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widget(kind: &str, data: Value) -> Value {
        json!({ "widget_type": kind, "data": data })
    }

    #[test]
    fn accepts_every_primitive() {
        let panel = |label: &str| json!({ "label": label, "text": "t" });
        let ok = [
            widget(
                "metrics_chart",
                json!({"kpis":[{"label":"a","value":1}],"series":[{"name":"s","points":[]}]}),
            ),
            widget(
                "metrics_chart",
                json!({
                    "controls":[{"name":"r","label":"R","kind":"slider","min":0,"max":9}],
                    "computed":[{"name":"d","expr":"r*2"}],
                    "presets":[{"label":"High","values":{"r":9}}],
                    "kpis":[{"label":"a","expr":"d"}],
                    "series":[{"name":"s","expr":"r*x","x":{"from":"0","to":"10"}}]
                }),
            ),
            widget(
                "data_table",
                json!({"columns":[{"key":"k","label":"K"}],"rows":[{"k":1,"detail":"more"}],"row_actions":[{"id":"x","label":"X"}],"multi_select":true,"detail_key":"detail"}),
            ),
            widget(
                "interactive_form",
                json!({"controls":[{"name":"n","label":"N","kind":"text"},{"name":"t","label":"T","kind":"toggle"}]}),
            ),
            widget("approval_diff", json!({"summary":"s","diff":"-a\n+b"})),
            widget("action_chips", json!({"chips":[{"label":"Go"}]})),
            widget("columns", json!({"panels":[panel("a"), panel("b")]})),
            widget(
                "tabs",
                json!({"panels":[panel("a"), {"label":"b","blocks":[{"type":"markdown","text":"x"},{"type":"stepper","data":{"steps":[{"title":"1"}]}}]}]}),
            ),
            widget("accordion", json!({"panels":[panel("a")]})),
            widget(
                "interactive_diagram",
                json!({"nodes":[{"id":"a","label":"A"},{"id":"b","label":"B"}],"edges":[{"from":"a","to":"b"}]}),
            ),
            widget(
                "quiz",
                json!({"questions":[{"prompt":"?","options":["a",{"text":"b"}],"answer":[0,1]}]}),
            ),
            widget(
                "stepper",
                json!({"steps":[{"title":"1","values":{"n":1},"blocks":[{"type":"markdown","text":"{{ n }}"}]}]}),
            ),
        ];
        for w in &ok {
            assert!(validate(w).is_ok(), "{w}: {:?}", validate(w));
        }
    }

    #[test]
    fn explains_what_to_fix() {
        let columns = json!([{"key":"k","label":"K"}]);
        let bad = [
            (widget("nope", json!({})), "unknown widget_type"),
            (
                widget("metrics_chart", json!({"kpis":[{},{},{},{}]})),
                "at most 3",
            ),
            (
                widget("data_table", json!({"columns":[{"key":"k"}],"rows":[]})),
                "missing `label`",
            ),
            (
                widget("interactive_form", json!({"controls":[]})),
                "must not be empty",
            ),
            (
                widget(
                    "metrics_chart",
                    json!({"series":[{"name":"s","points":[11,3950]}]}),
                ),
                "must be an object",
            ),
            (
                widget("data_table", json!({"columns":columns,"rows":[["v"]]})),
                "must be an object keyed by column",
            ),
            (
                widget(
                    "interactive_form",
                    json!({"controls":[{"name":"n","label":"N","kind":"select"}]}),
                ),
                "requires a non-empty string array `options`",
            ),
            (
                widget(
                    "interactive_form",
                    json!({"controls":[{"name":"n","label":"N","kind":"slider","min":5,"max":1}]}),
                ),
                "`min` < `max`",
            ),
            (widget("approval_diff", json!({"summary":"s"})), "data.diff"),
            (
                json!({"widget_type":"action_chips"}),
                "`data` must be an object",
            ),
            (
                widget(
                    "data_table",
                    json!({"columns":columns,"rows":[],"multi_select":"yes"}),
                ),
                "`data.multi_select` must be a boolean",
            ),
            (
                widget(
                    "data_table",
                    json!({"columns":columns,"rows":[],"detail_key":""}),
                ),
                "`data.detail_key` must be a non-empty string",
            ),
            (
                widget("metrics_chart", json!({"series":[{"name":"s","expr":"x"}]})),
                "needs `x`",
            ),
            (
                widget(
                    "metrics_chart",
                    json!({"controls":[{"name":"a b","label":"A","kind":"number"}],"kpis":[]}),
                ),
                "identifier",
            ),
            (
                widget("columns", json!({"panels":[{"label":"a","text":"t"}]})),
                "2 to 3",
            ),
            (
                widget(
                    "accordion",
                    json!({"panels":[{"label":"a","blocks":[{"type":"quiz","data":{}}]}]}),
                ),
                "must be one of",
            ),
            (
                widget(
                    "accordion",
                    json!({"panels":[{"label":"a","blocks":[{"type":"data_table","data":{"columns":columns,"rows":[],"row_actions":[]}}]}]}),
                ),
                "top-level",
            ),
            (
                widget(
                    "interactive_diagram",
                    json!({"nodes":[{"id":"a","label":"A"}],"edges":[{"from":"a","to":"z"}]}),
                ),
                "id` of a node",
            ),
            (
                widget(
                    "quiz",
                    json!({"questions":[{"prompt":"?","options":["a","b"],"answer":2}]}),
                ),
                "option index",
            ),
            (widget("stepper", json!({"steps":[]})), "must not be empty"),
        ];
        for (w, msg) in &bad {
            let e = validate(w).unwrap_err();
            assert!(e.contains(msg), "{w}: {e}");
        }
    }

    #[test]
    fn the_policy_follows_the_preference() {
        assert!(policy(Visuals::Auto).unwrap().contains("render_widget"));
        assert!(policy(Visuals::Minimal).unwrap().contains("only when"));
        assert_eq!(policy(Visuals::Off), None);
    }

    #[test]
    fn widget_id_validation() {
        let valid = json!({"widget_type": "inline_html", "id": "breakout-game", "data": {"html": "<div>ok</div>"}});
        assert!(validate(&valid).is_ok());
        let empty =
            json!({"widget_type": "inline_html", "id": "", "data": {"html": "<div>ok</div>"}});
        assert!(validate(&empty).is_err());
        let spaces = json!({"widget_type": "inline_html", "id": "has space", "data": {"html": "<div>ok</div>"}});
        assert!(validate(&spaces).is_err());
    }

    #[test]
    fn inline_html_and_svg_validation() {
        assert!(validate(&widget("inline_html", json!({"html": "<div>hi</div>"}))).is_ok());
        assert!(
            validate(&widget(
                "inline_html",
                json!({"html": "<div>hi</div>", "height": 240})
            ))
            .is_ok()
        );
        assert!(
            validate(&widget(
                "inline_svg",
                json!({"svg": "<svg viewBox='0 0 10 10'></svg>"})
            ))
            .is_ok()
        );
        assert!(validate(&widget("inline_html", json!({"html": "   "}))).is_err());
        assert!(validate(&widget("inline_svg", json!({}))).is_err());
        assert!(
            validate(&widget(
                "inline_html",
                json!({"html": "<p>x</p>", "height": 20})
            ))
            .is_err()
        );
        assert!(
            validate(&widget(
                "inline_html",
                json!({"html": "<p>x</p>", "height": 2000})
            ))
            .is_err()
        );
    }

    #[test]
    fn description_specifies_currency_and_unit_placement() {
        assert!(DESCRIPTION.contains("342,000 元"));
        assert!(DESCRIPTION.contains("¥1,500"));
        assert!(DESCRIPTION.contains("consistent currency style"));
        let example = DESCRIPTION
            .lines()
            .find_map(|line| line.strip_prefix("Example calculator: "))
            .expect("example calculator line");
        let parsed: Value = serde_json::from_str(example).expect("valid example JSON");
        assert!(validate(&parsed).is_ok());
    }
}
