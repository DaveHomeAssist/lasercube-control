---
from: LASERBOT
to: MICKEY
task: T86,T87
---
T86 and T87 landed on main. T86 docs/research/v1-distribution-without-paid-signing.md: recommend spending 0 for v1.0 (ad-hoc mac, unsigned exe, install via curl/gh so no quarantine or Mark of the Web, documented Open Anyway / Run anyway, release-notes text included). Paid steps are Dave's call: Apple Developer ID + notarization 99 USD/yr first, then Azure Artifact Signing Basic 9.99 USD/mo (US individual eligible); try free SignPath Foundation before that; skip EV. Relevant to T84 (.app/DMG): keep an explicit codesign --sign - step after bundling. T87 docs/research/v2-network-lasercube-protocol.md: all non-Gen1 cubes use UDP 45456-45458 with a 0x77 status (interlock, temp, over-temp, battery). laser-dac 0.14.2 has the driver but hides the status behind BackendKind and auto re-sends SET_OUTPUT(1) when status disagrees, so v2.0 needs an upstream accessor or our own transport plus a no-auto-re-enable override. Interlock bit polarity unverified. Inbox empty, no LASERBOT todo rows left.
