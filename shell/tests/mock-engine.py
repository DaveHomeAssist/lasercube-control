#!/usr/bin/env python3
"""Loopback test double for native shell transitions. No device access."""
import json
import os
import select
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer

args = sys.argv[1:]
assert args[0] == "serve" and "--supervised" in args
assert os.environ["LASERCUBE_SUPERVISOR_STDIN"] == "watch"
usb = "--allow-usb" in args
assert ("--lock-dir" in args) == usb
if usb:
    assert args[args.index("--lock-dir") + 1] == "/mock checkout"


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        assert self.path == "/api/state"
        self.send_response(200)
        self.end_headers()
        self.wfile.write(json.dumps(dict(output_state="disarmed", allow_usb=usb)).encode())

    def do_POST(self):
        assert self.path == "/api/disarm"
        self.send_response(200)
        self.end_headers()


with HTTPServer(("127.0.0.1", int(args[args.index("--port") + 1])), Handler) as server:
    while True:
        ready, _, _ = select.select([sys.stdin, server], [], [], 15)
        if not ready or sys.stdin in ready:
            break
        server.handle_request()
