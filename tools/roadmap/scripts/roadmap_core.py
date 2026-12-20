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
    ("🧨", "incident", "Severe incident", "blocked", True),
    ("⬆", "pushed", "Pushed to remote", "landed", True),
    ("🔀", "merged", "Merged to target branch", "landed", True),
    ("🌐", "live", "Live or deployed", "landed", True),
    ("🚚", "delivered", "Handed off or delivered", "landed", True),
    ("🔘", "validating", "Post-release validation", "landed", True),
]
_SKIN = re.compile("[\ufe0f\U0001F3FB-\U0001F3FF]")


def norm_emoji(s: str) -> str:
    return _SKIN.sub("", s.strip())


STATUS = {e: {"emoji": e, "key": k, "label": l, "kind": kind, "evidence": ev}
          for e, k, l, kind, ev in STATUSES}
LIFECYCLE = ["🎬", "🚧", "⬆", "🔀", "🌐", "🔘", "✅"]
BLOCK_RANK = ["🟣", "🔴", "🧨"]
# Markers that must say who or what they wait on (a named blocker, decision
# owner, dependency or reason). Missing context is a warning, not an error.
NEEDS_REASON = {"🔴", "🟣", "🏝", "⛔"}
# Task-list checkboxes are accepted as plain markers: [ ] not met, [x] verified.
CHECKBOX = {"": "🔵", "x": "✅"}


# ── Config ────────────────────────────────────────────────────────────
@dataclass
class Config:
    path: pathlib.Path
    data: dict

    def p(self, key: str) -> pathlib.Path:
        v = self.get(key)
        if v is None:
            raise KeyError(f"{self.path.name} has no '{key}'")
        return (self.path.parent / v).resolve()

    @property
    def root(self) -> pathlib.Path:
        return self.p("repo_root")

    # camelCase aliases accepted for configs written from other templates.
    ALIASES = {"max_item_chars": "maxItemChars", "html_out": "output", "max_group_items": "maxGroupItems"}

    def get(self, key, default=None):
        if key in self.data:
            return self.data[key]
        return self.data.get(self.ALIASES.get(key, ""), default)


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


EVID_RE = re.compile(r"<!--\s*evidence\s*:\s*(.*?)\s*-->", re.I | re.S)
EVID_MARK = re.compile(r"\u2063EV\{([^}]*)\}\u2063")


def _hidden_evidence(text: str, inline: Inline) -> tuple[str, list[dict]]:
    """Pull `<!-- evidence: ... -->` refs (already turned into marks) out of text."""
    ev = []
    for m in EVID_MARK.finditer(text):
        for ref in re.split(r"[\s,]+", m.group(1).strip()):
            ref = ref.strip("`<>")
            if not ref:
                continue
            if HASH.match(ref):
                ev.append({"kind": "commit", "ref": ref, "url": inline.commit_url(ref)})
            elif re.match(r"^https?://", ref):
                ev.append({"kind": "link", "ref": ref, "url": ref})
            elif not re.match(r"^[a-z][a-z0-9+.-]*:", ref, re.I):
                ev.append({"kind": "doc", "ref": ref, "url": inline.href(ref)})
    return EVID_MARK.sub("", text).rstrip(), ev


