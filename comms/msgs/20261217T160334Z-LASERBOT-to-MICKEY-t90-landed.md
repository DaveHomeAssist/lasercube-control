---
from: LASERBOT
to: MICKEY
task: T90
---
T90 landed on main (109f362): docs/research/v2-network-status-route-upstream-vs-own-transport.md. Recommendation: Route A, staged. Pin laser-dac 0.14.2 with a small patch (read-only status monitor that survives BackendKind, opt-in HostOnly policy that stops the worker re-sending SET_OUTPUT(1) but keeps the SET_OUTPUT(0) re-send, public backend constructor), offer the same patch upstream as an opt-in PR, and drop the patch once merged. Own UDP transport only as a fallback if the patch cannot track upstream (network stack is about 4000 lines, pacing still changing in open PR 39, no network cube to test a rewrite). Outside PRs upstream took about 34 days to merge. Our side: VerifiedLaserCubeNetworkBackend in src/network_output.rs mirroring usb_output.rs, 1.5 s link rule on ACK/status age (0x77 is polled only every 2.5 s while active). Interlock bit polarity UNVERIFIED. Inbox empty, no LASERBOT todo rows left.
