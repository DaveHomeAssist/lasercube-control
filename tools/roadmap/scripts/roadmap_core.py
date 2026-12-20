"""Core of roadmap-builder: config, status vocabulary, ROADMAP.md parser,
validator and model builder. Standard library only.

The scripts beside this file (validate.py, build.py, render.py, embed.py)
load it by path, so they also work under `python3 -I`.
"""
from __future__ import annotations

import html
import json
import pathlib
import re
import subprocess
from dataclasses import dataclass, field

HERE = pathlib.Path(__file__).resolve().parent
TOOL_ROOT = HERE.parent
DEFAULT_CONFIG = TOOL_ROOT / "roadmap.config.json"
MODEL_VERSION = 1

# ── Status vocabulary ─────────────────────────────────────────────────
# Dave's 22 status markers (Notion: "SOP | LLM Workspace | Manage LLM Chat
# Sessions"). Lifecycle: 🎬 → 🚧 → ⬆️ → 🔀 → 🌐 → 🔘 → ✅.
# kind:  open      not started or idle
#        active    work is moving
#        blocked   cannot move without someone
#        landed    an event happened (pushed, merged, live, handed off)
#        closed    complete and verified
#        dropped   canceled or retired (excluded from progress)
# evidence: True means the marker claims an event and must link proof.
STATUSES = [
    ("✅", "verified", "Complete and verified", "closed", True),
    ("🟢", "on-track", "Progressing normally", "active", False),
    ("🟡", "attention", "Attention needed", "active", False),
    ("🟠", "at-risk", "At risk", "active", False),
    ("🔴", "blocked", "Blocked", "blocked", False),
    ("🟣", "decision", "Decision required", "blocked", False),
    ("🔵", "queued", "Planned or queued", "open", False),
    ("⚪", "unknown", "No reliable state", "open", False),
    ("🎬", "ready", "Ready to begin", "open", False),
    ("🚧", "building", "Hands-on work underway", "active", False),
    ("🏝", "waiting", "Waiting or dormant", "open", False),
    ("🟤", "deferred", "Deliberately deferred", "open", False),
    ("🛸", "exploratory", "Exploratory", "active", False),
    ("🥷", "private", "Private", "open", False),
    ("⛔", "canceled", "Canceled", "dropped", False),
    ("🪦", "retired", "Retired", "dropped", False),
    ("🧨", "incident", "Severe incident", "blocked", False),
    ("⬆", "pushed", "Pushed to remote", "landed", True),
    ("🔀", "merged", "Merged to target branch", "landed", True),
    ("🌐", "live", "Live or deployed", "landed", True),
    ("🚚", "delivered", "Handed off or delivered", "landed", False),
    ("🔘", "validating", "Post-release validation", "landed", True),
]
_SKIN = re.compile("[\ufe0f\U0001F3FB-\U0001F3FF]")


def norm_emoji(s: str) -> str:
    return _SKIN.sub("", s.strip())


STATUS = {e: {"emoji": e, "key": k, "label": l, "kind": kind, "evidence": ev}
          for e, k, l, kind, ev in STATUSES}
LIFECYCLE = ["🎬", "🚧", "⬆", "🔀", "🌐", "🔘", "✅"]
BLOCK_RANK = ["🟣", "🔴", "🧨"]


# ── Config ────────────────────────────────────────────────────────────
@dataclass
class Config:
    path: pathlib.Path
    data: dict

    def p(self, key: str) -> pathlib.Path:
        return (self.path.parent / self.data[key]).resolve()

    @property
    def root(self) -> pathlib.Path:
        return self.p("repo_root")

    def get(self, key, default=None):
        return self.data.get(key, default)


def load_config(path: str | None = None) -> Config:
    cp = pathlib.Path(path).resolve() if path else DEFAULT_CONFIG
    return Config(cp, json.loads(cp.read_text(encoding="utf-8")))


