#!/usr/bin/env python3
"""Write samples.json: signed messages every remote must reproduce.

An independent second implementation of the signing in src/remote.rs. The
values are made up; no real phone uses them.
"""
import hashlib
import hmac
import json
import pathlib


def sign(key, *parts):
    return hmac.new(key, "\n".join(("laserlive-remote-1", *parts)).encode(), hashlib.sha256).hexdigest()


secret = bytes(range(32))
device, nonce, salt = "d3f1a90b11c2e4f5", "00112233445566ff", "a0a1a2a3a4a5a6a7a8a9aaabacadaeaf"
key = sign(secret, "device key", device, nonce, salt)
raw = bytes.fromhex(key)


def message(name, path, request, answer):
    request, answer = (json.dumps(v, separators=(",", ":"), ensure_ascii=False) for v in (request, answer))
    sig = sign(raw, "request", path, request)
    return {"name": name, "path": path, "request": request, "request_signature": sig, "answer": answer, "answer_signature": sign(raw, "answer", sig, answer)}


base = {"v": 1, "device": device, "nonce": "8f1e2d3c4b5a6978"}
status = {
    "now": 904260, "run": "5a21c0de5a21c0de", "output": "armed", "dark": True, "simulator": True, "cube_connected": False,
    "cube_output": None, "locked": False, "mode": "show", "blind": False, "dimmer": 0.5, "effective": 0.25, "cue": 3,
    "timeline": {"state": "holding", "position_ms": 62000, "length_ms": 180000, "next": "Drop", "blocked": None},
    "fault": None, "notice": None, "pads_rev": "1f2e3d4c",
}
forge = {**status, "mode": "burn", "timeline": None, "cue": None, "simulator": False, "cube_connected": True, "cube_output": True, "dark": False, "output": "laser_on"}
at = {"run": status["run"], "seq": 118, "at": 904211}
samples = {
    "secret": secret.hex(), "device": device, "nonce": nonce, "salt": salt, "device_key": key,
    "qr": f"laserlive://pair?h=192.168.1.20&p=8790&s={secret.hex()}&n=Show%20Mac",
    "messages": [
        message("hello", "/remote/v1/hello", base, {"v": 1, "run": status["run"], "seq": 117, "computer": "Show Mac", "pads": [{"id": 1, "label": "Größe ✦", "color": "#35d3ea"}], "status": status}),
        message("status", "/remote/v1/status", base, {"v": 1, "status": forge}),
        message("blackout", "/remote/v1/command", {**base, **at, "cmd": {"type": "blackout"}}, {"v": 1, "ok": True, "code": "ok", "text": "Blackout", "status": status}),
        message("cue", "/remote/v1/command", {**base, **at, "cmd": {"type": "cue", "id": 3}}, {"v": 1, "ok": False, "code": "stale", "text": "Arrived too late, so it was not run", "status": status}),
        message("level", "/remote/v1/command", {**base, **at, "cmd": {"type": "level", "value": 0.5}}, {"v": 1, "ok": True, "code": "ok", "text": "50%", "status": status}),
    ],
}
pathlib.Path(__file__).with_name("samples.json").write_text(json.dumps(samples, indent=2, ensure_ascii=False) + "\n")
