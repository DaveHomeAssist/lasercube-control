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
xcrun simctl boot "$phone" || true; xcrun simctl boot "$watch" || true
xcrun simctl bootstatus "$phone"; xcrun simctl bootstatus "$watch"
# Two simulators booted together can need a while to find each other.
for i in $(seq 1 60); do
  link=$(xcrun simctl list pairs | grep -B0 "active" | head -1); [[ $link == *"active, connected"* ]] && break; sleep 2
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
from_watch() { curl -fsS "$LC_BASE/api/events" | python3 -c 'import json,sys; print(sum(e["count"] for e in json.load(sys.stdin)["events"] if e["source"]=="remote" and e["kind"]=="blackout"))'; }

light
# A code lasts two minutes and starting the simulators can take longer.
LC_QR=$(post /api/remote '{"action":"pair"}' | python3 -c 'import json,sys; print(json.load(sys.stdin)["qr"])')
xcrun simctl launch "$phone" $P -pair "$LC_QR"; sleep 12; shot "$phone" phone
for page in 1 2 0; do watch -page $page; sleep 20; light; sleep 4; shot "$watch" "watch-$page"; done

light; echo "engine: $(state)"
for try in 1 2 3; do # the link between two simulators can take a while to form
  watch -press blackout; sleep 4; light; sleep 9; shot "$watch" watch-dark
  [ "$(from_watch)" -ge 1 ] && break
done
echo "engine after Blackout on the watch: $(state), $(from_watch) from the watch"
[ "$(from_watch)" -ge 1 ] || {
  xcrun simctl list pairs
  xcrun simctl spawn "$watch" log show --last 4m --info --predicate 'subsystem == "com.systembydave.laserlive"' | tail -40
  echo "Blackout did not reach the engine"; exit 1
}

# With nobody listening, the same press must end on the E-stop screen.
post /api/inputs '{"input":"watch","enabled":false}' >/dev/null
watch -press blackout; sleep 12; shot "$watch" watch-alarm
xcrun simctl ui "$phone" appearance dark; sleep 2; shot "$phone" phone-dark
