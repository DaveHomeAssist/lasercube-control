#!/usr/bin/env python3
"""Build the roadmap model: ROADMAP.md → roadmap.json (refuses on errors).

  python3 -I tools/roadmap/scripts/build.py [--config C] [--check]
"""
import argparse
import importlib.util
import pathlib
import sys

_spec = importlib.util.spec_from_file_location("roadmap_core", pathlib.Path(__file__).resolve().parent / "roadmap_core.py")
core = importlib.util.module_from_spec(_spec)
sys.modules["roadmap_core"] = core
_spec.loader.exec_module(core)


def main(argv=None) -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--config")
    ap.add_argument("--check", action="store_true", help="exit 1 if roadmap.json is stale")
    a = ap.parse_args(argv)
    cfg = core.load_config(a.config)
    model, issues = core.load(cfg)
    errors = [i for i in issues if i.level == "error"]
    if errors:
        for i in errors:
            print(i)
        print("build refused: fix the errors above (validate.py shows warnings too)")
        return 1
    out = cfg.p("model_out")
    data = core.model_json(model)
    if a.check:
        cur = out.read_text(encoding="utf-8") if out.exists() else ""
        if cur != data:
            print(f"{out.name} is stale: run tools/roadmap/scripts/embed.py")
            return 1
        print(f"{out.name} up to date")
        return 0
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(data, encoding="utf-8")
    print(f"wrote {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
