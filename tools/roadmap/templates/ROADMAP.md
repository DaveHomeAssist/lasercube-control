# Product Roadmap: Example Project

Last updated: 2026-12-20
Baseline commit: `abc1234` (`main`)

<!-- Preamble: "Key: value" lines become page metadata. List the keys to show
     in roadmap.config.json "meta_display". -->

## Vision

<!-- First paragraph is the positioning statement; **bold** words get the
     accent colour. -->
Build a **thing people trust** that starts small and scales.

### Facts
- Runs offline
- macOS and Windows

### Where we win
- **Short title** — one sentence on the advantage.

## Release 1.0: First Shippable Product
status: 🚧
tag: First shippable product
goal: One sentence on what this release proves.

<!-- Every item has an explicit marker in [ ]. Markers that claim an event
     (⬆️ pushed, 🔀 merged, 🌐 live, 🔘 validating, ✅ verified, 🚚 delivered,
     🧨 incident) must cite evidence: a `commit` hash in backticks, a
     [link](https://…), a repo path such as `docs/verification/run.md`, or a
     hidden note on the same line. Task-list boxes work too: [ ] is 🔵 and
     [x] is ✅. A parent may leave out its
     marker; it then rolls up from its children. A parent marked ✅ fails
     validation while any child is open. Keep items to one sentence; put the
     narrative in a linked doc. -->

### Shipped [log]
<!-- A group whose heading ends in [log] is history: shown, never counted. -->
- [🔀] **Core engine** — first cut on main. `abc1234`

### Deliverables
- [🚧] **Color balance** — per-channel min/max/gamma. `feat/color-balance`
  - [🔵] Hardware check
  - [⬆️] First cut <!-- evidence: def5678 -->
- [🟣] **Pick a packaging format** — the owner decides before the build.

### Exit gate
<!-- At least one criterion must be measurable: a number, a threshold, or a
     pass / zero / every test. -->
- [🔵] Test suite passes on macOS and Windows with 0 warnings
- [ ] 30-minute soak with zero buffer underruns

## Pillars

1. **Safety first** — one sentence.
2. **Evidence-gated shipping** — one sentence.
