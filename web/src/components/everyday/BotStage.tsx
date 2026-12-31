import { useReducedMotion } from "motion/react";
import { useCallback, useEffect, useRef, useState, type CSSProperties } from "react";
import { usePageShown, useVisible } from "../../hooks/useVisible";
import { clipOf, packFileUrl, type Clip, type PackManifest } from "../../lib/avatarPack";

interface Layer {
  url: string;
  /** `null`: the still picture. */
  file: string | null;
  video: boolean;
  loop: boolean;
}

/**
 * What a stage that just went away showed, by bot and version. A turn gets a new row when its first
 * message is stored; the stage in it goes on from there.
 */
const last = new Map<string, { layer: Layer; at: number }>();
const RESUME_MS = 1000;

/** How long one clip fades into the next (`.bot-stage-layer`). */
const FADE_MS = 250;

export interface BotStageProps {
  id: string;
  version: string | null | undefined;
  /** `null`: not known yet, so the still picture is shown. */
  manifest: PackManifest | null;
  /** `null`: the still picture. */
  clip: Clip | null;
  size: number;
  /** A disc like the other avatars, instead of a rounded square. */
  round?: boolean;
  /** Not even the still picture can be shown. */
  onFail?: () => void;
}

/**
 * A bot's figure (#328): the clip of its pack for what it is doing. The next clip fades in over the
 * last one once it can be drawn, and only then does that one fade out, so nothing flashes in
 * between. It rests off screen and in a hidden tab, and with reduced motion only the still picture
 * is shown.
 */
export function BotStage({ id, version, manifest, clip, size, round, onFail }: BotStageProps) {
  const reduced = useReducedMotion() ?? false;
  const box = useRef<HTMLDivElement>(null);
  const visible = useVisible(box);
  const playing = usePageShown() && visible;
  const [broken, setBroken] = useState<ReadonlySet<string>>(new Set());
  // Other files: what did not play may do so now.
  useEffect(() => setBroken(new Set()), [manifest]);

  const shown = reduced || !clip || !manifest ? null : clipOf(manifest, clip, broken);
  const url = packFileUrl(id, shown?.file ?? "anchor", version);
  const file = shown?.file ?? null;
  const video = shown?.video ?? false;
  const loop = shown?.loop ?? true;
  const next: Layer = { url, file, video, loop };
  // The still picture is there from the start, under the first clip.
  const key = `${id}|${version}`;
  const [placed, setPlaced] = useState<Layer>(() => {
    const before = last.get(key);
    if (before && !reduced && Date.now() - before.at < RESUME_MS) return before.layer;
    return { url: packFileUrl(id, "anchor", version), file: null, video: false, loop: true };
  });
  const [leaving, setLeaving] = useState<Layer | null>(null);
  /** The layers there now that can be drawn. */
  const [ready, setReady] = useState<ReadonlySet<string>>(new Set());
  const mark = useCallback((of: string, there: boolean) => {
    setReady((all) => {
      if (all.has(of) === there) return all;
      const now = new Set(all);
      if (there) now.add(of);
      else now.delete(of);
      return now;
    });
  }, []);

  const arrived = placed.url === url || ready.has(url);
  useEffect(() => {
    if (!arrived || placed.url === url) return;
    const timer = setTimeout(() => {
      setLeaving(placed);
      setPlaced({ url, file, video, loop });
    }, FADE_MS);
    return () => clearTimeout(timer);
  }, [arrived, placed, url, file, video, loop]);
  useEffect(() => {
    if (!leaving) return;
    const timer = setTimeout(() => setLeaving(null), FADE_MS);
    return () => clearTimeout(timer);
  }, [leaving]);

  const current = useRef(placed);
  current.current = arrived ? next : placed;
  useEffect(() => () => void last.set(key, { layer: current.current, at: Date.now() }), [key]);

  const layers = [{ layer: next, on: arrived, z: 2 }];
  if (placed.url !== url) layers.push({ layer: placed, on: true, z: 1 });
  if (leaving && layers.every((l) => l.layer.url !== leaving.url)) layers.push({ layer: leaving, on: false, z: 0 });
  // Stacked by `z` and never moved in the page: a video that is moved stops.
  layers.sort((a, b) => (a.layer.url < b.layer.url ? -1 : 1));

  const background = manifest?.background ?? "transparent";
  return (
    <div
      ref={box}
      className={`bot-stage ${background === "transparent" ? "" : "framed"} ${round ? "round" : ""}`}
      style={{ width: size, height: size, "--stage-bg": background.startsWith("#") ? background : undefined } as CSSProperties}
      aria-hidden="true"
    >
      {layers.map(({ layer, on, z }) => (
        <Media
          key={layer.url}
          layer={layer}
          on={on}
          z={z}
          playing={playing}
          mark={mark}
          onError={() => {
            const { file: bad } = layer;
            if (bad) setBroken((b) => new Set(b).add(bad));
            else onFail?.();
          }}
        />
      ))}
    </div>
  );
}

function Media({ layer, on, z, playing, mark, onError }: { layer: Layer; on: boolean; z: number; playing: boolean; mark: (url: string, there: boolean) => void; onError: () => void }) {
  const { url, loop } = layer;
  const video = useRef<HTMLVideoElement>(null);
  useEffect(() => {
    const v = video.current;
    if (!v) return;
    // One that plays once stays at its end.
    if (playing && !v.ended) void v.play().catch(() => {});
    else v.pause();
  }, [playing]);
  useEffect(() => () => mark(url, false), [mark, url]);
  const className = `bot-stage-layer ${on ? "shown" : ""}`;
  const style = { zIndex: z };
  const onReady = () => mark(url, true);
  if (!layer.video) return <img className={className} style={style} src={url} alt="" draggable={false} onLoad={onReady} onError={onError} />;
  return <video ref={video} className={className} style={style} src={url} loop={loop} muted playsInline disablePictureInPicture preload="auto" onLoadedData={onReady} onError={onError} />;
}
