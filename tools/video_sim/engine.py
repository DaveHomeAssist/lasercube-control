"""Local preview only. No application server, DAC, control API or show files."""
import hashlib
import json
import math
import re
import os
from pathlib import Path
import queue
import subprocess as sp
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[2]
WORKER = ROOT / "target" / "release" / ("video_sim.exe" if os.name == "nt" else "video_sim")
WORKER = WORKER.parent / "examples" / WORKER.name
RATES = (10, 15, 20, 25, 30)
MAX = 16 << 20
DEFAULT = dict(width=320, look="Colour Outline", threshold=100, blur=1., detail=1.25, stability=.25)
MODE = "isolated-preview-v1"
CLIP_FORMAT = "lasercube-video-clip"
CLIP_VERSION = 1
MAX_IMPORT = 5 << 20
PLAYBACK = {"Loop": "loop", "Once": "once", "Hold": "once_hold", "Ping-pong": "ping_pong",
            "loop": "loop", "once": "once", "once_hold": "once_hold", "ping_pong": "ping_pong"}


def encode(obj):
    return json.dumps(obj, allow_nan=False, sort_keys=True, separators=(",", ":")).encode()


class Session:
    """Each operation owns a new, irrevocably cancellable capability."""
    def __init__(self, mode=MODE):
        self.mode = mode
        self.events = queue.SimpleQueue()
        self.lock = threading.RLock()
        self.children = set()
        self.timer = None
        self.thumbnails = []
        self.check()

    def check(self):
        if self.mode != MODE:
            raise PermissionError("Preview ended")

    def publish(self, *event):
        with self.lock:
            self.check()
            self.events.put(event)

    def deadline(self, seconds=60):
        # Independent of Tk event handling and blocked pipe reads.
        def expire():
            with self.lock:
                if self.mode == MODE:
                    self.events.put(("error", "Conversion deadline exceeded"))
                    self.close()
        with self.lock:
            self.check()
            self.timer = threading.Timer(seconds, expire)
            self.timer.daemon = True
            self.timer.start()

    def spawn(self, args, pipe=False, diagnostics=False):
        with self.lock:
            self.check()
            p = sp.Popen(args, stdin=sp.PIPE if pipe else sp.DEVNULL,
                         stdout=sp.PIPE, stderr=sp.PIPE if diagnostics else sp.DEVNULL)
            if diagnostics:
                p.errors = bytearray()
                def drain():
                    with p.stderr:
                        while block := p.stderr.read(4096):
                            p.errors.extend(block)
                            del p.errors[:-4096]
                p.reader = threading.Thread(target=drain, daemon=True)
                p.reader.start()
            self.children.add(p)
            return p

    def close(self):
        with self.lock:
            if self.timer:
                self.timer.cancel()
            self.mode = None
            for p in self.children:
                if p.poll() is None:
                    p.kill()

    def reap(self):
        self.close()
        for p in self.children:
            p.wait(timeout=2)
            if hasattr(p, "reader"):
                p.reader.join(timeout=2)
            p.stdout.close()
            if p.stdin:
                try:
                    p.stdin.close()
                except BrokenPipeError:
                    pass


def dimensions(w, h):
    if min(w, h) <= 0 or max(w, h) > 1920 or min(w, h) > 1080:
        raise ValueError("Select or send up to 1920 × 1080 (portrait supported)")


def local(path):
    path = Path(path).resolve(strict=True)
    if not path.is_file() or path.suffix.lower() != ".mp4" or path.stat().st_size > 512 << 20:
        raise ValueError("Choose a local MP4 up to 512 MiB")
    return path


INPUT = ["-protocol_whitelist", "file", "-f", "mov", "-enable_drefs", "0"]


def probe(s, path):
    path = local(path)
    p = s.spawn(["ffprobe", "-v", "error", *INPUT, "-select_streams", "v:0",
                 "-show_entries", "stream=width,height,codec_name,pix_fmt,color_transfer,duration",
                 "-of", "json", "-i", str(path)])
    try:
        raw, _ = p.communicate(timeout=5)
    except sp.TimeoutExpired:
        p.kill()
        raise ValueError("Probe timeout")
    if p.returncode or not json.loads(raw)["streams"]:
        raise ValueError("Unreadable MP4")
    v = json.loads(raw)["streams"][0]
    dimensions(v["width"], v["height"])
    if v["codec_name"] != "h264" or v["pix_fmt"] not in ("yuv420p", "yuvj420p"):
        raise ValueError("Requires 8-bit H.264 4:2:0")
    if v.get("color_transfer", "unknown") not in ("bt709", "smpte170m", "unknown", "iec61966-2-1"):
        raise ValueError("Requires SDR video")
    duration = float(v.get("duration", 0))
    if not math.isfinite(duration) or duration <= 0:
        raise ValueError("Missing duration")
    return round(duration * 1e6)


