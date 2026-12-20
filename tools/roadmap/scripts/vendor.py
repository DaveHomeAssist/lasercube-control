#!/usr/bin/env python3
"""Copy roadmap-builder into another repository so the saved skill can run it.

  python3 -I tools/roadmap/scripts/vendor.py --to ~/Code/other-repo \
      [--repo-url https://github.com/owner/name] [--branch main] [--theme plain] [--force]

Writes <repo>/tools/roadmap/ (scripts, schema, templates, themes, evals,
SKILL.md) and a fresh roadmap.config.json pointing at <repo>/ROADMAP.md and
<repo>/docs/roadmap/. Copies templates/ROADMAP.md to <repo>/ROADMAP.md only
when that file does not exist. Refuses to overwrite an existing
tools/roadmap/ unless --force. Standard library only; nothing is downloaded.
"""
from __future__ import annotations

import argparse
import json
import pathlib
import shutil
import sys

TOOL = pathlib.Path(__file__).resolve().parent.parent
PARTS = ["SKILL.md", "scripts", "schema", "templates", "themes", "evals"]


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--to", required=True, help="target repository root")
    ap.add_argument("--repo-url", default="", help="https URL used for commit and file links")
    ap.add_argument("--branch", default="main")
    ap.add_argument("--theme", default="plain", help="laser-scope, plain or dark")
    ap.add_argument("--force", action="store_true", help="replace an existing tools/roadmap/")
    a = ap.parse_args(argv)
    repo = pathlib.Path(a.to).expanduser().resolve()
    if not repo.is_dir():
        print(f"{repo} is not a directory", file=sys.stderr)
        return 2
    dest = repo / "tools" / "roadmap"
    if dest.resolve() == TOOL:
        print("target is this tool's own repository; nothing to do", file=sys.stderr)
        return 2
    if dest.exists() and not a.force:
        print(f"{dest} exists; pass --force to replace it", file=sys.stderr)
        return 1
    if not (TOOL / "themes" / f"{a.theme}.css").exists():
        print(f"unknown theme '{a.theme}'", file=sys.stderr)
        return 2
    ignore = shutil.ignore_patterns("__pycache__", "*.pyc")
    dest.mkdir(parents=True, exist_ok=True)
    for part in PARTS:
        src, out = TOOL / part, dest / part
        if out.exists() and out.is_dir():
            shutil.rmtree(out)
        if src.is_dir():
            shutil.copytree(src, out, ignore=ignore)
        else:
            shutil.copy2(src, out)
    cfg = json.loads((TOOL / "roadmap.config.json").read_text(encoding="utf-8"))
    cfg.update({"repo_root": "../..", "source": "../../ROADMAP.md",
                "model_out": "../../docs/roadmap/roadmap.json", "html_out": "../../docs/roadmap/index.html",
                "theme": a.theme, "repo_url": a.repo_url, "branch": a.branch})
    (dest / "roadmap.config.json").write_text(json.dumps(cfg, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    created = []
    if not (repo / "ROADMAP.md").exists():
        shutil.copy2(TOOL / "templates" / "ROADMAP.md", repo / "ROADMAP.md")
        created.append("ROADMAP.md (from the template)")
    print(f"vendored roadmap-builder into {dest}")
    for c in created:
        print(f"created {c}")
    print("next: edit ROADMAP.md, then run python3 -I tools/roadmap/scripts/embed.py")
    return 0


if __name__ == "__main__":
    sys.exit(main())
