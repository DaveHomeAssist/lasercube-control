#!/usr/bin/env python3
"""Fire every command in addresses.json at a SIMULATOR engine and check its effect.

Usage (simulator only, never --allow-usb; spare ports, never 8765/9000):
  cargo run -- serve --port 8799 --osc-port 9799
  python3 tools/osc-templates/osc_fire_check.py --port 8799 --osc-port 9799

Stdlib only. Exits 1 on any failure. It refuses to run against a server that
reports USB output, and it never arms: OSC cannot arm.
"""
import argparse, json, pathlib, socket, struct, sys, time, urllib.request

def osc_str(s):
    b = s.encode() + b"\0"
    return b + b"\0" * (-len(b) % 4)

def message(addr, arg=None):
    if arg is None:
        return osc_str(addr) + osc_str(",")
    if isinstance(arg, float):
        return osc_str(addr) + osc_str(",f") + struct.pack(">f", arg)
    if isinstance(arg, int):
        return osc_str(addr) + osc_str(",i") + struct.pack(">i", arg)
    return osc_str(addr) + osc_str(",s") + osc_str(arg)

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=8799)
    ap.add_argument("--osc-port", type=int, default=9799)
    a = ap.parse_args()
    if a.port in (8765, 8766) or a.osc_port == 9000:
        sys.exit("refusing: use spare simulator ports, not the show ports")
    base = f"http://127.0.0.1:{a.port}"
    state = lambda: json.load(urllib.request.urlopen(base + "/api/state", timeout=3))
    s0 = state()
    if (s0.get("live") or {}).get("usb_allowed"):
        sys.exit("refusing: this engine has USB output enabled; run it as a simulator")
    spec = json.loads((pathlib.Path(__file__).parent / "addresses.json").read_text())
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    fails = 0

    def fire(addr, arg, check, label):
        nonlocal fails
        sock.sendto(message(addr, arg), ("127.0.0.1", a.osc_port))
        deadline = time.time() + 1.5
        s = state()
        while not check(s) and time.time() < deadline:
            time.sleep(0.05)
            s = state()
        ok = check(s)
        fails += not ok
        print(f"{'PASS' if ok else 'FAIL'}  {addr} {'' if arg is None else arg}  ({label})")

    for c in spec["commands"]:
        addr, ex = c["address"], c.get("example")
        if addr in ("/lasercube/blackout", "/lasercube/disarm"):
            # Arm the simulator the way the console does (two steps), so the
            # stop has something to stop. OSC itself can never do this.
            for step in ("/api/arm_step", "/api/laser_on"):
                req = urllib.request.Request(base + step, data=b"{}", method="POST",
                    headers={"Content-Type": "application/json", "Origin": base})
                urllib.request.urlopen(req, timeout=3).read()
            lit = state()["output_state"]
            print(f"      simulator armed via the console API: output_state={lit}")
            if addr == "/lasercube/blackout":
                # T235: blackout cuts the light but stays ARMED.
                fire(addr, None, lambda s: s["output_state"] == "armed", "laser off, stays armed")
            else:
                fire(addr, None, lambda s: s["output_state"] == "disarmed", "output disarmed")
        elif addr.startswith("/lasercube/cue/"):
            n = int(addr.rsplit("/", 1)[1])
            fire(addr, None, lambda s, n=n: s["active_cue"] == n, f"active cue {n}")
        elif addr == "/lasercube/dimmer" and isinstance(ex, float):
            fire(addr, ex, lambda s, v=ex: abs(s["safety"]["brightness_cap"] - v) < 1e-3, f"dimmer {ex}")
        elif addr == "/lasercube/dimmer":
            fire(addr, ex, lambda s, v=ex: abs(s["safety"]["brightness_cap"] - v / 100) < 1e-3, f"dimmer {ex}%")
        elif addr == "/lasercube/mode":
            fire(addr, ex, lambda s, m=ex: s["op_mode"] == m and s["output_state"] == "disarmed", f"mode {ex}, disarmed")
        elif addr == "/lasercube/tap":
            fire(addr, None, lambda s: s["tempo"]["taps"] >= 1 and s["output_state"] == "disarmed", "tap counted, disarmed")
    # Lockout: no command may leave the engine armed or lit.
    s = state()
    ok = s["output_state"] == "disarmed"
    fails += not ok
    print(f"{'PASS' if ok else 'FAIL'}  OSC never armed the engine  (output_state={s['output_state']})")
    sock.sendto(message("/lasercube/mode", "show"), ("127.0.0.1", a.osc_port))
    print(f"\n{'All OSC commands fired and checked' if not fails else str(fails) + ' failed'}")
    sys.exit(1 if fails else 0)

if __name__ == "__main__":
    main()