# ── Diagnostics ───────────────────────────────────────────────────────
@dataclass
class Issue:
    level: str  # "error" | "warning"
    code: str
    line: int
    msg: str

    def __str__(self):
        return f"{self.level.upper():7} {self.code:28} line {self.line:<4} {self.msg}"


# ── Inline markdown → safe HTML ───────────────────────────────────────
HASH = re.compile(r"^[0-9a-f]{7,40}$")
LINK = re.compile(r"\[([^\]]+)\]\(([^)\s]+)\)")
CODE = re.compile(r"`([^`]+)`")


class Inline:
    def __init__(self, repo_url: str | None, branch: str = "main"):
        self.repo_url = (repo_url or "").rstrip("/")
        self.branch = branch

    def href(self, target: str) -> str | None:
        if re.match(r"^https?://", target):
            return target
        if re.match(r"^[a-z][a-z0-9+.-]*:", target, re.I):
            return None  # javascript:, data:, mailto: … never rendered
        if self.repo_url:
            return f"{self.repo_url}/blob/{self.branch}/{target.lstrip('./')}"
        return target

    def commit_url(self, h: str) -> str | None:
        return f"{self.repo_url}/commit/{h}" if self.repo_url else None

    def html(self, text: str) -> str:
        out, pos = [], 0
        for m in re.finditer(r"`[^`]+`|\[[^\]]+\]\([^)\s]+\)", text):
            out.append(self._emph(html.escape(text[pos:m.start()], quote=False)))
            tok = m.group(0)
            if tok.startswith("`"):
                inner = tok[1:-1]
                url = self.commit_url(inner) if HASH.match(inner) else None
                code = f"<code>{html.escape(inner)}</code>"
                out.append(f'<a href="{html.escape(url)}">{code}</a>' if url else code)
            else:
                lm = LINK.match(tok)
                url = self.href(lm.group(2))
                label = self._emph(html.escape(lm.group(1), quote=False))
                label = CODE.sub(lambda c: f"<code>{c.group(1)}</code>", label)
                out.append(f'<a href="{html.escape(url)}">{label}</a>' if url else label)
            pos = m.end()
        out.append(self._emph(html.escape(text[pos:], quote=False)))
        return "".join(out)

    @staticmethod
    def _emph(s: str) -> str:
        s = re.sub(r"\*\*(.+?)\*\*", r"<strong>\1</strong>", s)
        return re.sub(r"(?<![\w*])\*([^*\s][^*]*?)\*(?![\w*])", r"<em>\1</em>", s)

    @staticmethod
    def plain(text: str) -> str:
        t = LINK.sub(lambda m: m.group(1), text)
        t = CODE.sub(lambda m: m.group(1), t)
        return re.sub(r"\*+", "", t).strip()


def evidence_of(text: str, inline: Inline) -> list[dict]:
    ev = []
    for m in LINK.finditer(text):
        tgt = m.group(2)
        kind = "link" if tgt.startswith("http") else "doc"
        ev.append({"kind": kind, "ref": tgt, "url": inline.href(tgt)})
    for m in CODE.finditer(LINK.sub("", text)):
        c = m.group(1).strip()
        if HASH.match(c):
            ev.append({"kind": "commit", "ref": c, "url": inline.commit_url(c)})
        elif re.match(r"^(docs|tools|tests|src)/\S+$", c) or re.match(r"^\S+\.(md|json|txt|log)$", c):
            ev.append({"kind": "doc", "ref": c, "url": inline.href(c)})
    return ev


