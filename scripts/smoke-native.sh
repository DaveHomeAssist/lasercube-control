#!/usr/bin/env bash
# Smoke test the native shell + engine (simulator only; --allow-usb is never passed).
#
# Usage:
#   scripts/smoke-native.sh PATH
#
#   PATH is one of:
#     - a .dmg            (mounted read-only; uses "Laser Live.app" inside)
#     - a .app bundle     (uses Contents/MacOS)
#     - a directory holding lasercube-shell and lasercube-control
#
# Checks:
#   1. Layout: both binaries executable, THIRD-PARTY-NOTICES present (LGPL-2.1,
#      libusb source URL), codesign --verify --deep --strict on a .app (macOS).
#   2. lasercube-shell --version.
#   3. lasercube-shell --self-test on 18765/19000 (exit 0 = pass).
#   4. Crash test: lasercube-shell --headless on 18766/19001, wait for READY /
#      DISARMED, SIGKILL the shell, then the supervisor must see stdin EOF and
#      the port must stop answering within 10 s; no engine process for that
#      port may remain (best effort, needs pgrep).
#   5. Engine-only: lasercube-control serve on 18767/19002, /api/state reports
#      output_state=disarmed and allow_usb=false.
set -euo pipefail

if [[ $# -ne 1 ]]; then
  echo "usage: $0 DMG_OR_APP_OR_BINDIR" >&2
  exit 2
fi

TARGET="$1"
SELFTEST_PORT=18765
SELFTEST_OSC=19000
CRASH_PORT=18766
CRASH_OSC=19001
ENGINE_PORT=18767
ENGINE_OSC=19002

LOG_DIR="$(mktemp -d "${TMPDIR:-/tmp}/lasercube-native-smoke.XXXXXX")"
MNT=""
PIDS=()
FAILED=0

pass() { echo "PASS: $*"; }
fail() { echo "FAIL: $*"; FAILED=1; }
die() { echo "FAIL: $*"; exit 1; }

cleanup() {
  local pid
  for pid in "${PIDS[@]+"${PIDS[@]}"}"; do
    if kill -0 "$pid" 2>/dev/null; then
      kill -9 "$pid" 2>/dev/null || true
      wait "$pid" 2>/dev/null || true
    fi
  done
  if command -v pkill >/dev/null 2>&1; then
    pkill -9 -f "lasercube-control.*--port (${SELFTEST_PORT}|${CRASH_PORT}|${ENGINE_PORT})" 2>/dev/null || true
  fi
  if [[ -n "$MNT" ]]; then
    hdiutil detach "$MNT" -force >/dev/null 2>&1 || true
    rm -rf "$MNT"
  fi
}
trap cleanup EXIT

dump_log() {
  local f="$1"
  if [[ -f "$f" ]]; then
    echo "----- $(basename "$f") -----"
    tail -n 80 "$f" || true
    echo "-----"
  fi
}

# Run a command with a time limit (macOS has no coreutils `timeout`).
run_with_timeout() {
  local secs="$1"; shift
  local pid rc=0 watcher
  "$@" &
  pid=$!
  (
    for _ in $(seq 1 "$secs"); do
      sleep 1
      kill -0 "$pid" 2>/dev/null || exit 0
    done
    echo "TIMEOUT after ${secs}s: $*" >&2
    kill -9 "$pid" 2>/dev/null || true
  ) &
  watcher=$!
  wait "$pid" || rc=$?
  kill "$watcher" 2>/dev/null || true
  wait "$watcher" 2>/dev/null || true
  return "$rc"
}

state_body() {
  # curl sets Host: 127.0.0.1:PORT, which the server's Host check accepts.
  curl -fsS -m 2 "http://127.0.0.1:$1/api/state" 2>/dev/null
}

port_answers() {
  curl -s -o /dev/null -m 1 "http://127.0.0.1:$1/api/state" 2>/dev/null
}

engine_procs_on_port() {
  pgrep -f "lasercube-control.*--port $1( |$)" 2>/dev/null || true
}

# --- Resolve the binary directory -------------------------------------------
APP=""
case "$TARGET" in
  *.dmg)
    MNT="$(mktemp -d "${TMPDIR:-/tmp}/lasercube-dmg-smoke.XXXXXX")"
    hdiutil attach -nobrowse -readonly -mountpoint "$MNT" "$TARGET" >/dev/null
    APP="$MNT/Laser Live.app"
    test -L "$MNT/Applications" && pass "DMG has /Applications shortcut" || fail "DMG missing /Applications shortcut"
    BINDIR="$APP/Contents/MacOS"
    ;;
  *.app|*.app/)
    APP="${TARGET%/}"
    BINDIR="$APP/Contents/MacOS"
    ;;
  *)
    BINDIR="$TARGET"
    ;;