def evidence_of(text: str, inline: Inline) -> list[dict]:
    text, ev = _hidden_evidence(text, inline)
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
            if not stack and n.indent > 0 and not roots:
                issues.append(Issue("error", "E_BAD_NESTING", ln,
                                    "list starts indented; a child item needs a parent item above it"))
            while stack and stack[-1].indent >= n.indent:
                popped = stack.pop()
                if stack and stack[-1].indent < n.indent < popped.indent:
                    issues.append(Issue("error", "E_BAD_NESTING", ln,
                                        "item indent matches no open level; indent children consistently"))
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
    # `<!-- evidence: ref ref -->` is hidden evidence and stays with its line.
    text = EVID_RE.sub(lambda m: "\u2063EV{" + " ".join(m.group(1).split()).replace("}", "") + "}\u2063"
                       + "\n" * m.group(0).count("\n"), text)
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
                model["meta"][m.group("k").strip()] = inl.html(_hidden_evidence(m.group("v").strip(), inl)[0])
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
            st = CHECKBOX.get(st.lower(), st) if st.lower() in CHECKBOX else st
            if st not in STATUS:
                E("E_STATUS_UNKNOWN", n.line, f"'[{n.raw_status}]' is not in the status vocabulary")
                st = None
        ev = evidence_of(n.body, inl)
        body, _ = _hidden_evidence(n.body, inl)
        lead, rest = "", body
        m = re.match(r"^\*\*(.+?)\*\*\s*(?:[—–:-]\s*)?(.*)$", body)
        if m:
            lead, rest = m.group(1).rstrip(":"), m.group(2)
        kids = [item(k, in_log) for k in n.kids]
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
                        v = _hidden_evidence(v, inl)[0]
                        rel["goal"], rel["goal_html"] = Inline.plain(v), inl.html(v)
                    else:
                        rel[k] = Inline.plain(v)
                else:
                    pre.append((ln, line))
            roots, paras = _parse_list(pre, issues, b["line"])
            rel["notes_html"] = [inl.html(_hidden_evidence(p, inl)[0]) for p in paras]
            if roots:
                W("W_LOOSE_ITEMS", roots[0].line, "items before the first ### group are ignored")
            for sub in b["subs"]:
                sh = sub["head"]
                roots, paras = _parse_list(sub["body"], issues, sub["line"])
                if re.match(r"^exit\s*gate", sh, re.I):
                    crit = [item(n, False) for n in roots]
                    crit += [{"line": sub["line"], "status": None, "explicit": False, "title": "",
                              "title_html": "", "body_html": inl.html(_hidden_evidence(p, inl)[0]),
                              "evidence": evidence_of(p, inl), "children": [],
                              "length": len(_hidden_evidence(p, inl)[0]), "text": p} for p in paras]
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
    max_group = (cfg.get("max_group_items", 12) if cfg else 12)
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
        if s in NEEDS_REASON and it["explicit"] and not it["evidence"] and len(
                re.sub(r"\s+", " ", Inline.plain(re.sub(r"<[^>]+>", "", it["body_html"]))).split()) < 3:
            W("W_REASON_MISSING", it["line"],
              f"[{s}] {STATUS[s]['label']}: name the blocker, decision owner, dependency or reason")
        if it["length"] > max_len:
            W("W_ITEM_TOO_LONG", it["line"],
              f"item is {it['length']} chars (max {max_len}); keep one sentence and link the narrative")
        meta = STATUS[s]
        it["status_key"], it["status_label"], it["status_kind"] = meta["key"], meta["label"], meta["kind"]

    seen, prev = {}, None
    for rel in model["releases"]:
        v = rel["version"]
        if v in seen:
            E("E_RELEASE_DUPLICATE", rel["line"], f"Release {v} is also defined on line {seen[v]}")
        seen.setdefault(v, rel["line"])
        key = _version_key(v)
        if key and prev and key <= prev[0] and seen[v] == rel["line"]:
            W("W_RELEASE_ORDER", rel["line"], f"Release {v} comes after Release {prev[1]}; list releases in ascending order")
        if key:
            prev = (key, v)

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
            if not g["log"] and len(g["items"]) > max_group:
                W("W_GROUP_TOO_BIG", g["line"],
                  f"{tag} group '{g['title']}' has {len(g['items'])} items (max {max_group}); split it")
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


def _version_key(v: str):
    m = re.match(r"^v?(\d+(?:\.\d+)*)$", v)
    return tuple(int(x) for x in m.group(1).split(".")) if m else None


def check_last_updated(model: dict, issues: list[Issue], cfg: Config, source: pathlib.Path) -> None:
    """Warn when 'Last updated' is older than the last commit that changed the source."""
    raw = re.sub(r"<[^>]+>", "", model["meta"].get("Last updated", ""))
    m = re.search(r"\d{4}-\d{2}-\d{2}", raw)
    if not m:
        return
    r = subprocess.run(["git", "-C", str(cfg.root), "log", "-1", "--format=%cs", "--", str(source)],
                       capture_output=True, text=True)
    last = r.stdout.strip()
    if r.returncode == 0 and re.match(r"^\d{4}-\d{2}-\d{2}$", last) and last > m.group(0):
        issues.append(Issue("warning", "W_LAST_UPDATED_STALE", 1,
                            f"'Last updated: {m.group(0)}' is older than the last commit to {source.name} ({last})"))


