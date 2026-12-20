# Reconciliation: Perplexity roadmap-builder proposal vs this tool (2026-12-20)

The proposal was written without reading `scripts/roadmap_core.py`. This table records what was already here, what was added on `claude/roadmap-builder-validator`, and what was kept different on purpose.

| Proposal rule | Before | Now |
|---|---|---|
| Explicit `[marker]` per item, unknown marker is an error | E_STATUS_UNKNOWN, E_STATUS_MISSING | unchanged |
| Evidence for ⬆ 🔀 🌐 ✅ | yes, plus 🔘 | also 🚚 and 🧨 |
| Evidence via `<!-- evidence: … -->` | comments were dropped, so a ✅ with a comment failed | accepted as hidden evidence |
| Gate checkboxes `[ ]` / `[x]` | rejected as unknown markers | `[ ]` = 🔵, `[x]` = ✅ (needs evidence) |
| Blocker, owner, dependency or reason for 🔴 🟣 🏝 ⛔ | not checked | W_REASON_MISSING (warning, so existing roadmaps stay valid) |
| Parent ✅ with an open child fails | E_PARENT_DONE_OPEN_CHILD | unchanged |
| Measurable gate | E_GATE_NOT_MEASURABLE | unchanged |
| Bad nesting is an error | silently re-parented | E_BAD_NESTING |
| Duplicate release version | not checked | E_RELEASE_DUPLICATE |
| Versions ascending | not checked | W_RELEASE_ORDER |
| More than 12 items in a group | not checked | W_GROUP_TOO_BIG (`max_group_items`) |
| Stale `Last updated` | not checked | W_LAST_UPDATED_STALE with `--verify-refs`, compared with the last commit to the roadmap file |
| Release with no gate is a warning | E_GATE_MISSING (error) | kept as an error: stricter than the proposal |
| Schema validates the built model | schema existed, nothing enforced it | stdlib subset checker, E_SCHEMA when the model drifts |
| `validate.py ROADMAP.md` | `--source` only | positional file accepted too |
| Config keys `output`, `maxItemChars` | snake_case only | camelCase aliases accepted |
| `</script>` neutralized | yes (`<` escaped in embedded JSON) | now covered by a self-test |

Kept different on purpose:

- **Model shape.** The proposal's schema (`project`, `updated`, `baseline`, `criterion.met`) does not match the model the renderer reads. Changing it would break `index.html` and `roadmap.json`. The existing schema stays the contract; E_SCHEMA now enforces it.
- **Tabs.** The proposal bans tabs. Dave's earlier review asked that tabs not break parsing, so a tab counts as 4 spaces.
- **Themes.** Tokens stay in `themes/*.css` (CSS custom properties) rather than JSON, which keeps the renderer a plain string substitution.
- **Live source.** The page loads the live `roadmap.json`, not the raw `ROADMAP.md`, so parsing happens once in Python with the same rules the validator uses.

Not done:

- **PR merged check.** "The PR is merged" needs the GitHub API and network access, so a PR link counts as evidence by its presence only.
- **Bundled scripts in the saved skill.** The saved skill can hold only SKILL.md. Its "Getting the scripts" section points to this repo and `scripts/vendor.py`.