esac

SHELL_BIN="$BINDIR/lasercube-shell"
ENGINE_BIN="$BINDIR/lasercube-control"

# --- 1. Layout ----------------------------------------------------------------
[[ -x "$SHELL_BIN" ]] || die "missing or not executable: $SHELL_BIN"
[[ -x "$ENGINE_BIN" ]] || die "missing or not executable: $ENGINE_BIN"
pass "binaries present: $BINDIR"

NOTICES=""
for candidate in "$BINDIR/THIRD-PARTY-NOTICES" "$BINDIR/../Resources/THIRD-PARTY-NOTICES"; do
  if [[ -f "$candidate" ]]; then NOTICES="$candidate"; break; fi
done
if [[ -z "$NOTICES" ]]; then
  fail "THIRD-PARTY-NOTICES not found next to the binaries or in Resources"
elif grep -q "LGPL-2.1" "$NOTICES" && grep -q "https://github.com/libusb/libusb" "$NOTICES"; then
  pass "THIRD-PARTY-NOTICES has LGPL-2.1 and libusb source URL"
else
  fail "THIRD-PARTY-NOTICES missing LGPL-2.1 or libusb source URL"
fi

if [[ -n "$APP" ]]; then
  if /usr/libexec/PlistBuddy -c "Print :CFBundleExecutable" "$APP/Contents/Info.plist" 2>/dev/null | grep -qx "lasercube-shell"; then
    pass "Info.plist CFBundleExecutable=lasercube-shell"
  else
    fail "Info.plist CFBundleExecutable is not lasercube-shell"
  fi
  if codesign --verify --deep --strict "$APP"; then
    pass "codesign --verify --deep --strict"
  else
    fail "codesign verification failed"
  fi
fi

# --- 2. --version -------------------------------------------------------------
if VERSION_OUT="$(run_with_timeout 15 "$SHELL_BIN" --version)"; then
  pass "lasercube-shell --version: $VERSION_OUT"
else
  fail "lasercube-shell --version"
fi

# --- 3. --self-test -----------------------------------------------------------
echo "== self-test on port $SELFTEST_PORT"
SELFTEST_LOG="$LOG_DIR/self-test.log"
if run_with_timeout 90 "$SHELL_BIN" --self-test --port "$SELFTEST_PORT" --osc-port "$SELFTEST_OSC" >"$SELFTEST_LOG" 2>&1; then
  cat "$SELFTEST_LOG"
  pass "lasercube-shell --self-test"
else
  dump_log "$SELFTEST_LOG"
  fail "lasercube-shell --self-test (nonzero exit)"
fi
if port_answers "$SELFTEST_PORT"; then
  fail "port $SELFTEST_PORT still answering after --self-test"
fi

# --- 4. Crash test (SIGKILL the shell) ----------------------------------------
echo "== crash test on port $CRASH_PORT"
HEADLESS_LOG="$LOG_DIR/headless.log"
"$SHELL_BIN" --headless --port "$CRASH_PORT" --osc-port "$CRASH_OSC" >"$HEADLESS_LOG" 2>&1 </dev/null &
SHELL_PID=$!
PIDS+=("$SHELL_PID")