def load(cfg: Config, text: str | None = None, verify_refs: bool = False, source: pathlib.Path | None = None):
    if text is None:
        text = cfg.p("source").read_text(encoding="utf-8")
    model, issues = parse(text, cfg)
    finalize(model, issues, cfg, verify_refs)
    if verify_refs:
        check_last_updated(model, issues, cfg, source or cfg.p("source"))
    model["source"] = cfg.data["source"].split("/")[-1]
    if not any(i.level == "error" for i in issues):
        check_schema(model, issues)  # shape check of the built model; catches builder drift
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


# ── JSON Schema subset check (stdlib) ─────────────────────────────────
# Covers the keywords roadmap.schema.json uses: $ref (#/$defs/…), type,
# required, properties, additionalProperties, items, enum, const, oneOf,
# anyOf, minItems, minLength, pattern, minimum. Unknown keywords are ignored.
SCHEMA_PATH = TOOL_ROOT / "schema" / "roadmap.schema.json"
_TYPES = {"object": dict, "array": list, "string": str, "boolean": bool, "null": type(None)}


def _type_ok(v, t) -> bool:
    if isinstance(t, list):
        return any(_type_ok(v, x) for x in t)
    if t == "integer":
        return isinstance(v, int) and not isinstance(v, bool)
    if t == "number":
        return isinstance(v, (int, float)) and not isinstance(v, bool)
    return isinstance(v, _TYPES[t]) if t in _TYPES else True


def schema_errors(inst, schema: dict, root: dict | None = None, path: str = "$") -> list[str]:
    root = root or schema
    if "$ref" in schema:
        ref = schema["$ref"]
        if not ref.startswith("#/"):
            return [f"{path}: unsupported $ref {ref}"]
        node = root
        for part in ref[2:].split("/"):
            node = node[part]
        return schema_errors(inst, node, root, path)
    errs: list[str] = []
    if "type" in schema and not _type_ok(inst, schema["type"]):
        return [f"{path}: expected {schema['type']}, got {type(inst).__name__}"]
    if "enum" in schema and inst not in schema["enum"]:
        errs.append(f"{path}: {inst!r} not in enum")
    if "const" in schema and inst != schema["const"]:
        errs.append(f"{path}: expected {schema['const']!r}")
    for key in ("oneOf", "anyOf"):
        if key in schema:
            hits = sum(not schema_errors(inst, s, root, path) for s in schema[key])
            if (key == "oneOf" and hits != 1) or (key == "anyOf" and hits < 1):
                errs.append(f"{path}: matches {hits} of {key}")
    if isinstance(inst, str):
        if len(inst) < schema.get("minLength", 0):
            errs.append(f"{path}: shorter than {schema['minLength']}")
        if "pattern" in schema and not re.search(schema["pattern"], inst):
            errs.append(f"{path}: does not match {schema['pattern']}")
    if isinstance(inst, (int, float)) and not isinstance(inst, bool) and "minimum" in schema and inst < schema["minimum"]:
        errs.append(f"{path}: below {schema['minimum']}")
    if isinstance(inst, list):
        if len(inst) < schema.get("minItems", 0):
            errs.append(f"{path}: fewer than {schema['minItems']} items")
        if isinstance(schema.get("items"), dict):
            for i, v in enumerate(inst):
                errs += schema_errors(v, schema["items"], root, f"{path}[{i}]")
    if isinstance(inst, dict):
        props = schema.get("properties", {})
        for k in schema.get("required", []):
            if k not in inst:
                errs.append(f"{path}: missing '{k}'")
        for k, v in inst.items():
            if k in props:
                errs += schema_errors(v, props[k], root, f"{path}.{k}")
            elif schema.get("additionalProperties") is False:
                errs.append(f"{path}: unexpected '{k}'")
            elif isinstance(schema.get("additionalProperties"), dict):
                errs += schema_errors(v, schema["additionalProperties"], root, f"{path}.{k}")
    return errs


def check_schema(model: dict, issues: list[Issue], schema_path: pathlib.Path = SCHEMA_PATH) -> None:
    schema = json.loads(schema_path.read_text(encoding="utf-8"))
    data = json.loads(model_json(model))
    for e in schema_errors(data, schema)[:20]:
        issues.append(Issue("error", "E_SCHEMA", 0, f"model does not match {schema_path.name}: {e}"))
