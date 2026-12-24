"""Refreshes the bundled models.dev catalog (`crates/catalog/data/models-dev.json.gz`).

Leaves the file alone when nothing changed or the answer does not look like a catalog.
`--summary FILE` writes what changed, as Markdown for a pull request.
"""

import argparse
import gzip
import json
import sys
import urllib.request
from pathlib import Path

URL = "https://models.dev/api.json"
FILE = Path(__file__).resolve().parent.parent / "crates/catalog/data/models-dev.json.gz"
MAX_BYTES = 64 * 1024 * 1024
# Fewer models than this part of the last snapshot: rather a broken answer than an update.
MIN_KEPT = 0.8
MAX_LISTED = 40


def fetch() -> bytes:
    request = urllib.request.Request(URL, headers={"User-Agent": "catalog-update"})
    with urllib.request.urlopen(request, timeout=60) as response:
        data = response.read(MAX_BYTES + 1)
    if len(data) > MAX_BYTES:
        sys.exit("the answer is too large")
    return data


def models(catalog: dict) -> dict:
    return {f"{p}/{m}": v for p, entry in catalog.items() for m, v in entry["models"].items()}


def section(title: str, names: set) -> str:
    """A folded list. The names are upstream's: in code spans they cannot link or mention."""
    if not names:
        return ""
    lines = [f"- `{n.replace('`', '')}`" for n in sorted(names)[:MAX_LISTED]]
    if len(names) > MAX_LISTED:
        lines.append(f"- and {len(names) - MAX_LISTED} more")
    body = "\n".join(lines)
    return f"\n<details><summary>{title}: {len(names)}</summary>\n\n{body}\n\n</details>\n"


def summary(old: dict, new: dict) -> str:
    before, after = models(old), models(new)
    changed = {n for n in before.keys() & after.keys() if before[n] != after[n]}
    return f"{len(new)} providers, {len(after)} models.\n" + "".join(
        section(title, names)
        for title, names in [
            ("New providers", new.keys() - old.keys()),
            ("Removed providers", old.keys() - new.keys()),
            ("New models", after.keys() - before.keys()),
            ("Removed models", before.keys() - after.keys()),
            ("Changed models", changed),
        ]
    )


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--summary", type=Path)
    args = parser.parse_args()

    data = fetch()
    old, new = json.loads(gzip.decompress(FILE.read_bytes())), json.loads(data)
    if old == new:
        print("nothing changed")
        return
    if len(models(new)) < MIN_KEPT * len(models(old)):
        sys.exit(f"only {len(models(new))} models, {len(models(old))} before: not taken")
    text = summary(old, new)
    # No timestamp, so that the same catalog gives the same file.
    FILE.write_bytes(gzip.compress(data, 9, mtime=0))
    if args.summary:
        args.summary.write_text(text)
    print(text)


if __name__ == "__main__":
    main()
