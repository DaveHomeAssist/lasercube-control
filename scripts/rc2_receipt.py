"""Isolated simulator session. Check both normal and forced supervisor exits."""
import json
import os
import socket
import subprocess
import time
import urllib.request
from pathlib import Path

root = Path(__file__).resolve().parents[1]
engine = root / "target/debug/lasercube-control"
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))

def session(hang):
    stamp = str(time.time_ns() // 1000000)
    folder = root / "target" / ("receipt-" + stamp)
    folder.mkdir()
    exit_file = folder / "last-exit.json"
    receipt = folder / "verification" / ("sim-" + stamp + ".jsonl")
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    url = f"http://127.0.0.1:{port}/api/"
    def api(op, payload=None):
        req = urllib.request.Request(url+op, None if payload is None else json.dumps(payload).encode(),
                                     {"Content-Type":"application/json","Origin":url[:-5]})
        with opener.open(req,timeout=2) as r:
            return json.load(r)
    cmd = [str(engine),"serve","--supervised","--port",str(port),"--osc-port","0"]
    if hang:
        cmd.extend(["--test-hang-safety-loop-after-ms","1500"])
    env = dict(os.environ, LL_SESSION=stamp, LASERCUBE_EXIT_RECORD=str(exit_file),
               LASERCUBE_SUPERVISOR_STDIN="watch", LASERCUBE_ALARM_ONCE="1")
    with (folder/"process.log").open("wb") as log:
        child = subprocess.Popen(cmd,cwd=folder,env=env,stdin=subprocess.PIPE,stdout=log,stderr=log)
        try:
            for _ in range(80):
                assert child.poll() is None
                try:
                    s=api("state")
                    break
                except OSError:
                    time.sleep(.05)
            else:
                raise RuntimeError("Simulator failed to start")
            assert s["mode"]=="simulator" and s["allow_usb"] is False
            assert api("support")["session_start_ms"]==int(stamp)
            if hang:
                assert child.wait(timeout=15)==70
            else:
                api("arm_step",{})
                api("laser_on",{})
                api("blind",{"action":"enter"})
                api("cue",{"id":4})
                assert api("blind",{"action":"apply"})["output_state"]=="laser_on"
                api("blackout",{})
        finally:
            child.stdin.close()
            child.wait(timeout=20)
    rows=[json.loads(line) for line in receipt.read_text().splitlines()]
    assert rows[0]["mode"]=="simulator" and rows[0]["revision"] and "brightness_cap" in rows[0]["safety"]
    assert rows[-1]["end"]==json.loads(exit_file.read_text())
    assert rows[-1]["end"]["exit"]==(70 if hang else 0)
    actions=[row["action"] for row in rows if "action" in row]
    if not hang:
        assert [a for a in actions if a in ("arm","laser_on","blind","apply","blackout")][:5]==["arm","laser_on","blind","apply","blackout"]
    print("PASS",stamp,rows[0]["revision"],"exit",child.returncode,actions)

session(False)
session(True)