def samples(start, end, rate, duration):
    if rate not in RATES or not 0 <= start < end <= duration or end-start > 10_000_000:
        raise ValueError("Check trim, 10 second maximum and frame rate")
    return ((end-start)*rate+999999)//1000000


def validate_recipe(recipe):
    if not isinstance(recipe, dict) or recipe.keys() != DEFAULT.keys():
        raise ValueError("Invalid recipe")
    if recipe["look"] not in ("Outline","Silhouette","Colour Outline","Stable Colour"):
        raise ValueError("Invalid look")
    if type(recipe["width"]) is not int or type(recipe["threshold"]) is not int:
        raise ValueError("Expected integer width and threshold")
    for key, low, high in (("threshold",1,255), ("blur",0,3),
                           ("detail",.25,8), ("stability",0,.5)):
        if type(recipe[key]) not in (int,float) or not low <= recipe[key] <= high:
            raise ValueError("Invalid "+key)
    size(recipe)


def size(recipe):
    w = recipe["width"]
    if w not in (320, 640):
        raise ValueError("Invalid width")
    return w, w*9//16


def decoder(s, path, recipe, start, rate, count):
    w, h = size(recipe)
    # Round incoming transition timestamps UP to the first affected sample.
    # Keep the source timeline through seek. Subtract trim only in AVTB
    # so fps can choose the last frame at or before a non-grid start.
    # Seek strictly earlier on a whole second so demuxer rounding cannot
    # skip the predecessor immediately before a keyframe.
    seek = ["-ss", str((start-1)//1000000), "-noaccurate_seek"] if start else []
    filters = (f"settb=AVTB,setpts=PTS-{start},fps={rate}:start_time=0:round=up,"
               f"scale=w='min({w},max(1,round({h}*dar)))':"
               f"h='min({h},max(1,round({w}/dar)))',setsar=1,"
               f"pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,format=rgb24")
    return s.spawn(["ffmpeg", "-nostdin", "-v", "error", "-xerror", "-threads", "2",
                    "-max_pixels", "2073600", *INPUT, "-copyts", "-start_at_zero", *seek, "-codec:v", "h264", "-i", str(path),
                    "-map", "0:v:0", "-an", "-sn", "-dn", "-filter_threads", "1",
                    "-vf", filters, "-frames:v", str(count), "-f", "rawvideo", "pipe:1"], diagnostics=True)


def decode_error(p):
    p.wait(timeout=2)
    p.reader.join(timeout=2)
    detail = p.errors.decode(errors="replace").strip()
    return ValueError("FFmpeg decode failed — "+(detail or "unexpected end of video"))


class Converter:
    def __init__(self, session, recipe):
        validate_recipe(recipe)
        self.session = session
        w, h = size(recipe)
        self.length = w*h*3
        self.p = session.spawn([str(WORKER)], True)
        self.p.stdin.write(encode(recipe)+b"\n")

    def frame(self, rgb):
        self.session.check()
        if len(rgb) != self.length:
            raise ValueError("Incomplete RGB frame")
        self.p.stdin.write(rgb)
        self.p.stdin.flush()
        line = self.p.stdout.readline(65536)
        self.session.check()
        if not line:
            raise ValueError("Vector worker stopped or invalid recipe")
        return json.loads(line)


def fingerprint(path):
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def thumbnail(rgb, width):
    # Separate transient source cache for synchronized review. 300 x 43,200 bytes.
    step = width//160
    data = bytearray(160*90*3)
    for y in range(90):
        row = rgb[y*step*width*3:(y*step+1)*width*3]
        for k in range(3):
            data[y*480+k:(y+1)*480:3] = row[k::step*3]
    return bytes(data)


def relink(item, path):
    path = local(path)
    if fingerprint(path) != item["source"]:
        raise ValueError("Source does not match saved fingerprint")
    return path


def bake(s, path, recipe, start, end, rate, draft=False):
    s.deadline()
    path = local(path)
    before = path.stat()
    duration = probe(s, path)
    count = 1 if draft else samples(start, end, rate, duration)
    if not 0 <= start < duration:
        raise ValueError("Outside clip")
    conv = Converter(s, recipe)
    p = decoder(s, path, recipe, start, rate, count)
    frames = []
    for i in range(count):
        rgb = p.stdout.read(conv.length)
        if len(rgb) != conv.length:
            s.check()
            raise decode_error(p)
        result = conv.frame(rgb)
        frames.append(result)
        if not draft:
            s.thumbnails.append(thumbnail(rgb,recipe["width"]))
        if draft or i % 10 == 0 or i == count-1:
            s.publish("progress", i+1, count, rgb, result)
    if p.wait(timeout=2):
        raise decode_error(p)
    if draft:
        s.publish("draft")
        return
    digest = fingerprint(path)
    after = path.stat()
    if not os.path.samestat(before, after) or before.st_mtime_ns != after.st_mtime_ns:
        raise ValueError("File changed during conversion")
    item = dict(version=1, recipe=recipe, start=start, end=end, rate=rate,
                source=digest, frames=frames)
    validate(item)
    s.publish("ready", item)


def validate(item):
    if item["version"] != 1 or len(encode(item)) > MAX:
        raise ValueError("Unsupported or oversized bake")
    validate_recipe(item["recipe"])
    if not re.fullmatch("[0-9a-f]{64}", item["source"]):
        raise ValueError("Invalid fingerprint")
    if not all(type(item[key]) is int for key in ("start","end","rate")):
        raise ValueError("Invalid timing")
    if not isinstance(item["frames"], list):
        raise ValueError("Invalid frames")
    if len(item["frames"]) != samples(item["start"], item["end"], item["rate"], item["end"]):
        raise ValueError("Invalid count")
    for frame in item["frames"]:
        if (not isinstance(frame["points"], list) or len(frame["points"]) > 500
                or type(frame["kept"]) is not int or not 0 <= frame["kept"] <= 32
                or frame["warning"] not in ("", "complexity limit", "reduced", "no path fits")):
            raise ValueError("Invalid frame")
        counts = ("specks","filtered","rank_drops","budget_drops")
        if any(key in frame for key in counts):
            if any(type(frame.get(key)) is not int or not 0 <= frame[key] <= 640*360
                   for key in counts):
                raise ValueError("Invalid diagnostics")
        for point in frame["points"]:
            if len(point) != 6 or not all(type(x) is int for x in point):
                raise ValueError("Invalid point")
            x, y, *rgb, lit = point
            if max(abs(x), abs(y)) > 10000 or not all(0 <= c <= 255 for c in rgb) or lit not in (0, 1):
                raise ValueError("Invalid coordinate or colour")


def save(directory, item):
    validate(item)
    data = encode(item)
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / (hashlib.sha256(data).hexdigest()+".preview")
    if path.exists():
        load(path)
    else:
        with tempfile.NamedTemporaryFile(dir=directory, delete=False, suffix=".partial") as f:
            f.write(data)
            f.flush()
            os.fsync(f.fileno())
        os.replace(f.name, path)
    return path


def load(path):
    with path.open("rb") as f:
        data = f.read(MAX+1)
    if len(data) > MAX or hashlib.sha256(data).hexdigest() != path.stem:
        raise ValueError("Damaged preview")
    item = json.loads(data)
    validate(item)
    return item


def sanitize_name(name):
    cleaned = "".join(ch for ch in str(name) if ch.isprintable()).strip()
    if not cleaned:
        raise ValueError("Clip name is empty")
    if len(cleaned) > 40:
        raise ValueError("Clip name is longer than 40 characters")
    return cleaned


def export_clip(path, item, name, playback="loop"):
    """Write a Laser Live .llvclip. Does not change the private .preview snapshot."""
    validate(item)
    playback = PLAYBACK.get(playback)
    if playback is None:
        raise ValueError("Invalid playback")
    clip = dict(format=CLIP_FORMAT, version=CLIP_VERSION, name=sanitize_name(name),
                fps=item["rate"], playback=playback, converter="video_sim",
                source=item["source"], start=item["start"], end=item["end"],
                recipe=item["recipe"], frames=item["frames"])
    data = encode(clip)
    if len(data) > MAX_IMPORT:
        raise ValueError("Clip is too large for Laser Live import (5 MiB)")
    path = Path(path)
    if path.suffix.lower() != ".llvclip":
        path = path.with_suffix(".llvclip")
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False, suffix=".partial") as f:
        f.write(data)
        f.flush()
        os.fsync(f.fileno())
        tmp = f.name
    os.replace(tmp, path)
    return path


def load_export(path):
    path = Path(path)
    with path.open("rb") as f:
        data = f.read(MAX_IMPORT+1)
    if len(data) > MAX_IMPORT:
        raise ValueError("Clip is too large for Laser Live import (5 MiB)")
    clip = json.loads(data)
    if clip.get("format") != CLIP_FORMAT or clip.get("version") != CLIP_VERSION:
        raise ValueError("Unsupported Laser Live clip")
    item = dict(version=1, recipe=clip["recipe"], start=clip["start"], end=clip["end"],
                rate=clip["fps"], source=clip["source"], frames=clip["frames"])
    validate(item)
    sanitize_name(clip["name"])
    if clip.get("playback") not in ("loop", "once", "once_hold", "ping_pong"):
        raise ValueError("Invalid playback")
    if clip.get("converter") != "video_sim" or clip.get("fps") != item["rate"]:
        raise ValueError("Invalid clip metadata")
    return clip


def slot(i, n, mode):
    if mode == "Once" and i >= n:
        return None
    if mode == "Hold":
        return min(i, n-1)
    if mode == "Ping-pong" and n > 1:
        return n-1-abs(i % (2*n-2)-(n-1))
    return i % n
