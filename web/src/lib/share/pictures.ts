/** Pictures of other sites for something that is drawn to be shared. */
import { share } from "../../api/share";

const LOAD_MS = 10_000;
const known = new Map<string, Promise<string | null>>();

/** Sites that allow it are read here, for what the server cannot reach. */
async function direct(url: string): Promise<string | null> {
  const res = await fetch(url, { referrerPolicy: "no-referrer", signal: AbortSignal.timeout(LOAD_MS) });
  const blob = await res.blob();
  if (!res.ok || !blob.type.startsWith("image/")) return null;
  return new Promise((ok, no) => {
    const r = new FileReader();
    r.onload = () => ok(r.result as string);
    r.onerror = () => no(r.error);
    r.readAsDataURL(blob);
  });
}

/** The picture at `url` as a data URL: a browser may show most pictures of other sites, but not copy them. */
export function portablePicture(url: string): Promise<string | null> {
  let found = known.get(url);
  if (!found) {
    found = share
      .picture(url)
      .catch(() => null)
      .then((data) => data ?? direct(url).catch(() => null))
      .then((data) => {
        if (!data) known.delete(url);
        return data;
      });
    if (known.size >= 48) known.clear();
    known.set(url, found);
  }
  return found;
}