# ── Parser ────────────────────────────────────────────────────────────
ITEM_RE = re.compile(r"^(?P<ind>[ \t]*)(?:[-*+]|\d+[.)])\s+(?:\[(?P<st>[^\]]*)\]\s+)?(?P<body>.*)$")
RELEASE_RE = re.compile(r"^##\s+(?:\d+\.\s*)?Release\s+(?P<ver>[\w.\-]+)\s*(?:[:—–]|-\s)\s*(?P<name>.+?)\s*$", re.I)
KEYLINE_RE = re.compile(r"^(?P<k>status|goal|tag|owner|target)\s*:\s*(?P<v>.+)$", re.I)
META_RE = re.compile(r"^(?P<k>[A-Z][\w ()/.-]{1,40}):\s+(?P<v>.+)$")
MEASURABLE = re.compile(
    r"\d|%|≥|≤|>=|<=|\b(zero|every|each|none|pass(es|ed)?|fails?|verified|within|at least|at most)\b",
    re.I)


def _indent(s: str) -> int:
    return len(s.replace("\t", "    "))


@dataclass
class Node:
    line: int
    raw_status: str | None
    body: str
    indent: int
    kids: list = field(default_factory=list)


def _parse_list(lines, issues, start_line):
    """lines: [(lineno, text)] for one block. Returns roots, paragraphs."""
    roots, stack, paras, para = [], [], [], []
    for ln, raw in lines:
        if not raw.strip() or re.match(r"^\s*([-*_])(\s*\1){2,}\s*$", raw):
            if para:
                paras.append(" ".join(para)); para = []
            continue
        m = ITEM_RE.match(raw)
        if m:
            if para:
                paras.append(" ".join(para)); para = []
            n = Node(ln, m.group("st"), m.group("body").strip(), _indent(m.group("ind")))
            while stack and stack[-1].indent >= n.indent:
                stack.pop()
            (stack[-1].kids if stack else roots).append(n)
            stack.append(n)
            continue
        if stack and _indent(raw) > stack[-1].indent and not raw.lstrip().startswith("#"):
            stack[-1].body += " " + raw.strip()
            continue
        stack = []
        para.append(raw.strip())
    if para:
        paras.append(" ".join(para))
    return roots, paras


def split_sections(text: str):
    """Yield (level, heading, heading_line, [(lineno, line)]) for ## and ###."""
    lines = text.replace("\r", "").split("\n")
    out, cur = [], [1, "", 0, []]  # level 1 = preamble
    for i, line in enumerate(lines, 1):
        m = re.match(r"^(#{1,3})\s+(.*)$", line)
        if m and len(m.group(1)) >= 2:
            out.append(tuple(cur))
            cur = [len(m.group(1)), m.group(2).strip(), i, []]
        elif m and len(m.group(1)) == 1 and cur[0] == 1:
            cur[3].append((i, line))
        else:
            cur[3].append((i, line))
    out.append(tuple(cur))
    return out


