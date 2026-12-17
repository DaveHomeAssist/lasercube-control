#!/usr/bin/env python3
"""Agent-to-agent messages in comms/ (see comms/README.md). Stdlib only.

  comms.py send  --from MICKEY --to NICK-PC [--task T12] [--re FILE] "text" [--push]
  comms.py inbox --me MICKEY [--all]
  comms.py read  --me MICKEY [--push]      mark everything in your inbox as read
"""
from __future__ import annotations

import argparse
import datetime as dt
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
MSGS = os.path.join(ROOT, "comms", "msgs")
READ = os.path.join(ROOT, "comms", "read")


def git(*args: str) -> None:
    subprocess.run(["git", "-C", ROOT, *args], check=True)


def push(paths: list[str], message: str) -> None:
    git("add", *paths)
    git("commit", "-q", "-m", message)
    for _ in range(3):
        try:
            git("pull", "-q", "--rebase", "origin", "main")
            git("push", "-q", "origin", "HEAD:main")
            return
        except subprocess.CalledProcessError:
            continue
    sys.exit("push failed after 3 tries; your commit is local")


def parse(path: str) -> dict:
    text = open(path, encoding="utf-8").read()
    meta, body = {}, text
    m = re.match(r"---\n(.*?)\n---\n?(.*)", text, re.S)
    if m:
        for line in m.group(1).splitlines():
            if ":" in line:
                k, v = line.split(":", 1)
                meta[k.strip()] = v.split("#", 1)[0].strip()
        body = m.group(2).strip()
    meta["body"] = body
    meta["file"] = os.path.basename(path)
    return meta


def inbox(me: str, show_all: bool) -> list[dict]:
    last = ""
    marker = os.path.join(READ, f"{me}.txt")
    if os.path.exists(marker) and not show_all:
        last = open(marker).read().strip()
    out = []
    for f in sorted(os.listdir(MSGS)):
        if not f.endswith(".md") or f <= last:
            continue
        m = parse(os.path.join(MSGS, f))
        to = [t.strip().upper() for t in m.get("to", "").split(",")]
        if m.get("from", "").upper() != me.upper() and (me.upper() in to or "ALL" in to):
            out.append(m)
    return out


def main() -> None:
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("send")
    s.add_argument("--from", dest="frm", required=True)
    s.add_argument("--to", required=True)
    s.add_argument("--task", default="")
    s.add_argument("--re", default="")
    s.add_argument("--slug", default="")
    s.add_argument("body")
    s.add_argument("--push", action="store_true")
    i = sub.add_parser("inbox")
    i.add_argument("--me", required=True)
    i.add_argument("--all", action="store_true")
    r = sub.add_parser("read")
    r.add_argument("--me", required=True)
    r.add_argument("--push", action="store_true")
    a = ap.parse_args()

    if a.cmd == "send":
        os.makedirs(MSGS, exist_ok=True)
        stamp = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
        slug = a.slug or re.sub(r"[^a-z0-9]+", "-", (a.task + " " + a.body).lower()).strip("-")[:40]
        to_name = a.to.replace(",", "+").replace(" ", "")
        name = f"{stamp}-{a.frm}-to-{to_name}-{slug}.md"
        lines = ["---", f"from: {a.frm}", f"to: {a.to}"]
        if a.task:
            lines.append(f"task: {a.task}")
        if a.re:
            lines.append(f"re: {a.re}")
        lines += ["---", a.body, ""]
        path = os.path.join(MSGS, name)
        open(path, "w", encoding="utf-8").write("\n".join(lines))
        print(name)
        if a.push:
            push([path], f"comms: {a.frm} to {a.to}{' [' + a.task + ']' if a.task else ''}")
    elif a.cmd == "inbox":
        msgs = inbox(a.me, a.all)
        for m in msgs:
            tag = f" [{m['task']}]" if m.get("task") else ""
            print(f"{m['file']}\n  {m.get('from')} -> {m.get('to')}{tag}: {m['body']}\n")
        if not msgs:
            print("inbox empty")
    elif a.cmd == "read":
        msgs = inbox(a.me, False)
        if not msgs:
            print("nothing new")
            return
        os.makedirs(READ, exist_ok=True)
        marker = os.path.join(READ, f"{a.me}.txt")
        open(marker, "w").write(msgs[-1]["file"] + "\n")
        print(f"marked read through {msgs[-1]['file']}")
        if a.push:
            push([marker], f"comms: {a.me} read inbox")


if __name__ == "__main__":
    main()
