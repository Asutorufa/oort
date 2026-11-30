/** Short model-written text where only `code` spans are worth formatting. */
export function Inline({ text }: { text: string }) {
  return (
    <>
      {text.split(/(`[^`]+`)/).map((part, i) => (part.length > 2 && part.startsWith("`") && part.endsWith("`") ? <code key={i} className="inline-code">{part.slice(1, -1)}</code> : part))}
    </>
  );
}
