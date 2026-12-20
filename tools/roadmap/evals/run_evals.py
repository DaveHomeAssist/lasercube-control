#!/usr/bin/env python3
"""Run the roadmap-builder evals: each cases/NAME.md is validated and compared
with expected/NAME.json.

Expected keys (all optional): valid, errors (exact set of codes), warnings
(exact set), error_count, progress ({version: {closed, landed, total}}),
item_status ({item title: marker}), release_count.

  python3 -I tools/roadmap/evals/run_evals.py
"""
import importlib.util
import json
import pathlib
import sys

HERE = pathlib.Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("roadmap_core", HERE.parent / "scripts" / "roadmap_core.py")
core = importlib.util.module_from_spec(_spec)
sys.modules["roadmap_core"] = core
_spec.loader.exec_module(core)


def titles(model):
    out = {}
    def walk(it):
        key = it.get("title") or core.re.sub(r"<[^>]+>", "", it.get("body_html", "")).strip()
        out[key] = it["status"]
        for k in it.get("children", []):
            walk(k)
    for r in model["releases"]:
        for g in r["groups"]:
            for it in g["items"]:
                walk(it)
    return out


def main() -> int:
    cfg = core.load_config()
    fails = 0
    cases = sorted((HERE / "cases").glob("*.md"))
    for case in cases:
        exp = json.loads((HERE / "expected" / (case.stem + ".json")).read_text(encoding="utf-8"))
        model, issues = core.load(cfg, case.read_text(encoding="utf-8"))
        errs = [i for i in issues if i.level == "error"]
        got = {"valid": not errs, "errors": sorted({i.code for i in errs}),
               "warnings": sorted({i.code for i in issues if i.level == "warning"}),
               "error_count": len(errs), "release_count": len(model["releases"]),
               "progress": {r["version"]: r["progress"] for r in model["releases"]}}
        st = titles(model)
        bad = [k for k in exp if k != "item_status" and got.get(k) != (sorted(exp[k]) if k in ("errors", "warnings") else exp[k])]
        bad += [f"item_status[{t}]" for t, s in exp.get("item_status", {}).items() if st.get(t) != s]
        print(f"{'PASS' if not bad else 'FAIL'}  {case.stem}" + (f"  mismatch: {', '.join(bad)}" if bad else ""))
        if bad:
            fails += 1
            print("      got:", json.dumps({**got, "item_status": st}, ensure_ascii=False))
    print(f"{len(cases) - fails}/{len(cases)} evals passed")
    return 1 if fails else 0


if __name__ == "__main__":
    sys.exit(main())
