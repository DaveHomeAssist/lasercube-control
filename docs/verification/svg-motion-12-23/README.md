# SVG motion engine, 12-23

Simulator only. Nothing here opened a USB device or changed `PAUSE.json`, and
no live output was checked. Design: spec v2 sections 5.3 to 5.6
(`docs/specs/media-picker-and-svg-motion-spec-v2.md`).

The first version of the engine came from PR #13 (Cursor Agent, `c938277`); its
engine part is in the history as `0d93034`. The motion editor in that PR (T205)
is not part of this.

All test runs are GitHub Actions runs, on macOS arm64 and Windows x64, with
Clippy at zero warnings. Nothing was compiled on the machine that wrote it.

## T202: bake core

Run [51311637128](https://github.com/DaveHomeAssist/lasercube-control/actions/runs/51311637128)
on `9435d17`: 504 library tests passed on each system, 0 failed.

The browser job of that run failed on two attempts, on a different check each
time: a 4 ms frame build reading in the simulator (11.8 ms, a single worst
case), then a click that timed out in the media browser checks, on a pad that
stayed hidden after **Assign to pad**. Both checks passed in the T203 run
below, which contains this commit.

The second one also stopped the T204 run once, and run
[51310125144](https://github.com/DaveHomeAssist/lasercube-control/actions/runs/51310125144)
at the same line on a branch without any of this code. It was a real fault in
the console, not in the bake: WebKit, the Mac app's engine, drops a click when
the button's label is written again before the release. It is fixed on main
(T248, `ade5e8c`).

| Check from the task row | Test in `src/motion.rs` unless named |
| --- | --- |
| Same input, same frames, on both systems | `a_bake_is_the_same_bits_every_time` compares a SHA-256 of every point with a stored one |
| A half drawn frame has about half the lit points | `half_a_drawing_has_half_the_points_at_the_same_spacing` |
| Path order stays the same in every frame | `the_drawing_order_never_changes` |
| Still SVG clips are unchanged | `golden_line_art_is_bit_identical_to_the_old_importer` in `tests/svg_import.rs`, not edited |
| Limits are refused with a reason | `limits_and_bad_recipes_are_refused_with_the_reason` |

Read against the PR #13 version, this one also:

- reads dash arrays, so dashed art stays dashed and dash reveals can work
  (`dashes_split_the_path_as_drawn`, `dash_offsets_path_length_and_scaled_shapes`);
- keeps a traced path visible before and after its trace, unless it waits
  between staggered turns (`draw_off_and_trace_light_the_right_piece`). The
  spec's own example would have been dark for its first four seconds;
- ties the drawing order to the shape and not to its place in a list, so a
  shape that goes dark no longer reshuffles the others.

These three were found by reading the PR's code, not by running it.

## T203: the SVG's own animations

Run [51312910994](https://github.com/DaveHomeAssist/lasercube-control/actions/runs/51312910994) on `be2639c`: every job passed,
with 520 library tests on each system. Rules in `src/smil.rs`; the bake reads them in `src/motion.rs`.

| Check from the task row | Test |
| --- | --- |
| Each element and `calcMode` at hand-computed places | `calc_modes_match_the_hand_computed_values`, `from_to_by_and_additive`, `begin_dur_end_repeat_and_fill`, `animate_transform_types`, `animate_motion_follows_the_path`, `set_paint_and_visibility`, `paths_points_and_dashes_change_shape` |
| An SVG that starts on a click warns and still bakes | `unsupported_timing_warns_and_still_bakes`, `unsupported_parts_warn_and_the_rest_runs` |
| Shapes without an `id` move too (PR #13 dropped them) | `a_moving_drawing_keeps_its_place_and_needs_no_id` |
| The common dash line drawing draws on | `the_common_line_drawing_trick_draws_on` |

Not supported, each with a warning: starts that wait for a click or another
animation, `accumulate="sum"`, `animateColor`, and CSS animations.

## T204: checks and `POST /api/motion`

Run [51324147526](https://github.com/DaveHomeAssist/lasercube-control/actions/runs/51324147526)
on `995b068`: every job passed, with 529 library tests on each system.

| Check from the task row | Test |
| --- | --- |
| A tiny draw-on head is flagged | `the_dry_run_names_the_frames_a_guard_would_blank`, `a_motion_bake_reports_the_dry_run_and_plays_on_a_pad` |
| Nothing changes output state, safety settings, scan rate or pads (S2, S3) | `motion_actions_never_touch_output_state_safety_or_pads`, disarmed and with the simulated laser on |
| A frame over 8,000 points is refused (S6) | `frames_with_too_many_points_are_refused_or_warned_about`, `motion_refusals_say_why` |
| A preview is the frame the bake makes | `a_preview_is_the_baked_frame` |
| A motion clip comes back from its SVG and recipe | `a_motion_item_is_kept_with_its_recipe_and_baked_again_from_it` |

The dry run is advice and never clears a frame: the output filter runs on every
frame at play time, whatever the dry run said.