READY=0
for _ in $(seq 1 150); do  # up to ~30 s
  if grep -q '^READY port=' "$HEADLESS_LOG" 2>/dev/null; then
    READY=1; break
  fi
  if BODY="$(state_body "$CRASH_PORT")" && echo "$BODY" | grep -q '"output_state":"disarmed"'; then
    READY=1; break
  fi
  if ! kill -0 "$SHELL_PID" 2>/dev/null; then
    break
  fi
  sleep 0.2
done

if [[ "$READY" -ne 1 ]]; then
  dump_log "$HEADLESS_LOG"
  fail "--headless never became READY / DISARMED on $CRASH_PORT"
else
  pass "--headless READY on $CRASH_PORT"
  if BODY="$(state_body "$CRASH_PORT")"; then
    echo "$BODY" | grep -q '"output_state":"disarmed"' && pass "headless engine DISARMED" || fail "headless engine not DISARMED"
    echo "$BODY" | grep -q '"allow_usb":false' && pass "headless engine allow_usb=false" || fail "headless engine allow_usb not false"
  else
    fail "/api/state on $CRASH_PORT did not answer after READY"
  fi

  kill -9 "$SHELL_PID" 2>/dev/null || true
  wait "$SHELL_PID" 2>/dev/null || true
  echo "   killed shell pid $SHELL_PID with SIGKILL"

  CLOSED=0
  for _ in $(seq 1 50); do  # 10 s
    if ! port_answers "$CRASH_PORT"; then
      CLOSED=1; break
    fi
    sleep 0.2
  done
  if [[ "$CLOSED" -eq 1 ]]; then
    pass "port $CRASH_PORT closed after the shell was killed"
  else
    dump_log "$HEADLESS_LOG"
    fail "port $CRASH_PORT still answering 10 s after the shell was killed"
  fi

  if command -v pgrep >/dev/null 2>&1; then
    LEFT=""
    for _ in $(seq 1 25); do  # 5 s more for the processes to exit
      LEFT="$(engine_procs_on_port "$CRASH_PORT")"
      [[ -z "$LEFT" ]] && break
      sleep 0.2
    done
    if [[ -z "$LEFT" ]]; then
      pass "no lasercube-control process left for port $CRASH_PORT"
    else
      ps -o pid,command -p "$(echo $LEFT | tr ' ' ',')" 2>/dev/null || true
      fail "lasercube-control process(es) still running for port $CRASH_PORT: $LEFT"
    fi
  else
    echo "SKIP: pgrep not available; process check skipped"
  fi
fi

# --- 5. Engine-only smoke -----------------------------------------------------
echo "== engine-only serve on port $ENGINE_PORT"
ENGINE_LOG="$LOG_DIR/engine.log"
"$ENGINE_BIN" serve --port "$ENGINE_PORT" --osc-port "$ENGINE_OSC" >"$ENGINE_LOG" 2>&1 </dev/null &
ENGINE_PID=$!
PIDS+=("$ENGINE_PID")
BODY=""
for _ in $(seq 1 100); do  # ~15 s
  if BODY="$(state_body "$ENGINE_PORT")"; then break; fi
  BODY=""
  sleep 0.15
done
if [[ -z "$BODY" ]]; then
  dump_log "$ENGINE_LOG"
  fail "engine /api/state did not respond on $ENGINE_PORT"
else
  echo "$BODY" | grep -q '"output_state":"disarmed"' && pass "engine DISARMED" || fail "engine not DISARMED"
  echo "$BODY" | grep -q '"allow_usb":false' && pass "engine allow_usb=false" || fail "engine allow_usb not false"
fi
kill "$ENGINE_PID" 2>/dev/null || true
wait "$ENGINE_PID" 2>/dev/null || true

echo
if [[ "$FAILED" -ne 0 ]]; then
  echo "FAIL: native smoke test ($TARGET)"
  exit 1
fi
echo "PASS: native smoke test ($TARGET)"
