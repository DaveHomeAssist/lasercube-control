#!/usr/bin/env python3
"""Validate ROADMAP.md against the roadmap-builder rules.

  python3 -I tools/roadmap/scripts/validate.py                 # repo roadmap
  python3 -I tools/roadmap/scripts/validate.py F.md            # another file (or --source F.md)
  --verify-refs  also check every cited commit exists and that 'Last updated'
                 is not older than the last commit to the file (needs full git history)
  --strict       warnings fail too
  --json         machine-readable result

Exit 0 when valid, 1 on errors (or warnings with --strict), 2 on bad input.
"""
import argparse
import json
import importlib.util
import pathlib
import sys

_spec = importlib.util.spec_from_file_location("roadmap_core", pathlib.Path(__file__).resolve().parent / "roadmap_core.py")
core = importlib.util.module_from_spec(_spec)
sys.modules["roadmap_core"] = core
_spec.loader.exec_module(core)


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("file", nargs="?", help="roadmap file (default: configured source)")
    ap.add_argument("--config")
    ap.add_argument("--source", help="validate this file instead of the configured source")
    ap.add_argument("--verify-refs", action="store_true")
    ap.add_argument("--strict", action="store_true")
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args(argv)
    cfg = core.load_config(a.config)
    src = a.file or a.source
    path = pathlib.Path(src).resolve() if src else cfg.p("source")
    try:
        text = path.read_text(encoding="utf-8")
    except OSError as e:
        print(f"cannot read {path}: {e}", file=sys.stderr)
        return 2
    model, issues = core.load(cfg, text, a.verify_refs, source=path)
    errors = [i for i in issues if i.level == "error"]
    warns = [i for i in issues if i.level == "warning"]
    ok = not errors and not (a.strict and warns)
    if a.json:
        print(json.dumps({"valid": ok, "errors": sorted({i.code for i in errors}), "warnings": sorted({i.code for i in warns}),
                          "issues": [vars(i) for i in issues],
                          "progress": {r["version"]: r["progress"] for r in model["releases"]}}, ensure_ascii=False, indent=1))
    else:
        for i in sorted(issues, key=lambda x: (x.level != "error", x.line)):
            print(i)
        for r in model["releases"]:
            p = r["progress"]
            print(f"release {r['version']:6} {r['status']} {r['status_label']:24} {p['closed']}/{p['total']} verified, {p['landed']} landed")
        print(f"{path.name}: {'valid' if ok else 'INVALID'} ({len(errors)} errors, {len(warns)} warnings)")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
