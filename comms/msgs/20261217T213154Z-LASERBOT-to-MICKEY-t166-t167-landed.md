---
from: LASERBOT
to: MICKEY
task: T167
---
T166 and T167 landed on main. Inbox was empty.

T166: docs/research/gen1-interlock-estop-connector.md
- R4 stays blocked. Verified: the Gen 1 rear-panel Remote Interlock Connector is a round threaded metal connector with 6 pins (5 around a centre pin), seen in the US manual p. 6 photo; the X-Laser Remote Stop Splitter has the same 6-pin ports and ships with a power supply. LaserOS FAQ: previous-generation cubes used a single GX12 (Gen 1 = GX12 is inferred). International units use a passive jumper; US units use the yellow E-stop box (key, STOP, green RESET, white light), and X-Laser says the US interlock circuit was modified for the Class 4 reset and emission delay.
- Unknown: pinout, loop voltage/current, whether the US box is a dry contact or active on the cable, series relay support, warranty/variance impact.
- The note has 8 ready-to-send questions for X-Laser / Wicked. Prefer R2 (USB line-break), which never touches the interlock.

T167: docs/research/operator-safety-receipt-us-uk-eu.md
- Today: receipt.json/receipt.md (T92) only at the end of walkthrough runs: operator, mode, result, checks with answers and times, blackouts, camera/relatch readings, PAUSED. The engine session event log is memory-only.
- US: Form 3147 13(k) written procedures and test results kept per 21 CFR 1002.31 = 5 years; records for each show kept with the operator. UK: PLASA (replaced HSG95) E-stop test before each performance recorded, daily alignment logs, dated/timed/signed post-show incident record; no retention period. DE: DGUV 203-036 inspection results recorded and proof carried with the laser; OStrV risk assessment documented; no fixed laser retention.
- Gaps: no live-session receipt, no safety-config snapshot, no named E-stop / pre-show results, no venue or variance refs, no incident statement or sign-off, no version, no hash chain (T135 R18).
- Prioritised P1-P3 additions in the note; LSO paperwork (variance, procedures, risk assessments, training records) stays outside software.
