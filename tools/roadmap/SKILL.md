---
name: roadmap-builder
description: Write, update, validate and render a project ROADMAP.md with explicit status markers, evidence-linked claims and measurable exit gates, then build its viewport-locked HTML view. Use for any roadmap, release plan or "update the roadmap" request.
---

# Roadmap builder

Turn a project's state into a `ROADMAP.md` that a validator can check, then render it as a self-contained page. Status is never guessed from prose: every item carries one of Dave's 22 markers, and every marker that claims an event links its proof.

## Getting the scripts

A saved copy of this skill is only this file; the scripts are not bundled with it. They live in `DaveHomeAssist/lasercube-control` under `tools/roadmap/`. Before running any step below, find them in this order:

1. The target repo already has `tools/roadmap/scripts/validate.py`: use it.
2. A checkout of `lasercube-control` is reachable (for example `~/Code/lasercube-control`): run `python3 -I <that checkout>/tools/roadmap/scripts/vendor.py --to <target repo> --repo-url <https URL> --theme plain`. It copies the tool, writes a fresh `roadmap.config.json` and a starter `ROADMAP.md` if none exists, and never overwrites an existing `tools/roadmap/` without `--force`.
3. Neither: clone `DaveHomeAssist/lasercube-control` only with the user's OK, then do step 2.

If none of these works, still write `ROADMAP.md` by the rules below, say plainly that it was not machine-validated, and do not claim the page was rendered.

```
tools/roadmap/
├─ SKILL.md                 this file
├─ roadmap.config.json      paths, repo_url, branch, theme, max_item_chars, meta_display
├─ schema/roadmap.schema.json   shape of roadmap.json
├─ templates/ROADMAP.md     annotated example
├─ templates/page.html      core layout (beam path, release tabs, detail, gate footer)
├─ scripts/
│  ├─ roadmap_core.py       vocabulary, parser, roll-ups, rules
│  ├─ validate.py           lint ROADMAP.md (exit 1 on errors)
│  ├─ build.py              ROADMAP.md → roadmap.json (refuses on errors)
│  ├─ render.py             roadmap.json + theme → index.html (no CDN, no network fonts)
│  ├─ embed.py              validate + build + render; --check for CI
│  └─ vendor.py             copy this tool into another repo with a fresh config
├─ themes/                  tokens only: laser-scope, plain, dark
└─ evals/                   cases/*.md, expected/*.json, run_evals.py
```

All scripts are standard-library Python and run with `python3 -I`.

## Status markers

Use exactly one marker per item, written in brackets: `- [🚧] **Title** — one sentence.`

| Marker | Meaning | Kind | Needs evidence |
|---|---|---|---|
| ✅ | Complete and verified | closed | yes |
| 🟢 | Progressing normally | active | |
| 🟡 | Attention needed, can proceed | active | |
| 🟠 | Delivery at risk | active | |
| 🔴 | Blocked | blocked | |
| 🟣 | Decision required | blocked | |
| 🔵 | Planned or queued | open | |
| ⚪️ | No reliable state known | open | |
| 🎬 | Ready to begin | open | |
| 🚧 | Hands-on work underway | active | |
| 🏝️ | Waiting or dormant | open | |
| 🟤 | Deliberately deferred | open | |
| 🛸 | Exploratory | active | |
| 🥷🏻 | Private or stealth | open | |
| ⛔️ | Canceled | dropped | |
| 🪦 | Retired or archived | dropped | |
| 🧨 | Severe incident | blocked | yes (incident link) |
| ⬆️ | Pushed to a remote | landed | yes |
| 🔀 | Merged to the target branch | landed | yes |
| 🌐 | Live or deployed | landed | yes |
| 🚚 | Handed off or delivered | landed | yes (receipt or recipient record) |
| 🔘 | Post-release validation remains | landed | yes |

Lifecycle: 🎬 → 🚧 → ⬆️ → 🔀 → 🌐 → 🔘 → ✅. Never use ⬆️, 🔀, 🌐, 🔘, ✅, 🚚 or 🧨 without evidence of that event. If the evidence is missing, use the nearest lower marker.

🔴, 🟣, 🏝️ and ⛔️ must say who or what they wait on (the blocker, decision owner, dependency or reason) in the item text; otherwise the validator warns.

Task-list boxes also work: `[ ]` reads as 🔵 and `[x]` as ✅ (so `[x]` needs evidence too).

**Evidence** is any of: a commit hash in backticks (`` `8d9c86a` ``), a markdown link to a PR, run, deploy URL or doc, a repo path in backticks (`` `docs/verification/run.md` ``), or a hidden note on the item's line: `<!-- evidence: 8d9c86a docs/verification/run.md https://… -->`. Repo paths must exist.

## File format

See `templates/ROADMAP.md`. In short:

- Preamble: `# Title`, then `Key: value` lines (shown if listed in `meta_display`).
- `## Vision`: first paragraph is the positioning statement, then optional `### Facts` and one list of advantages (`**Title** — sentence`).
- `## Release X.Y: Name` (a leading `N.` is fine, and `:` `—` `–` all work), then key lines: `status: <marker>` (required), `goal: <sentence>` (required), `tag:` (optional). Paragraphs before the first `###` render as release notes.
- `### Group` lists of deliverables. A heading ending in `[log]` is history: shown, never counted.
- `### Exit gate` list: every criterion gets a marker, and at least one must be measurable (a number, threshold, or pass / zero / every test).
- `## Pillars`: numbered `**Title** — sentence` list.
- Nesting by indentation (spaces or tabs; a tab counts as 4 spaces). A child must sit under a parent, and siblings must share an indent. A parent may omit its marker and roll up from its children.
- HTML comments are author notes and are ignored, except `<!-- evidence: … -->`, which adds evidence to its item.
- Release versions are unique and listed in ascending order.

