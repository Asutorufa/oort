import { useReducedMotion } from "motion/react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { presets } from "../../../api";
import type { SessionBot } from "../../../api/types";
import { useI18n } from "../../../i18n";
import { token, useTheme } from "../../../theme/ThemeProvider";
import { checkHotspots, velocity, type Hotspot, type PointerAt, type ToScene } from "./bridge";
import { castImage, castOf, type Cast } from "./cast";
import { loadScene } from "./page";
import { useScenePreference } from "./preference";
import { pickScene, sceneFor, type BuiltinId, type Scene, type ScenePreference } from "./scenes";
import { useScenes } from "./usePluginScenes";

/** A scene nobody saw for this long is taken down; until then it only pauses and keeps its state. */
const UNLOAD_MS = 60_000;

interface Props {
  /** The bot the chat is with. */
  bot?: SessionBot;
  /** The chat is on screen, not behind the settings or another view. */
  visible: boolean;
  /** Something waits for the user's decision. */
  pending: boolean;
  busy: boolean;
  /** Goes up with each message the user sends. */
  sent: number;
}

/**
 * The chosen chat scene (#309) over the thread and the composer. It never takes the pointer, so
 * what lies below it is what a click reaches. That is why it goes away while something waits for
 * approval: nothing may be drawn over that. The app decides all of this; `pause` is only a hint.
 */
export function ChatSceneOverlay({ bot, visible, pending, busy, sent }: Props) {
  const reduced = useReducedMotion();
  const preference = sceneFor(bot?.chat_scene, useScenePreference());
  const [hidden, setHidden] = useState(document.hidden);
  useEffect(() => {
    const update = () => setHidden(document.hidden);
    document.addEventListener("visibilitychange", update);
    return () => document.removeEventListener("visibilitychange", update);
  }, []);
  const paused = hidden || !visible;
  const [away, setAway] = useState(paused);
  useEffect(() => {
    if (!paused) return setAway(false);
    const timer = window.setTimeout(() => setAway(true), UNLOAD_MS);
    return () => window.clearTimeout(timer);
  }, [paused]);

  if (preference === "off" || reduced || pending || away) return null;
  const stage = { paused, busy, sent };
  return preference === "own" ? bot && <Own bot={bot} {...stage} /> : <Chosen preference={preference} {...stage} />;
}

interface StageProps {
  paused: boolean;
  busy: boolean;
  sent: number;
}

/** The scene that is about the bot: the page it made, else the one every bot has. */
function Own({ bot, ...stage }: { bot: SessionBot } & StageProps) {
  const made = bot.scene_page;
  const scene = useMemo((): Scene => ({ id: "own", page: made === undefined ? undefined : { url: presets.sceneUrl(bot.id, made), name: "own" } }), [bot.id, made]);
  // A session is read again and again; its bot is mostly the same.
  const { id, name, display_name, avatar_kind, avatar_ref } = bot;
  const [cast, setCast] = useState<Cast | null>(null);
  useEffect(() => {
    let active = true;
    const who = { id, name, display_name, avatar_kind, avatar_ref };
    void castImage(who).then((image) => active && setCast({ ...castOf(who), ...(image && { image }) }));
    return () => {
      active = false;
    };
  }, [id, name, display_name, avatar_kind, avatar_ref]);
  return cast && <Stage key={made} scene={scene} cast={cast} {...stage} />;
}

function Chosen({ preference, ...stage }: { preference: ScenePreference } & StageProps) {
  const { scenes, version } = useScenes();
  const scene = scenes && pickScene(preference, new Date(), scenes);
  return scene && <Stage key={scene.page ? `${scene.id} ${version}` : scene.id} scene={scene} {...stage} />;
}

