# Specs

Every version of a spec is its own file and is never edited after it is
superseded. A new version is a new file with the next number, a header
(version, date, status, source) and a new row at the top of the spec's change
log. The older file's status changes to "superseded by vN"; nothing else in it
changes.

## Laser Live UI spec

Source: Claude Doc "Laser Live UI spec v2",
<https://claude.ai/artifact/RGVF5apPyBdizvfNhTu5KL> (doc id
`c484e3bc-ad30-4274-8ec9-f863f74e72b7`). The files below are verbatim copies of
the doc's revisions; the doc stays the working copy.

| Version | Date | Status | File | Doc revision | Summary |
|---|---|---|---|---|---|
| v2 | 2026-12-18 | current | [laser-live-ui-spec-v2.md](laser-live-ui-spec-v2.md) | 6 | Rebuilt on the AV by Dave design system (Gaffer dark theme tokens), suite fonts, colors, spacing and control sizes; Live green, Forge blue, Blind violet. |
| v1 | 2026-12-18 | superseded by v2 | [laser-live-ui-spec-v1.md](laser-live-ui-spec-v1.md) | 1 | First draft: pro show-control look with its own palette and the teal, violet and orchid mode colors. |

How the doc got here (from the doc's revision history, 2026-12-18):

- Revision 1: v1, first draft.
- Revisions 2 to 4: the AV by Dave rewrite (target, type, color, spacing,
  "What stays", Blind Apply color) went in while the title still read "v1".
  This is why the version was not bumped at first; see
  [DECISIONS.md](../DECISIONS.md) L20.
- Revision 5: title renamed to v2.
- Revision 6: "Version 2" line and the Change log section added.

Known leftovers in v2, recorded here rather than edited into the copy: the
Stage section still says the Blind staged edit has an "orchid" inset border,
while the Color section moves Blind to `--state-automated` violet. The code on
main uses the AV by Dave "Stage Slate" theme name (`904bca1`); see
[DECISIONS.md](../DECISIONS.md) note 1.

A read-only review of the code against v2 is running separately; its gap list
is not part of this folder.
