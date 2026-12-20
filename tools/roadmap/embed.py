#!/usr/bin/env python3
"""Embed ROADMAP.md into docs/roadmap/index.html as the offline snapshot.

The page fetches the live ../../ROADMAP.md when served over HTTP and falls
back to this snapshot (file://, or a host that does not serve the repo root).

  python3 -I tools/roadmap/embed.py          # refresh the snapshot
  python3 -I tools/roadmap/embed.py --check  # exit 1 if the snapshot is stale
"""
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
SRC = ROOT / "ROADMAP.md"
PAGE = ROOT / "docs" / "roadmap" / "index.html"
BEGIN, END = "<!-- ROADMAP:BEGIN -->", "<!-- ROADMAP:END -->"


def render() -> str:
    md = SRC.read_text(encoding="utf-8")
    if "</script" in md.lower():
        sys.exit("ROADMAP.md contains '</script', which would end the embed block")
    page = PAGE.read_text(encoding="utf-8")
    head, rest = page.split(BEGIN, 1)
    _, tail = rest.split(END, 1)
    return f"{head}{BEGIN}\n{md.rstrip()}\n{END}{tail}"


def main() -> int:
    new = render()
    if "--check" in sys.argv[1:]:
        if new != PAGE.read_text(encoding="utf-8"):
            print("docs/roadmap/index.html snapshot is stale: run python3 -I tools/roadmap/embed.py")
            return 1
        print("roadmap snapshot up to date")
        return 0
    PAGE.write_text(new, encoding="utf-8")
    print(f"embedded {SRC.name} into {PAGE.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
