#!/usr/bin/env python3
"""Refresh everything after editing ROADMAP.md: validate, build roadmap.json,
render index.html with the new offline snapshot.

  python3 -I tools/roadmap/scripts/embed.py          # refresh
  python3 -I tools/roadmap/scripts/embed.py --check  # CI: valid and nothing stale
"""
import argparse
import importlib.util
import pathlib
import sys

_spec = importlib.util.spec_from_file_location("roadmap_core", pathlib.Path(__file__).resolve().parent / "roadmap_core.py")
core = importlib.util.module_from_spec(_spec)
sys.modules["roadmap_core"] = core
_spec.loader.exec_module(core)

_here = pathlib.Path(__file__).resolve().parent


def _load(name):
    spec = importlib.util.spec_from_file_location(name, _here / f"{name}.py")
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


def main(argv=None) -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--config")
    ap.add_argument("--check", action="store_true")
    a = ap.parse_args(argv)
    base = ["--config", a.config] if a.config else []
    chk = ["--check"] if a.check else []
    rc = _load("validate").main(base)
    if rc:
        return rc
    rc = _load("build").main(base + chk)
    if rc:
        return rc
    return _load("render").main(base + chk)


if __name__ == "__main__":
    sys.exit(main())
