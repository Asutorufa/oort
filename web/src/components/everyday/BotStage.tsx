import { useReducedMotion } from "motion/react";
import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { usePageShown, useVisible } from "../../hooks/useVisible";
import { clipOf, packFileUrl, type Clip, type PackManifest } from "../../lib/avatarPack";

interface Layer {
  url: string;
  file: string;
  video: boolean;
  loop: boolean;
}

/** How long one clip fades into the next (`.bot-stage-layer`). */
const FADE_MS = 250;

/**
 * A bot's figure (#328): the clip of its pack for what it is doing. The next clip is laid over the
 * last one once it can be drawn, so nothing flashes in between. It rests off screen and in a
 * hidden tab, and with reduced motion only the still picture is shown.
 */
export function BotStage({ id, version, manifest, clip, size }: { id: string; version: string | null | undefined; manifest: PackManifest; clip: Clip; size: number }) {
  const reduced = useReducedMotion() ?? false;
  const box = useRef<HTMLDivElement>(null);
  const visible = useVisible(box);
  const playing = usePageShown() && visible;
  const [broken, setBroken] = useState<ReadonlySet<string>>(new Set());
  // Other files: what did not play may do so now.
  useEffect(() => setBroken(new Set()), [manifest]);

  const shown = reduced ? null : clipOf(manifest, clip, broken);
  const file = shown?.file ?? manifest.anchor;
  const next: Layer = { url: packFileUrl(id, file, version), file, video: shown?.video ?? false, loop: shown?.loop ?? true };
  /** The layer in place; the wanted one is over it until it is there itself. */
  const [placed, setPlaced] = useState<Layer | null>(null);
  const [ready, setReady] = useState<string | null>(null);
  // Back to the clip in place before another one had replaced it: it is still there.
  const arrived = ready === next.url || placed?.url === next.url;
  useLayoutEffect(() => () => setReady(null), [next.url]);
  useEffect(() => {
    if (!arrived) return;
    const timer = setTimeout(() => setPlaced({ url: next.url, file: next.file, video: next.video, loop: next.loop }), FADE_MS);
    return () => clearTimeout(timer);
  }, [arrived, next.url, next.file, next.video, next.loop]);

  const layers = placed && placed.url !== next.url ? [placed, next] : [next];
  const color = manifest.background.startsWith("#") ? manifest.background : undefined;
  return (
    <div
      ref={box}
      className={`bot-stage ${manifest.background === "transparent" ? "" : "framed"}`}
      style={{ width: size, height: size, "--stage-bg": color } as CSSProperties}
      aria-hidden="true"
    >
      {layers.map((l) => (
        <Media
          key={l.url}
          layer={l}
          shown={l.url !== next.url || arrived}
          playing={playing}
          onReady={() => l.url === next.url && setReady(l.url)}
          onError={() => l.file !== manifest.anchor && setBroken((b) => new Set(b).add(l.file))}
        />
      ))}
    </div>
  );
}

function Media({ layer, shown, playing, onReady, onError }: { layer: Layer; shown: boolean; playing: boolean; onReady: () => void; onError: () => void }) {
  const video = useRef<HTMLVideoElement>(null);
  useEffect(() => {
    const v = video.current;
    if (!v) return;
    // One that plays once stays at its end.
    if (playing && !v.ended) void v.play().catch(() => {});
    else v.pause();
  }, [playing]);
  const className = `bot-stage-layer ${shown ? "shown" : ""}`;
  if (!layer.video) return <img className={className} src={layer.url} alt="" draggable={false} onLoad={onReady} onError={onError} />;
  return <video ref={video} className={className} src={layer.url} loop={layer.loop} muted playsInline disablePictureInPicture preload="auto" onLoadedData={onReady} onError={onError} />;
}