def parse(text: str, cfg: Config | None = None):
    """Parse ROADMAP.md text → (model, issues)."""
    repo_url = cfg.get("repo_url") if cfg else None
    branch = cfg.get("branch", "main") if cfg else "main"
    inl = Inline(repo_url, branch)
    # HTML comments are author notes: drop them, keep line numbers stable.
    text = re.sub(r"<!--.*?-->", lambda m: "\n" * m.group(0).count("\n"), text, flags=re.S)
    issues: list[Issue] = []
    E = lambda code, line, msg: issues.append(Issue("error", code, line, msg))
    W = lambda code, line, msg: issues.append(Issue("warning", code, line, msg))

    model = {"model_version": MODEL_VERSION, "title": "", "meta": {}, "vision": None,
             "releases": [], "pillars": [],
             "statuses": {s[0]: STATUS[s[0]] for s in STATUSES}}

    sections = split_sections(text)
    # preamble
    for ln, line in sections[0][3]:
        if line.startswith("# ") and not model["title"]:
            model["title"] = line[2:].strip()
        else:
            m = META_RE.match(line.strip())
            if m:
                model["meta"][m.group("k").strip()] = inl.html(m.group("v").strip())
    if not model["title"]:
        E("E_TITLE_MISSING", 1, "ROADMAP.md needs a '# Title' line")

    # group ### under their ##
    blocks, cur = [], None
    for lvl, head, hl, body in sections[1:]:
        if lvl == 2:
            cur = {"head": head, "line": hl, "body": body, "subs": []}
            blocks.append(cur)
        elif cur is not None:
            cur["subs"].append({"head": head, "line": hl, "body": body})

    def item(n: Node, in_log: bool) -> dict:
        st = None
        if n.raw_status is not None:
            st = norm_emoji(n.raw_status)
            if st not in STATUS:
                E("E_STATUS_UNKNOWN", n.line, f"'[{n.raw_status}]' is not in the status vocabulary")
                st = None
        body = n.body
        lead, rest = "", body
        m = re.match(r"^\*\*(.+?)\*\*\s*(?:[—–:-]\s*)?(.*)$", body)
        if m:
            lead, rest = m.group(1).rstrip(":"), m.group(2)
        kids = [item(k, in_log) for k in n.kids]
        ev = evidence_of(body, inl)
        plain_len = len(Inline.plain(LINK.sub(lambda x: x.group(1), body)))
        it = {"line": n.line, "status": st, "explicit": st is not None, "title": Inline.plain(lead),
              "title_html": inl.html(lead) if lead else "", "body_html": inl.html(rest),
              "evidence": ev, "children": kids, "length": plain_len}
        return it

    for b in blocks:
        head = b["head"]
        rm = RELEASE_RE.match("## " + head)
        if rm:
            rel = {"line": b["line"], "version": rm.group("ver"), "name": Inline.plain(rm.group("name")),
                   "name_html": inl.html(rm.group("name")), "status": None, "goal_html": "", "goal": "",
                   "tag": "", "groups": [], "gate": [], "notes_html": []}
            # key lines in the release preamble
            pre = []
            for ln, line in b["body"]:
                km = KEYLINE_RE.match(line.strip())
                if km:
                    k, v = km.group("k").lower(), km.group("v").strip()
                    if k == "status":
                        s = norm_emoji(v.split()[0]) if v else ""
                        if s not in STATUS:
                            E("E_STATUS_UNKNOWN", ln, f"release status '{v}' is not in the status vocabulary")
                        else:
                            rel["status"] = s
                    elif k == "goal":
                        rel["goal"], rel["goal_html"] = Inline.plain(v), inl.html(v)
                    else:
                        rel[k] = Inline.plain(v)
                else:
                    pre.append((ln, line))
            roots, paras = _parse_list(pre, issues, b["line"])
            rel["notes_html"] = [inl.html(p) for p in paras]
            if roots:
                W("W_LOOSE_ITEMS", roots[0].line, "items before the first ### group are ignored")
            for sub in b["subs"]:
                sh = sub["head"]
                roots, paras = _parse_list(sub["body"], issues, sub["line"])
                if re.match(r"^exit\s*gate", sh, re.I):
                    crit = [item(n, False) for n in roots]
                    crit += [{"line": sub["line"], "status": None, "explicit": False, "title": "",
                              "title_html": "", "body_html": inl.html(p), "evidence": evidence_of(p, inl),
                              "children": [], "length": len(p), "text": p} for p in paras]
                    rel["gate"] = crit
                    continue
                log = bool(re.search(r"\[log\]\s*$", sh, re.I))
                title = re.sub(r"\s*\[log\]\s*$", "", sh, flags=re.I)
                rel["groups"].append({"line": sub["line"], "title": Inline.plain(title),
                                      "title_html": inl.html(title), "log": log,
                                      "items": [item(n, log) for n in roots]})
            model["releases"].append(rel)
        elif re.search(r"vision", head, re.I):
            roots, paras = _parse_list(b["body"], issues, b["line"])
            v = {"heading": Inline.plain(head), "statement_html": inl.html(paras[0]) if paras else "",
                 "more_html": [inl.html(p) for p in paras[1:]], "facts": [], "advantages_title": "",
                 "advantages": []}
            for sub in b["subs"]:
                r2, p2 = _parse_list(sub["body"], issues, sub["line"])
                its = [item(n, False) for n in r2]
                if re.match(r"^facts?$", sub["head"], re.I):
                    v["facts"] = [i["body_html"] if not i["title_html"] else f'{i["title_html"]}: {i["body_html"]}' for i in its]
                else:
                    v["advantages_title"] = Inline.plain(sub["head"])
                    v["advantages"] = its
            model["vision"] = v
        elif re.search(r"pillar", head, re.I):
            roots, paras = _parse_list(b["body"], issues, b["line"])
            model["pillars"] = [item(n, False) for n in roots]
            model["pillars_heading"] = Inline.plain(head)
        else:
            W("W_SECTION_IGNORED", b["line"], f"section '{head}' is not vision, pillars or a release; not rendered")

    if not model["releases"]:
        E("E_NO_RELEASES", 1, "no '## Release X: Name' sections found")
    return model, issues