function Stage({ scene, cast, paused, busy, sent }: { scene: Scene; cast?: Cast } & StageProps) {
  const { locale } = useI18n();
  const { mode, theme, surface } = useTheme();
  const root = useRef<HTMLDivElement>(null);
  const frame = useRef<HTMLIFrameElement>(null);
  const stage = useRef({ w: 0, h: 0 });
  const [html, setHtml] = useState<string | null>(null);
  const [ready, setReady] = useState(false);
  const [hotspots, setHotspots] = useState<Hotspot[]>([]);

  useEffect(() => {
    if (scene.page) return;
    let active = true;
    // Decoration: without it the chat is as before.
    loadScene(scene.id as BuiltinId | "own").then((page) => active && setHtml(page), () => {});
    return () => {
      active = false;
    };
  }, [scene]);

  // An opaque origin can only be addressed as `*`; the window is the frame's own.
  const post = useCallback((message: ToScene) => frame.current?.contentWindow?.postMessage(message, "*"), []);

  useEffect(() => {
    const onMessage = (e: MessageEvent) => {
      if (!frame.current || e.source !== frame.current.contentWindow) return;
      const data = e.data as { type?: unknown; items?: unknown } | null;
      if (data?.type === "ready") setReady(true);
      else if (data?.type === "hotspots") setHotspots(checkHotspots(data.items, stage.current));
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, []);

  useEffect(() => {
    const body = root.current?.parentElement;
    const wrap = body?.querySelector<HTMLElement>(":scope > .dock-wrap");
    const dock = wrap?.querySelector<HTMLElement>(":scope > .dock");
    if (!ready || !body || !wrap || !dock) return;
    const send = () => {
      const at = body.getBoundingClientRect();
      const box = dock.getBoundingClientRect();
      const top = Math.min(wrap.getBoundingClientRect().top, box.top);
      stage.current = { w: at.width, h: at.height };
      post({
        type: "layout",
        stage: stage.current,
        dock: { x: box.left - at.left, y: top - at.top, w: box.width, h: box.bottom - top, radius: parseFloat(getComputedStyle(dock).borderTopLeftRadius) || 0 },
        theme: { mode, accent: token("--accent", mode, theme), bgCanvas: token("--bg-canvas", mode, theme), bgElevated: token("--bg-elevated", mode, theme) },
        lang: locale,
        ...(cast && { bot: cast }),
      });
    };
    // Once the colors of a new theme are in place; the observer also calls it at the start.
    const raf = requestAnimationFrame(send);
    const sizes = new ResizeObserver(send);
    for (const el of [body, wrap, dock]) sizes.observe(el, { box: "border-box" });
    return () => {
      cancelAnimationFrame(raf);
      sizes.disconnect();
    };
  }, [ready, post, mode, theme, surface, locale, cast]);

  useEffect(() => {
    if (ready) post({ type: "pause", paused });
  }, [ready, paused, post]);

  // Watched from outside, so that scrolling, selecting and clicking stay as they are.
  useEffect(() => {
    const body = root.current?.parentElement;
    if (!ready || paused || !body) return;
    let last: PointerAt | null = null;
    let raf = 0;
    let latest: PointerEvent | null = null;
    const flush = () => {
      raf = 0;
      if (!latest) return;
      const box = body.getBoundingClientRect();
      const at = { x: latest.clientX - box.left, y: latest.clientY - box.top, time: latest.timeStamp };
      post({ type: "pointer", x: at.x, y: at.y, ...velocity(last, at), down: (latest.buttons & 1) === 1 });
      last = at;
    };
    const onMove = (e: PointerEvent) => {
      // A finger moves to scroll.
      if (e.pointerType === "touch") return;
      latest = e;
      raf ||= requestAnimationFrame(flush);
    };
    body.addEventListener("pointermove", onMove, { passive: true });
    return () => {
      body.removeEventListener("pointermove", onMove);
      cancelAnimationFrame(raf);
    };
  }, [ready, paused, post]);

  const before = useRef({ busy, sent });
  useEffect(() => {
    const was = before.current;
    before.current = { busy, sent };
    if (!ready) return;
    if (sent > was.sent) post({ type: "event", kind: "message_sent" });
    if (was.busy && !busy) post({ type: "event", kind: "turn_done" });
  }, [ready, busy, sent, post]);

  return (
    <div ref={root} className="chat-scene">
      {/* `inert`: a page in a frame can take the focus, and would then get what is typed. */}
      {(scene.page || html !== null) && (
        <iframe ref={frame} inert className={ready ? "ready" : undefined} title={scene.page?.name ?? scene.id} aria-hidden="true" tabIndex={-1} sandbox="allow-scripts" referrerPolicy="no-referrer" {...(scene.page ? { src: scene.page.url } : { srcDoc: html! })} />
      )}
      {hotspots.map((h) => (
        <button
          key={h.id}
          type="button"
          aria-label={h.label}
          title={h.label}
          style={{ left: h.x, top: h.y, width: h.w, height: h.h, cursor: h.cursor }}
          onClick={(e) => {
            const box = root.current?.getBoundingClientRect();
            // A key press has no position: the middle then.
            const pointed = e.detail > 0 && box;
            post({ type: "hotspot_click", id: h.id, x: pointed ? e.clientX - box.left : h.x + h.w / 2, y: pointed ? e.clientY - box.top : h.y + h.h / 2 });
          }}
          onWheel={(e) => root.current?.parentElement?.querySelector(":scope > .thread")?.scrollBy({ top: e.deltaY })}
        />
      ))}
    </div>
  );
}
