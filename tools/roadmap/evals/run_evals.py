#!/usr/bin/env python3
"""Run the roadmap-builder evals: each cases/NAME.md is validated and compared
with expected/NAME.json.

Expected keys (all optional): valid, errors (exact set of codes), warnings
(exact set), error_count, progress ({version: {closed, landed, total}}),
item_status ({item title: marker}), release_count.

  python3 -I tools/roadmap/evals/run_evals.py

After the cases it runs self-tests for parts the cases cannot reach: the
schema check rejects a broken model, the renderer neutralizes `</script>`,
the stale 'Last updated' check, and vendoring into an empty repository.
"""
import importlib.util
import json
import pathlib
import shutil
import subprocess
import sys
import tempfile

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
    st_fail = selftests(cfg)
    return 1 if fails or st_fail else 0


def _load_script(name):
    sp = importlib.util.spec_from_file_location(name, HERE.parent / "scripts" / f"{name}.py")
    mod = importlib.util.module_from_spec(sp)
    sp.loader.exec_module(mod)
    return mod


def selftests(cfg) -> int:
    results = []

    def check(name, fn):
        try:
            ok, detail = fn()
        except Exception as e:  # a crash is a failure, not an abort
            ok, detail = False, f"{type(e).__name__}: {e}"
        results.append(ok)
        print(f"{'PASS' if ok else 'FAIL'}  self:{name}" + ("" if ok else f"  {detail}"))

    case = (HERE / "cases" / "01-valid-minimal.md").read_text(encoding="utf-8")

    def schema_rejects():
        model, _ = core.load(cfg, case)
        data = json.loads(core.model_json(model))
        clean = core.schema_errors(data, json.loads(core.SCHEMA_PATH.read_text(encoding="utf-8")))
        data["releases"][0]["status"] = "✔"
        del data["releases"][0]["groups"]
        bad = core.schema_errors(data, json.loads(core.SCHEMA_PATH.read_text(encoding="utf-8")))
        return (not clean and len(bad) >= 2), f"clean={clean[:2]} bad={bad[:3]}"

    def script_escaped():
        render = _load_script("render")
        text = case.replace("goal: ", "goal: </script><script>alert(1)</script> ", 1)
        model, issues = core.load(cfg, text)
        page = render.render(cfg, core.model_json(model))
        return page.count("</script><script>alert(1)") == 0, "raw </script> found in the page"

    def stale_last_updated():
        if not shutil.which("git"):
            return True, "git not installed; skipped"
        with tempfile.TemporaryDirectory() as d:
            repo = pathlib.Path(d)
            (repo / "ROADMAP.md").write_text(case.replace("# Eval roadmap", "# Eval roadmap\n\nLast updated: 2000-01-01"), encoding="utf-8")
            env = {"GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@example.invalid", "GIT_COMMITTER_NAME": "t",
                   "GIT_COMMITTER_EMAIL": "t@example.invalid", "PATH": __import__("os").environ.get("PATH", "")}
            for c in (["init", "-q"], ["add", "ROADMAP.md"], ["commit", "-q", "-m", "x"]):
                subprocess.run(["git", "-C", d, *c], check=True, env=env, capture_output=True)
            tcfg = core.Config(repo / "roadmap.config.json", {**cfg.data, "repo_root": ".", "source": "ROADMAP.md"})
            model, issues = core.load(tcfg, None, verify_refs=True)
            codes = {i.code for i in issues}
            return "W_LAST_UPDATED_STALE" in codes, f"codes={sorted(codes)}"

    def vendor_into_empty_repo():
        vendor = _load_script("vendor")
        with tempfile.TemporaryDirectory() as d:
            if vendor.main(["--to", d, "--theme", "plain"]) != 0:
                return False, "vendor.py failed"
            tool = pathlib.Path(d) / "tools" / "roadmap"
            r = subprocess.run([sys.executable, "-I", "-B", str(tool / "scripts" / "embed.py")], capture_output=True, text=True)
            html_ok = (pathlib.Path(d) / "docs" / "roadmap" / "index.html").exists()
            again = vendor.main(["--to", d])
            return (r.returncode == 0 and html_ok and again == 1
                    and not list(tool.rglob("__pycache__"))), (r.stdout + r.stderr)[-300:]

    check("schema-rejects-broken-model", schema_rejects)
    check("render-neutralizes-script-close", script_escaped)
    check("last-updated-stale-warning", stale_last_updated)
    check("vendor-into-empty-repo", vendor_into_empty_repo)
    passed = sum(results)
    print(f"{passed}/{len(results)} self-tests passed")
    return 0 if passed == len(results) else 1


if __name__ == "__main__":
    sys.exit(main())
