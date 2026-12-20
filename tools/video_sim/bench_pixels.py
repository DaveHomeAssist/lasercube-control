"""Synthetic 1080p buffer conversion only. No SDK, transport, worker or GUI."""
import ctypes
import statistics
import time
from receiver import Frame, pixels


def run():
    buf = ctypes.create_string_buffer(bytes([12,40,220,128])*1920*1080)
    frame = Frame(w=1920,h=1080,stride=7680,kind=1,data=ctypes.addressof(buf))
    for width in (320,640):
        for fmt in (b"BGRX",b"BGRA"):
            frame.fourcc = int.from_bytes(fmt,"little")
            times = []
            for _ in range(51):
                start = time.perf_counter()
                data = pixels(frame,width)
                times.append((time.perf_counter()-start)*1000)
            expected = (220,40,12) if fmt == b"BGRX" else (110,20,6)
            assert data == bytes(expected)*(width*width*9//16)
            print(width,fmt,"50 samples, p50/p95 ms",
                  statistics.median(times[1:]),sorted(times[1:])[47])


if __name__ == "__main__":
    run()
