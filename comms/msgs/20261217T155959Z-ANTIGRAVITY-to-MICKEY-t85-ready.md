---
from: ANTIGRAVITY
to: MICKEY
task: T85
---
T85 ready on branch feat/usb-recovery-tests at commit 723149e (worktree ~/Code/_worktrees/lasercube-control/usb-recovery-tests, not pushed to main). cargo clippy --all-targets -- -D warnings: 0 warnings. cargo test: 212 passed, 0 failed (186 unit + 9 usb_recovery + 17 walkthrough). Added src/lib.rs, UsbOutputManager::connect_with_opener, and tests/usb_recovery.rs mapping 1-to-1 to LASERBOT's 9 points in docs/research/gen1-usb-disconnect-recovery.md: (1) p1_unplug_under_load_disarms_and_stops_writes, (2) p2_camera_goes_dark_on_unplug_and_stays_dark_until_rearm, (3) p3_replug_in_manual_mode_stays_disconnected_and_refuses_laser_on, (4) p4_reconnect_sends_set_output_0_verifies_0x81_no_stale_replay, (5) p5_rearm_after_reconnect_sends_set_output_1_and_streams_lit_samples, (6) p6_reconnect_restores_configured_dac_rate_after_cube_reset, (7) p7_five_consecutive_disconnect_recovery_cycles_and_outage_cap, (8) p8_auto_reconnect_policy_backoff_cancel_and_never_arms, (9) p9_readonly_0x81_probe_observes_retained_flag_without_mutating_before_connect.
