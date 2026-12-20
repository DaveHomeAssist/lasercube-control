"""Optional isolated 64-bit NDI® v6 receiver. https://ndi.video/
NDI® is a registered trademark of Vizrt NDI AB. No bundled library.
"""
import ctypes as c
import json
import os
import re
from pathlib import Path
import struct
import sys
import time

from engine import dimensions, MAX

HEADER = struct.Struct("<QIIq")
Int, Ptr, Str = c.c_int32, c.c_void_p, c.c_char_p


class Source(c.Structure):
    _fields_ = [("name", Str), ("address", Str)]


class Settings(c.Structure):
    _fields_ = [("source", Source), ("colour", Int), ("bandwidth", Int),
                ("fields", c.c_bool), ("name", Str)]


class Frame(c.Structure):
    _fields_ = [("w", Int), ("h", Int), ("fourcc", c.c_uint32), ("num", Int),
                ("den", Int), ("aspect", c.c_float), ("kind", Int),
                ("timecode", c.c_int64), ("data", Ptr), ("stride", Int),
                ("metadata", Ptr), ("timestamp", c.c_int64)]


def runtime():
    path = Path(os.environ.get("LASER_SIM_NDI_LIBRARY", ""))
    if not path.is_absolute() or not path.is_file() or c.sizeof(Ptr) != 8:
        raise RuntimeError("Select a trusted 64-bit v6 runtime")
    lib = c.CDLL(str(path))
    for name, result, params in [
        ("version", Str, []), ("initialize", c.c_bool, []), ("destroy", None, []),
        ("find_create_v2", Ptr, [Ptr]), ("find_destroy", None, [Ptr]),
        ("find_wait_for_sources", c.c_bool, [Ptr, Int]),
        ("find_get_current_sources", c.POINTER(Source), [Ptr, c.POINTER(c.c_uint32)]),
        ("recv_create_v3", Ptr, [c.POINTER(Settings)]), ("recv_destroy", None, [Ptr]),
        ("recv_capture_v3", Int, [Ptr, c.POINTER(Frame), Ptr, Ptr, Int]),
        ("recv_free_video_v2", None, [Ptr, c.POINTER(Frame)])]:
        fn = getattr(lib, "NDIlib_"+name)
        fn.restype, fn.argtypes = result, params
    if not re.search(rb"(?<![0-9.])6\.\d+", lib.NDIlib_version() or b"") or not lib.NDIlib_initialize():
        raise RuntimeError("Incompatible runtime")
    return lib


def discover(lib):
    finder = lib.NDIlib_find_create_v2(None)
    if not finder:
        raise RuntimeError("Discovery failed")
    try:
        until = time.monotonic()+1.5
        while time.monotonic() < until:
            lib.NDIlib_find_wait_for_sources(finder, 200)
        n = c.c_uint32()
        data = lib.NDIlib_find_get_current_sources(finder, c.byref(n))
        if n.value > 512 or (n.value and not data):
            raise ValueError("Invalid source list")
        return [[data[i].name.decode(), (data[i].address or b"").decode()]
                for i in range(n.value) if data[i].name]
    finally:
        lib.NDIlib_find_destroy(finder)


# Native 16-bit lookup for (channel, alpha) pairs.
_ALPHA = bytes(a*v//255 for a in range(256) for v in range(256))


def pixels(f, width):
    dimensions(f.w, f.h)
    fmt = f.fourcc.to_bytes(4, "little")
    if (fmt not in (b"BGRX", b"BGRA") or not f.data or f.stride < f.w*4
            or f.stride*f.h > MAX or f.kind != 1):
        raise ValueError("Unsupported video frame")
    aspect = f.aspect or f.w/f.h
    if not 0.01 <= aspect <= 100:
        raise ValueError("Invalid aspect")
    height = width*9//16
    w, h = max(1,min(width, round(height*aspect))), max(1,min(height, round(width/aspect)))
    x0, y0 = (width-w)//2, (height-h)//2
    result = bytearray(width*height*3)
    step = 4*(f.w//w) if f.w % w == 0 else None
    from operator import itemgetter
    gather = itemgetter(*(x*f.w//w for x in range(w))) if not step and w > 1 else None
    pairs = bytearray(2*w)
    for y in range(h):
        row = c.string_at(f.data+(y*f.h//h)*f.stride, f.w*4)
        offset = ((y+y0)*width+x0)*3
        def channel(k):
            if step:
                return row[k::step]
            return bytes(gather(row[k::4])) if gather else row[k:k+1]
        alpha = channel(3) if fmt == b"BGRA" else None
        if alpha:
            pairs[1::2] = alpha
        for k in range(3):
            line = channel(2-k)
            if alpha:
                pairs[::2] = line
                line = bytes(map(_ALPHA.__getitem__, memoryview(pairs).cast("H")))
            result[offset+k:offset+w*3:3] = line
    return result


def receive(lib, wanted, width):
    if discover(lib).count(wanted) != 1:
        raise ValueError("Missing or ambiguous source")
    name, addr = wanted
    config = Settings(Source(name.encode(), addr.encode() or None), 0, 100, False, b"Video preview")
    rx = lib.NDIlib_recv_create_v3(c.byref(config))
    if not rx:
        raise RuntimeError("Receiver failed")
    try:
        frame = Frame()
        while True:
            kind = lib.NDIlib_recv_capture_v3(rx, c.byref(frame), None, None, 100)
            if kind == 4:
                raise RuntimeError("Source lost")
            if kind != 1:
                continue
            try:
                stamp = time.monotonic_ns()
                body = pixels(frame, width)
                header = HEADER.pack(stamp, frame.w, frame.h, frame.timestamp)
            finally:
                lib.NDIlib_recv_free_video_v2(rx, c.byref(frame))
            sys.stdout.buffer.write(header+body)
            sys.stdout.buffer.flush()
    finally:
        lib.NDIlib_recv_destroy(rx)


if __name__ == "__main__":
    sdk = runtime()
    try:
        if len(sys.argv) == 1:
            print(json.dumps(discover(sdk)))
        else:
            width = int(sys.argv[1])
            if width not in (320, 640):
                raise ValueError("Bad analysis width")
            receive(sdk, json.loads(sys.stdin.readline(8192)), width)
    finally:
        sdk.NDIlib_destroy()
