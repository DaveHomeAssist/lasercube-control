#!/usr/bin/env bash
# The real apps in a paired iPhone and watch simulator, against the engine that
# scripts/with_remote.js started. Fails unless a Blackout pressed in the
# watch app reaches the engine. Usage: watch_screens.sh <derived data> <folder for pictures>
set -euo pipefail
apps=$1/Build/Products/Debug-iphonesimulator out=$2
phone_app="$apps/Laser Live.app"
watch_app=$(find "$phone_app/Watch" -maxdepth 1 -name '*.app')
mkdir -p "$out"

read -r watch phone < <(xcrun simctl list pairs -j | python3 -c '
import json,sys
p=[v for v in json.load(sys.stdin)["pairs"].values() if "unavailable" not in v["state"]]
print(p[0]["watch"]["udid"],p[0]["phone"]["udid"]) if p else print("none none")')
if [ "$watch" = none ]; then
  read -r wt wr pt pr < <(python3 - <<'PY'
import json,subprocess
l=lambda k:json.loads(subprocess.check_output(["xcrun","simctl","list",k,"-j"]))[k]
def pick(o,fam):
    r=[r for r in l("runtimes") if r["isAvailable"] and r["platform"]==o][-1]
    return [d["identifier"] for d in r["supportedDeviceTypes"] if d["productFamily"]==fam][-1],r["identifier"]
print(*pick("watchOS","Apple Watch"),*pick("iOS","iPhone"))
PY
)
  watch=$(xcrun simctl create LaserWatch "$wt" "$wr"); phone=$(xcrun simctl create LaserPhone "$pt" "$pr")
  xcrun simctl pair "$watch" "$phone"
fi
xcrun simctl shutdown "$watch" 2>/dev/null || true; xcrun simctl shutdown "$phone" 2>/dev/null || true
xcrun simctl bootstatus "$phone" -b >/dev/null; xcrun simctl bootstatus "$watch" -b >/dev/null
# Two simulators booted together can need a while to find each other.
for i in $(seq 1 30); do
  link=$(xcrun simctl list pairs | grep -B1 "$watch" | head -1); [[ $link == *"active, connected"* ]] && break; sleep 2
done
echo "pair: $link"
xcrun simctl install "$phone" "$phone_app"; xcrun simctl install "$watch" "$watch_app"

P=com.systembydave.laserlive W=com.systembydave.laserlive.watch
shot() { xcrun simctl io "$1" screenshot "$out/$2.png"; }
post() { curl -fsS -H "Origin: $LC_BASE" -H 'Content-Type: application/json' -d "$2" "$LC_BASE$1"; }
state() { curl -fsS "$LC_BASE/api/state" | python3 -c 'import json,sys; print(json.load(sys.stdin)["output_state"])'; }

watch() { xcrun simctl launch --terminate-running-process "$watch" $W "$@"; }

# What a person does at the console; the watch can't. A busy runner can miss
# the heartbeat and trip the watchdog, so this runs again before each step.
light() {
  [ "$(state)" = laser_on ] && return
  post /api/arm_step '{}' >/dev/null; post /api/cue '{"id":3}' >/dev/null; post /api/laser_on '{}' >/dev/null
}
# Blackouts from the watch that cut a lit laser.
from_watch() { curl -fsS "$LC_BASE/api/events" | python3 -c 'import json,sys; print(sum(e["count"] for e in json.load(sys.stdin)["events"] if e["source"]=="remote" and "laser off" in e["message"]))'; }

# A code lasts two minutes and a first start here can take longer.
xcrun simctl launch "$phone" $P
light
LC_QR=$(post /api/remote '{"action":"pair"}' | python3 -c 'import json,sys; print(json.load(sys.stdin)["qr"])')
xcrun simctl launch --terminate-running-process "$phone" $P -pair "$LC_QR"; sleep 12; shot "$phone" phone

# Nothing relights the laser after the press, so it has to be dark at the end.
events() { curl -fsS "$LC_BASE/api/events" | python3 -c '
import json,sys
for e in json.load(sys.stdin)["events"][-14:]: print("  %.1fs %s %s x%d" % (e["t_secs"], e["source"], e["message"][:90], e["count"]))'; }
# The link between two simulators can drop, and a stalled runner can trip the
# watchdog before the watch gets there, so it may take more than one try.
for try in 1 2 3 4; do
  light; echo "engine before: $(state)"
  watch -press blackout
  for i in $(seq 1 30); do [ "$(from_watch)" -ge 1 ] && break 2; sleep 1; done
done
sleep 3; shot "$watch" watch-dark
echo "engine after Blackout on the watch: $(state)"; events
xcrun simctl list pairs
xcrun simctl spawn "$watch" log show --last 5m --info --predicate 'subsystem == "com.systembydave.laserlive"' | cut -c1-300 | tail -25
[ "$(from_watch)" -ge 1 ] && [ "$(state)" != laser_on ] || { echo "No Blackout from the watch cut the light and kept it off"; exit 1; }

# The pages with live data. One start, a picture every few seconds.
watch -tour
for i in $(seq 10 24); do light; shot "$watch" "watch-tour-$i"; sleep 4; done
xcrun simctl spawn "$phone" log show --last 6m --info --predicate 'subsystem == "com.systembydave.laserlive"' | cut -c1-34,110-300 | tail -90
xcrun simctl spawn "$watch" log show --last 2m --info --predicate 'subsystem == "com.systembydave.laserlive"' | cut -c1-34,110-300 | tail -30

# With nobody listening, the same press must end on the E-stop screen.
post /api/inputs '{"input":"watch","enabled":false}' >/dev/null
watch -press blackout; sleep 28; shot "$watch" watch-alarm
xcrun simctl ui "$phone" appearance dark; sleep 2; shot "$phone" phone-dark
