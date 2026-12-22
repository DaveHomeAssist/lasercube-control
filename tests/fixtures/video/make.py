#!/usr/bin/env python3
"""Make the test movies for scripts/video_acceptance.js (needs ffmpeg).

Every frame carries its own number: eight blocks along the bottom, white for a
set bit, lowest bit first. The check reads the number back from the pixels the
web view sends to the engine, so a skipped, repeated or shifted frame shows.
A circle moves above the blocks, so the tracer always has a line to draw.
"""
import pathlib, subprocess
W, H, N = 320, 180, 100
HERE = pathlib.Path(__file__).parent


def frame(n):
    px = bytearray(W * H * 3)
    cx, cy, r = 40 + n * 2, 60, 26
    for y in range(cy - r, cy + r + 1):
        half = int((r * r - (y - cy) ** 2) ** 0.5)
        px[(y * W + cx - half) * 3:(y * W + cx + half) * 3] = bytes((255, 170, 0)) * (2 * half)
    for bit in range(8):
        if n >> bit & 1:
            for y in range(130, 170):
                px[(y * W + bit * 40 + 4) * 3:(y * W + bit * 40 + 36) * 3] = b"\xff" * 96
    return bytes(px)


raw = b"".join(frame(n) for n in range(N))
X264 = ["-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "20", "-g", "50", "-bf", "2", "-movflags", "+faststart"]
VP9 = ["-c:v", "libvpx-vp9", "-pix_fmt", "yuv420p", "-crf", "24", "-b:v", "0", "-g", "50"]


def make(name, args, rate="25"):
    cmd = ["ffmpeg", "-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{W}x{H}", "-r", rate, "-i", "-",
           "-map_metadata", "-1", "-fflags", "+bitexact", *args, str(HERE / name)]
    subprocess.run(cmd, input=raw, check=True)


make("coded.mp4", X264)
make("coded.webm", VP9)
# Uneven frame times, as phones and screen recorders write them.
VFR = ["-vf", r"select=not(eq(mod(n\,3)\,2))", "-fps_mode", "vfr"]
make("uneven.mp4", VFR + X264)
make("uneven.webm", VFR + VP9)
# Stored sideways with a rotation tag, like a phone held upright.
subprocess.run(["ffmpeg", "-v", "error", "-y", "-display_rotation", "90", "-i", str(HERE / "coded.mp4"), "-t", "0.6",
                "-c", "copy", str(HERE / "turned.mp4")], check=True)