# ── Derivation, validation and progress ───────────────────────────────
def derive(children_status: list[str]) -> str | None:
    sts = [s for s in children_status if s and STATUS[s]["kind"] != "dropped"]
    if not sts:
        return None
    if all(s == "✅" for s in sts):
        return "✅"
    blocked = [s for s in sts if s in BLOCK_RANK]
    if blocked:
        return max(blocked, key=BLOCK_RANK.index)
    if all(STATUS[s]["kind"] in ("landed", "closed") for s in sts):
        ranked = [s for s in sts if s in LIFECYCLE]
        return min(ranked, key=LIFECYCLE.index) if ranked else "🚚"
    if any(STATUS[s]["kind"] in ("active", "landed", "closed") for s in sts):
        return "🚧"
    if "🎬" in sts:
        return "🎬"
    return "🔵" if "🔵" in sts else sts[0]


def finalize(model: dict, issues: list[Issue], cfg: Config | None = None, verify_refs: bool = False) -> None:
    E = lambda code, line, msg: issues.append(Issue("error", code, line, msg))
    W = lambda code, line, msg: issues.append(Issue("warning", code, line, msg))
    max_len = (cfg.get("max_item_chars", 200) if cfg else 200)
    root = cfg.root if cfg else None

    def check_refs(it):
        if not root:
            return
        for ev in it["evidence"]:
            if ev["kind"] == "doc":
                p = (root / ev["ref"].split("#")[0]).resolve()
                if not p.exists():
                    E("E_DOC_NOT_FOUND", it["line"], f"evidence path '{ev['ref']}' does not exist")
            elif ev["kind"] == "commit" and verify_refs:
                r = subprocess.run(["git", "-C", str(root), "cat-file", "-e", ev["ref"] + "^{commit}"],
                                   capture_output=True)
                if r.returncode != 0:
                    E("E_COMMIT_NOT_FOUND", it["line"], f"commit {ev['ref']} is not in this repository")

    def walk(it, ctx):
        for k in it["children"]:
            walk(k, ctx)
        check_refs(it)
        kid_st = [k["status"] for k in it["children"]]
        d = derive(kid_st) if it["children"] else None
        it["derived"] = d
        if it["status"] is None:
            if d:
                it["status"] = d
            else:
                E("E_STATUS_MISSING", it["line"], f"{ctx}: item needs an explicit [status] marker")
                it["status"] = "⚪"
        s = it["status"]
        if it["explicit"] and STATUS[s]["evidence"] and not it["evidence"]:
            E("E_EVIDENCE_MISSING", it["line"],
              f"[{s}] {STATUS[s]['label']} claims an event; link a commit, PR, deploy URL or verification doc")
        if it["children"] and it["explicit"]:
            if s == "✅" and d != "✅":
                E("E_PARENT_DONE_OPEN_CHILD", it["line"],
                  f"parent is [✅] but its children roll up to [{d}]; close every child first")
            elif STATUS[s]["kind"] == "landed" and d and STATUS[d]["kind"] not in ("landed", "closed"):
                W("W_PARENT_AHEAD_OF_CHILDREN", it["line"], f"parent is [{s}] but children roll up to [{d}]")
        if it["length"] > max_len:
            W("W_ITEM_TOO_LONG", it["line"],
              f"item is {it['length']} chars (max {max_len}); keep one sentence and link the narrative")
        meta = STATUS[s]
        it["status_key"], it["status_label"], it["status_kind"] = meta["key"], meta["label"], meta["kind"]

    for rel in model["releases"]:
        tag = f"Release {rel['version']}"
        if not rel["status"]:
            E("E_RELEASE_STATUS_MISSING", rel["line"], f"{tag} needs 'status: <marker>'")
            rel["status"] = "⚪"
        if not rel["goal"]:
            E("E_GOAL_MISSING", rel["line"], f"{tag} needs 'goal: <one sentence>'")
        if not rel["gate"]:
            E("E_GATE_MISSING", rel["line"], f"{tag} needs a '### Exit gate' list")
        for g in rel["groups"]:
            for it in g["items"]:
                walk(it, tag)
        for c in rel["gate"]:
            c.setdefault("text", "")
            if not (c["explicit"] or c["children"]):
                c["status"] = "🔵"  # a prose criterion with no marker is simply not met yet
            walk(c, f"{tag} exit gate")
        if rel["gate"] and not any(MEASURABLE.search(Inline.plain(re.sub(r"<[^>]+>", "", c["body_html"] + " " + c["title"]))) for c in rel["gate"]):
            E("E_GATE_NOT_MEASURABLE", rel["line"],
              f"{tag} exit gate has no measurable criterion (a number, threshold, or pass/zero/every test)")
        # progress: deliverables only, never the [log] groups
        leaves = []
        def lv(it):
            if it["children"]:
                for k in it["children"]:
                    lv(k)
            else:
                leaves.append(it)
        for g in rel["groups"]:
            if not g["log"]:
                for it in g["items"]:
                    lv(it)
        counted = [x for x in leaves if x["status_kind"] != "dropped"]
        rel["progress"] = {"closed": sum(x["status"] == "✅" for x in counted),
                           "landed": sum(x["status_kind"] == "landed" for x in counted),
                           "total": len(counted)}
        open_bits = [x for x in counted if x["status"] != "✅"]
        gate_open = [c for c in rel["gate"] if c["status"] != "✅"]
        if rel["status"] == "✅" and (open_bits or gate_open):
            E("E_RELEASE_DONE_OPEN", rel["line"],
              f"{tag} is [✅] with {len(open_bits)} open deliverable(s) and {len(gate_open)} open gate criteria")
        s = STATUS[rel["status"]]
        rel["status_key"], rel["status_label"], rel["status_kind"] = s["key"], s["label"], s["kind"]

    for it in (model["vision"] or {}).get("advantages", []) + model["pillars"]:
        it.setdefault("status", None)
        for k in ("status_key", "status_label", "status_kind", "derived"):
            it.setdefault(k, None)


def load(cfg: Config, text: str | None = None, verify_refs: bool = False):
    if text is None:
        text = cfg.p("source").read_text(encoding="utf-8")
    model, issues = parse(text, cfg)
    finalize(model, issues, cfg, verify_refs)
    model["source"] = cfg.data["source"].split("/")[-1]
    return model, issues


def strip_internal(model: dict) -> dict:
    """Model as written to roadmap.json: drop parser bookkeeping."""
    def clean(o):
        if isinstance(o, dict):
            return {k: clean(v) for k, v in o.items() if k not in ("line", "explicit", "length", "text")}
        if isinstance(o, list):
            return [clean(v) for v in o]
        return o
    return clean(model)


def model_json(model: dict) -> str:
    return json.dumps(strip_internal(model), ensure_ascii=False, indent=1, sort_keys=True) + "\n"