## Validator rules

Errors (validation fails, build refuses):

| Code | Rule |
|---|---|
| E_STATUS_UNKNOWN | A marker outside the 22 |
| E_STATUS_MISSING | A leaf with no marker |
| E_EVIDENCE_MISSING | ⬆️ 🔀 🌐 🔘 ✅ with no evidence |
| E_PARENT_DONE_OPEN_CHILD | Parent marked ✅ while any child is not ✅ (or dropped) |
| E_RELEASE_STATUS_MISSING / E_GOAL_MISSING / E_GATE_MISSING | Release lacks `status:`, `goal:` or `### Exit gate` |
| E_GATE_NOT_MEASURABLE | No gate criterion has a number, threshold or pass/zero/every test |
| E_RELEASE_DONE_OPEN | Release ✅ with open deliverables or gate criteria |
| E_DOC_NOT_FOUND | A cited repo path does not exist |
| E_COMMIT_NOT_FOUND | With `--verify-refs`: a cited commit is not in the repo (needs full history) |
| E_NO_RELEASES / E_TITLE_MISSING | Structure missing |
| E_BAD_NESTING | A list starts indented, or an item's indent matches no open level |
| E_RELEASE_DUPLICATE | Two releases share a version |
| E_SCHEMA | The built model does not match `schema/roadmap.schema.json` (a builder bug; checked only when there are no other errors) |

Warnings:

| Code | Rule |
|---|---|
| W_ITEM_TOO_LONG | Over `max_item_chars` (default 200): keep one sentence and link the narrative |
| W_PARENT_AHEAD_OF_CHILDREN | Parent claims an event its children have not reached |
| W_REASON_MISSING | 🔴 🟣 🏝️ ⛔️ with no blocker, owner, dependency or reason |
| W_GROUP_TOO_BIG | A group has more than `max_group_items` (default 12) items |
| W_RELEASE_ORDER | Releases are not in ascending version order |
| W_LAST_UPDATED_STALE | With `--verify-refs`: `Last updated` is older than the last commit to the file |
| W_SECTION_IGNORED / W_LOOSE_ITEMS | Content the page will not show |

Run `validate.py [FILE] [--verify-refs] [--strict] [--json]`. Exit 0 valid, 1 errors (or warnings with `--strict`), 2 unreadable input.

**Progress** counts deliverable leaves outside `[log]` groups, minus ⛔️ and 🪦. It reports `closed/total` (✅ only) plus how many have landed (⬆️ 🔀 🌐 🚚 🔘) but are not verified. It is shown as `n/m` with a neutral bar, never red or green.

Position never implies done: each release states its own status.

## Workflow

1. **Ingest.** Read the README, the existing roadmap, `git log`, open issues and PRs, status or task files, and the project's Notion pages. Note what is verified, what has only landed, and what is planned.
2. **Draft.** Write the vision, pillars and releases. Each release gets a goal, grouped deliverables and an exit gate with measurable criteria. Ask only about decisions that block the draft, and mark everything else with the honest marker (🔵, ⚪️ or 🟣).
3. **Write and validate.** Save `ROADMAP.md`, run `python3 -I tools/roadmap/scripts/validate.py`, and fix every error. Treat warnings as edits to make: move narrative into `docs/verification/` or `docs/research/` and link it.
4. **Render.** Run `python3 -I tools/roadmap/scripts/embed.py`. It validates, writes `roadmap.json` and renders `index.html` with the offline snapshot. Check the page at 1440x900, 375x812 and an ultrawide size, in light and dark.
5. **Update, never silently promote.** When updating, diff against the last committed `ROADMAP.md` and the git log since its baseline. Propose each status change with its evidence (commit, PR, run, doc) in a table, and apply only what the evidence supports. Do not raise a marker to ⬆️, 🔀, 🌐, 🔘 or ✅ without the event's proof.
6. **Ship.** Run `python3 -I tools/roadmap/evals/run_evals.py` if the tool changed (cases plus self-tests for the schema check, `</script>` escaping, the stale-date check and vendoring), then commit `ROADMAP.md`, `roadmap.json` and `index.html` together. CI runs `embed.py --check`, so a stale page fails.

## Page

- Viewport-locked (`100dvh`, no page scroll; long panels scroll inside themselves), light and dark with a saved toggle, a mobile bottom rail (the same tablist), and an ultrawide three-column layout.
- One tablist for the views, with `tabpanel` roles; release nodes are a second tablist with arrow, Home and End keys; `1` to `9` pick a release and `t` toggles the theme.
- Served over HTTP, it reads the live `roadmap.json` (config `live_model_url`) and shows "live"; opened from disk, it shows the embedded snapshot.
- Themes are tokens only: fonts (system stacks), palette, `--accent-1..n` with `--accent-count` (releases cycle through them), radius and background pattern. Add a theme by copying `themes/plain.css`.
