#!/usr/bin/env python3
"""Render roadmap.json + a theme into a self-contained index.html.

  python3 -I tools/roadmap/scripts/render.py [--config C] [--theme NAME] [--model M] [--out F] [--check]

The page embeds the model as its offline snapshot and, when served over
HTTP, prefers the live model at config.live_model_url. No network fonts.
"""
from __future__ import annotations

import argparse
import html
import json
import importlib.util
import pathlib
import sys

_spec = importlib.util.spec_from_file_location("roadmap_core", pathlib.Path(__file__).resolve().parent / "roadmap_core.py")
core = importlib.util.module_from_spec(_spec)
sys.modules["roadmap_core"] = core
_spec.loader.exec_module(core)


def render(cfg, model_text: str, theme: str | None = None) -> str:
    model = json.loads(model_text)
    tpl = cfg.p("template").read_text(encoding="utf-8")
    theme = theme or cfg.get("theme", "laser-scope")
    css = (cfg.p("themes_dir") / f"{theme}.css").read_text(encoding="utf-8")
    page_cfg = {"live_model_url": cfg.get("live_model_url"), "meta_display": cfg.get("meta_display", []),
                "page_title": cfg.get("page_title")}
    title = cfg.get("page_title") or model.get("title") or "Roadmap"
    vis = (model.get("vision") or {}).get("statement_html", "")
    desc = core.Inline.plain(core.re.sub(r"<[^>]+>", "", vis))[:300] or f"{title} roadmap"
    j = lambda o: json.dumps(o, ensure_ascii=False, sort_keys=True).replace("<", "\\u003c")
    out = (tpl.replace("{{TITLE}}", html.escape(title))
              .replace("{{DESCRIPTION}}", html.escape(desc))
              .replace("/*{{THEME_CSS}}*/", css.strip())
              .replace("{{MODEL_JSON}}", j(model))
              .replace("{{CONFIG_JSON}}", j(page_cfg)))
    return out


def main(argv=None) -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--config")
    ap.add_argument("--theme")
    ap.add_argument("--model", help="model json (default: config model_out)")
    ap.add_argument("--out", help="output html (default: config html_out)")
    ap.add_argument("--check", action="store_true", help="exit 1 if the html is stale")
    a = ap.parse_args(argv)
    cfg = core.load_config(a.config)
    mp = pathlib.Path(a.model).resolve() if a.model else cfg.p("model_out")
    out = pathlib.Path(a.out).resolve() if a.out else cfg.p("html_out")
    page = render(cfg, mp.read_text(encoding="utf-8"), a.theme)
    if a.check:
        cur = out.read_text(encoding="utf-8") if out.exists() else ""
        if cur != page:
            print(f"{out.name} is stale: run tools/roadmap/scripts/embed.py")
            return 1
        print(f"{out.name} up to date")
        return 0
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(page, encoding="utf-8")
    print(f"wrote {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
