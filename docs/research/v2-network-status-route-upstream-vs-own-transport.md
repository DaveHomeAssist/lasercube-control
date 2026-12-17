# Research: v2.0 network status and no-auto-re-enable, upstream laser-dac PR vs our own UDP transport (T90)

Date: 2026-12-17. Author: LASERBOT. Task: T90 (v2.0 prep, follow-up to T87).
Code read: \`laser-dac-rs\` 0.14.2 (\`1a3eaf8\`, \`src/protocols/lasercube_network/\`, \`src/backend.rs\`, \`src/discovery.rs\`), our \`src/usb_output.rs\`, \`src/live.rs\`, \`src/reconnect.rs\`, \`Cargo.toml\`. Upstream project checked on GitHub and crates.io on 2026-12-17. Nothing was sent to any cube; we still have no network cube.

## Answer

- **Recommend Route A, staged: a small pinned patch of \`laser-dac\` carried in our repo now, offered upstream as a PR, with our own UDP transport only as a fallback.** The patch adds three things to \`laser-dac\` and changes no default: (1) a cloneable read-only status handle that survives \`BackendKind\` type erasure, (2) an opt-in "host-only enable" policy that stops the worker re-sending \`SET_OUTPUT(1)\`, and (3) a public way to build a \`LaserCubeNetworkBackend\` for a cube we found, so our verified backend can own it the way \`VerifiedLaserCubeBackend\` owns the USB \`Stream\`.
- **Why not pure upstream first:** we cannot ship a safety rule that waits on someone else's release. A pinned patch gives us the fix on day one and the PR is the exit from carrying it.
- **Why not our own UDP transport:** the network stack is about 4000 lines (discovery on every interface, ACK pacing, connection-mode profiles, packetizer, worker thread), it is still being tuned upstream (open PR #39 on Wi-Fi pacing), and we have no network cube to validate a rewrite. Rewriting it to change one branch and read one struct is the expensive way round.
- **Interlock bit polarity is UNVERIFIED.** Wicked names the flag \`interlock_enabled\`, but \`laser-dac\`'s own log calls the set bit "interlock OPEN". The API below keeps the raw bit and never maps it to "armed" or "tripped" until a network cube is tested with the E-stop in and out.

## What 0.14.2 actually does (evidence)

- **Status is parsed but hidden.** \`status.rs\` parses \`0x77\` into a public \`LaserCubeNetworkStatus\` (\`output_enabled\`, \`interlock_enabled\`, \`temperature_warning\`, \`over_temperature\`, \`packet_errors\`, \`battery_percent\`, \`temperature_c\`, serial, model). \`LaserCubeNetworkBackend::diagnostics()\` returns it inside \`LaserCubeNetworkDiagnostics\` (plus \`last_ack_age\`, \`last_full_info_age\`, \`last_comms_age\`, \`communication_stale\`). But the backend's constructor is \`pub(crate)\`, discovery builds it and hands back a type-erased \`BackendKind\` (\`src/discovery.rs\`, \`connect()\`), and \`BackendKind\` has no accessor or downcast. The \`transport\` module (\`TransportHandle\`, \`AddressedDevice\`) is private, so we cannot drive the worker ourselves without forking either.
- **Auto re-enable.** \`transport/worker.rs\` \`reconcile_output_enable()\`: on every \`0x77\` reply, if the cube reports output off while the worker intends on, it sends \`set_output(true)\` (twice, \`COMMAND_REPEAT_COUNT = 2\`), in **both** interlock branches. The opposite direction (cube reports on while intent is off) re-sends \`set_output(false)\`, which is safe and worth keeping. Test \`full_info_reconciles_lost_output_enable\` locks the re-enable in.
- **Polling cadence.** \`0x77\` is polled every 250 ms while inactive and every 2500 ms while active (\`FULL_INFO_POLL_ACTIVE\`). So while lit, status-driven reactions can lag up to about 2.5 s unless we ask for a faster poll.
- **Dead link.** \`COMMS_STALE_TIMEOUT\` is 6000 ms. Our UI-heartbeat watchdog spec is 1500 ms (\`WATCHDOG_SPEC\` in \`src/server.rs\`).
- **Startup is already safe.** \`startup_commands()\` sends \`SET_OUTPUT(0)\` first and deliberately no \`0x8D\` clear. The problem is only the reconcile while running.
- **No \`blank_frame()\` in \`laser-dac\`.** Ours (\`usb_output.rs\`) is a \`FrameSession\` presentation helper (one blanked point so later frames are not stuck pending) and works the same over any \`FifoBackend\`.

## Upstream feasibility (GitHub, checked 2026-12-17)

| Signal | Evidence | Reading |
|---|---|---|
| License | \`Cargo.toml\` and crates.io say MIT (README badge links a \`LICENSE\` file that is not in the tree) | patching and forking allowed |
| Activity | last push 2026-12-16 (PR #50 merged); releases 0.14.0 (2026-09-30), 0.14.1 (2026-10-11), 0.14.2 (2026-12-03) | maintained, releases every 1 to 2 months |
| Maintainer PRs | #48, #50 merged within about 20 and 6 minutes of opening | fast for insiders |
| Outside PRs | FelipeRomeroArt #40 and #41 opened 2026-08-27, merged 2026-09-30 (about 34 days) | an outside PR can wait a month |
| Network stack churn | open PR #39 "stabilize Wi-Fi transport pacing" (maintainer, opened 2026-08-16, still open, 9 files) | pacing is unsettled; a rewrite of ours would chase a moving target, and a fork patch on pacing code could conflict |
| Project size | 13 stars, 4 open issues | small; no guarantee of review timing |

Conclusion: upstream is worth asking, not worth blocking on.

## Side-by-side comparison

| Criterion | Route A: upstream PR (with pinned patch or fork until merged) | Route B: own UDP transport in \`lasercube-control\` |
|---|---|---|
| Expose \`0x77\` status (output, interlock raw bit, temp warning, over-temp, packet errors, battery, degC) | needs a new public handle; about 50 to 100 lines plus tests in \`laser-dac\` | yes, we parse it ourselves (\`LaserCubeNetworkStatus::parse\` is public and reusable, but the parser is trivial) |
| Turn off automatic \`SET_OUTPUT(1)\` re-send (T43 rule) | needs a policy flag in \`reconcile_output_enable()\`; default stays upstream behaviour | yes, simply never write it |
| Keep re-sending \`SET_OUTPUT(0)\` when the cube reports on while we intend off | already there, keep it | must be written |
| Link-loss timeout (1.5 s vs 6 s) | diagnostics already carry \`last_ack_age\` / \`last_comms_age\`; our feeder applies its own 1.5 s rule on top, no upstream change needed | we choose the timeout |
| Active-output status lag (2.5 s poll) | patch can add a poll-period option, or our handle requests a poll | we choose |
| \`blank_frame()\` / empty frames | presentation layer, ours already | same, ours |
| Pacing, discovery, ACK flow control, profiles | reused, tested upstream, including its future fixes | re-implemented and re-tested by us, with no network cube |
| Code we own | patch of roughly 150 to 250 lines in \`laser-dac\`, plus a verified backend in our repo of similar size to the USB one | roughly 2000 to 4000 lines plus tests |
| Upstream risk | PR may be slow or declined; then we keep the pinned patch (MIT) and rebase on upgrades | none, but we own every network bug |
| Fit with existing code | same pattern as v1.0: \`VerifiedLaserCubeBackend\` wraps \`laser-dac\` plumbing behind \`LaserCubeTransport\`, \`FrameSession\` and \`SafetyFilter\` stay unchanged | new transport type behind the same trait, but duplicates \`laser-dac\` |
| Multi-cube (v2.0 exit gate) | discovery and serial IDs reused | discovery must be rewritten too |

## Recommendation

**Route A, staged.** Exact boundary:

1. **Now (no upstream wait):** pin \`laser-dac\` 0.14.2 with a patch, either a fork commit via \`[patch.crates-io]\` or a vendored copy under \`vendor/laser-dac\`, holding only:
   - \`LaserCubeNetworkBackend\` exposes a cloneable \`LaserCubeNetworkMonitor\` (read-only snapshot of \`LaserCubeNetworkDiagnostics\`), obtainable **before** the backend is boxed into \`BackendKind\`;
   - \`OutputEnablePolicy { MirrorIntent, HostOnly }\`, default \`MirrorIntent\` (upstream behaviour unchanged); \`HostOnly\` skips only the \`set_output(true)\` branch of \`reconcile_output_enable()\`;
   - public constructor of \`LaserCubeNetworkBackend\` from a discovered cube (or a public discovery call returning the backend), so our code can set the policy and take the monitor before boxing;
   - optional: a \`0x77\` poll period while active (2500 ms is too slow for fault reactions).
2. **Offer the same patch upstream** as an opt-in PR with tests. If merged and released, drop the patch and depend on crates.io again. If declined or stale after one release cycle, keep the pinned patch; it is small and MIT.
3. **Our repo** gets \`VerifiedLaserCubeNetworkBackend\` in a new \`src/network_output.rs\`, mirroring \`usb_output.rs\`: connect sends \`SET_OUTPUT(0)\` and checks the next \`0x77\` output bit is 0; \`set_shutter(true)\` is refused unless \`SharedSafety\` is armed; any fault, stale link over 1.5 s, over-temperature, or unexpected output-on while DISARMED goes DISARMED and never re-enables.
4. **Fallback to Route B** only if the patch cannot be kept working across \`laser-dac\` upgrades (for example PR #39 lands and rewrites the worker in a way that fights the patch), or if hardware tests show the upstream pacing is unusable for us. Decide that with a network cube in hand, not before.

Not recommended: a side-channel status poll from our own socket while \`laser-dac\` streams. It might read \`0x77\`, but it cannot stop the worker's \`SET_OUTPUT(1)\` re-send, so it solves only half of T90.

## API sketch (grounded in \`src/usb_output.rs\`)

\`\`\`rust
// laser-dac (patched): additive, defaults unchanged
pub enum OutputEnablePolicy { MirrorIntent, HostOnly }

impl LaserCubeNetworkBackend {
    pub fn set_output_enable_policy(&mut self, p: OutputEnablePolicy);
    /// Cloneable, read-only. Take it before boxing into BackendKind.
    pub fn monitor(&self) -> LaserCubeNetworkMonitor;
}
#[derive(Clone)]
pub struct LaserCubeNetworkMonitor { /* Arc<SharedTransportState> */ }
impl LaserCubeNetworkMonitor {
    pub fn snapshot(&self) -> Option<LaserCubeNetworkDiagnostics>;
}

// lasercube-control: src/network_output.rs

/// Raw interlock bit from 0x77 byte 5 (bit 1 on firmware >= 0.13).
/// POLARITY UNVERIFIED: do not read this as armed or tripped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct InterlockRawBit(pub bool);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum InterlockState {
    /// No fresh 0x77 yet.
    NoStatus,
    /// Bit as reported; meaning unknown until tested on a network cube.
    UnknownPolarity(InterlockRawBit),
    /// Only constructed after a hardware test maps the polarity.
    Verified { satisfied: bool },
}

#[derive(Clone, Debug, Serialize)]
pub struct NetworkCubeStatus {
    pub output_enabled: bool,
    pub interlock: InterlockState,      // always UnknownPolarity(..) for now
    pub temperature_warning: bool,
    pub over_temperature: bool,
    pub packet_errors: u8,
    pub battery_percent: Option<u8>,    // None when 255 (on mains)
    pub temperature_c: i8,
    pub firmware: String,
    pub serial: String,
    pub model_name: String,
    pub age_ms: u64,                    // since this 0x77 arrived
}

/// Same shape as LaserCubeTransport, so the verified connect/disarm logic is shared.
pub trait LaserCubeNetworkTransport: Send {
    fn disable_output(&mut self) -> Result<(), TransportError>;          // SET_OUTPUT(0), sent twice
    fn enable_output_armed_only(&mut self) -> Result<(), TransportError>; // the ONLY SET_OUTPUT(1) path
    fn write_points(&mut self, pps: u32, points: &[LaserPoint]) -> Result<WriteOutcome, TransportError>;
    fn stop(&mut self) -> Result<(), TransportError>;
    /// Latest 0x77 snapshot from the monitor; never changes output.
    fn read_network_status(&mut self) -> Result<NetworkCubeStatus, TransportError>;
    /// Age of the last ACK or status packet, for our 1.5 s link rule.
    fn last_comms_age(&self) -> Option<Duration>;
}

pub const NETWORK_LINK_STALE: Duration = Duration::from_millis(1500);

pub struct VerifiedLaserCubeNetworkBackend { /* transport, monitor, safety, live, ... */ }
// connect():   SET_OUTPUT(0) x2, wait for 0x77 with output bit 0; mismatch => fault + DISARMED.
// set_shutter(false): SET_OUTPUT(0) x2, verify via next 0x77.
// set_shutter(true):  refused unless SharedSafety::is_armed().
// poll (feeder tick): over_temperature, last_comms_age > 1.5 s, or output_enabled while
//                     DISARMED => disarm, SET_OUTPUT(0), never SET_OUTPUT(1).
// Interlock bit: logged raw only; no state change keyed on it until polarity is verified.
\`\`\`

Tests to add with it (simulator, loopback mock cube like \`laser-dac\`'s \`MockDac\`): cube reports output off while we are lit, assert no \`0x80 0x01\` is sent; interlock bit flips either way, assert no \`SET_OUTPUT(1)\`; \`0x77\` stops for 1.5 s, assert DISARMED; connect with cube reporting output on, assert refused.

## Open items

- Interlock bit polarity: **UNVERIFIED** until a network cube is tested with the E-stop in and out (T87 gap 7).
- Whether a network cube drops output by itself on interlock open, and what it reports afterwards, is unknown.
- We have no network cube; a WiFi 1.2W or 2.5W is the cheapest test unit.

## Sources

- laser-dac-rs 0.14.2: https://github.com/ModulaserApp/laser-dac-rs (\`1a3eaf8\`): \`src/protocols/lasercube_network/{mod,status,diagnostics,backend,discovery}.rs\`, \`transport.rs\`, \`transport/{handle,worker,state}.rs\`, \`src/backend.rs\` (\`BackendKind\`), \`src/discovery.rs\`, \`Cargo.toml\`
- laser-dac-rs PRs and issues: https://github.com/ModulaserApp/laser-dac-rs/pulls (PRs #39, #40, #41, #48, #50); releases https://github.com/ModulaserApp/laser-dac-rs/releases; crates.io https://crates.io/crates/laser-dac
- Wicked libLaserdockCore: https://github.com/Wickedlasers/libLaserdockCore (\`c77cdc2\`), \`3rdparty/laserdocklib/src/LaserDockNetworkDevice.cpp\`
- Repo: \`docs/research/v2-network-lasercube-protocol.md\` (T87), \`docs/research/gen1-usb-disconnect-recovery.md\` (T43), \`src/usb_output.rs\`, \`src/live.rs\`, \`src/server.rs\` (\`WATCHDOG_SPEC\`), \`Cargo.toml\`
