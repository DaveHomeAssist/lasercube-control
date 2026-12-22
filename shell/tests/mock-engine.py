#!/usr/bin/env python3
"""Loopback test double for native shell transitions. No device access.

Python's HTTPServer.server_bind() calls socket.getfqdn() after bind() and
before listen(). On GitHub's macOS 15+ runners that reverse lookup can stall
~35 s while the socket stays bound but not listening. READY_WAIT is 20 s, and
each mode switch starts a fresh interpreter, so the USB replacement can miss
the ready window. Bind and listen here without the name lookup.

Watch stdin on a thread from process start so EOF still stops the double if
the HTTP loop is blocked. The shell never kills the supervisor.
"""
import json
import os
import socketserver
import sys
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer

args = sys.argv[1:]
assert args[0] == "serve" and "--supervised" in args
assert os.environ["LASERCUBE_SUPERVISOR_STDIN"] == "watch"
usb = "--allow-usb" in args
assert ("--lock-dir" in args) == usb
if usb:
    assert args[args.index("--lock-dir") + 1] == "/mock checkout"


def watch_stdin():
    try:
        while sys.stdin.buffer.read(1):
            pass
    except Exception:
        pass
    os._exit(0)


class Handler(BaseHTTPRequestHandler):
    timeout = 2

    def do_GET(self):
        assert self.path == "/api/state"
        body = json.dumps(dict(output_state="disarmed", allow_usb=usb)).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        assert self.path == "/api/disarm"
        self.send_response(200)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def log_message(self, fmt, *log_args):
        sys.stderr.write("%s - %s\n" % (self.address_string(), fmt % log_args))


class LoopbackHTTPServer(HTTPServer):
    def server_bind(self):
        socketserver.TCPServer.server_bind(self)
        host, port = self.server_address[:2]
        self.server_name = str(host)
        self.server_port = port


threading.Thread(target=watch_stdin, name="stdin-watch", daemon=True).start()
with LoopbackHTTPServer(
    ("127.0.0.1", int(args[args.index("--port") + 1])), Handler
) as server:
    server.serve_forever(poll_interval=0.2)
