import { lazy, memo, Suspense, useState, type ComponentType } from "react";

type Props = { text: string; streaming?: boolean };

// The Markdown renderer (with highlight.js grammars) is its own chunk. It is fetched as soon
// as the app starts, alongside the history; text is shown plainly if it is not there yet.
let loaded: ComponentType<Props> | null = null;
const load = () =>
  import("./Markdown").then((m) => {
    loaded = m.default;
    return m;
  });
// A failure here is not final: the first message asks again.
load().catch(() => {});
const Deferred = lazy(load);

/** Memoized: finished text is not parsed again when something around it changes. */
export const Markdown = memo(function Markdown({ text, streaming }: Props) {
  // Once the chunk is here it is used directly: `lazy` would still show the fallback first, and
  // React keeps a fallback up for a moment. Fixed per instance, so nothing remounts.
  const [Ready] = useState(() => loaded);
  if (Ready) return <Ready text={text} streaming={streaming} />;
  return (
    <Suspense fallback={<div className="plain">{text}</div>}>
      <Deferred text={text} streaming={streaming} />
    </Suspense>
  );
});
