"""Single-clock video comparison. Local file input only, no show or sender."""
import argparse
import csv
from dataclasses import dataclass
import math
from pathlib import Path
import queue
import threading
import time
import tkinter as tk
from tkinter import filedialog

import engine as e

COMPARISON_SHA = e.fingerprint(Path(__file__))
BG = "#0c1017"
PANEL = "#151c26"
MUTED = "#a2b1c4"
WHITE = "#f0f4fa"
MINT = "#54e2ba"
GOLD = "#ffb45d"
METRICS = ("kept", "filtered", "specks", "rank_drops", "budget_drops", "warning")


@dataclass
class Clip:
    path: Path
    start: int
    rate: int
    recipes: tuple
    frames: list
    digest: str
    worker_sha256: str = ""
    comparison_sha256: str = ""

    def path_delta(self, index, panel):
        # Frame one follows the last frame in loop playback.
        return self.frames[index][panel]["kept"] - self.frames[index-1][panel]["kept"]

    def next_change(self, index):
        for offset in range(1, len(self.frames)+1):
            candidate = (index+offset) % len(self.frames)
            if any(self.path_delta(candidate, panel) for panel in (1, 2)):
                return candidate
        return None

    def timestamp(self, index):
        return self.start + round(index * 1_000_000 / self.rate)


def prepare(session, path, start, end, rate, settings, evolution=False):
    session.deadline()
    path = e.local(path)
    before = path.stat()
    duration = e.probe(session, path)
    count = e.samples(start, min(duration, start+10_000_000) if end is None else end,
                      rate, duration)
    modes = (("Colour Outline", 100), ("Stable Colour", 128)) if evolution else (("Silhouette", 128), ("Colour Outline", 100))
    recipes = tuple(dict(settings, look=name, threshold=value) for name, value in modes)
    worker_sha = e.fingerprint(e.WORKER)
    left, right = (e.Converter(session, recipe) for recipe in recipes)
    decoder = e.decoder(session, path, recipes[0], start, rate, count)
    frames = []
    for i in range(count):
        rgb = decoder.stdout.read(left.length)
        if len(rgb) != left.length:
            session.check()
            raise e.decode_error(decoder)
        # Both independent temporal histories see exactly the same samples.
        a, b = left.frame(rgb), right.frame(rgb)
        # Bound source cache to 320 x 180 even for 640-wide analysis.
        if settings["width"] == 640:
            half = bytearray(320*180*3)
            for y in range(180):
                row = rgb[y*3840:y*3840+1920]
                for k in range(3):
                    half[y*960+k:(y+1)*960:3] = row[k::6]
            rgb = bytes(half)
        frames.append((rgb, a, b))
        if i % 10 == 0:
            session.publish("progress", i+1, count)
    if decoder.wait(timeout=2):
        raise e.decode_error(decoder)
    digest = e.fingerprint(path)
    after = path.stat()
    if (before.st_dev, before.st_ino, before.st_mtime_ns) != (after.st_dev, after.st_ino, after.st_mtime_ns):
        raise ValueError("Source changed during comparison")
    if e.fingerprint(e.WORKER) != worker_sha:
        raise ValueError("Worker changed during comparison")
    session.publish("ready", Clip(path, start, rate, recipes, frames, digest,
                                  worker_sha, COMPARISON_SHA))


def export(clip, file):
    writer = csv.writer(file)
    writer.writerow(["sha256", "frame", "source_us", "fps", *e.DEFAULT, "points", *METRICS,
                     "path_delta", "loop_seam", "worker_sha256", "comparison_sha256"])
    for i, (_, *outputs) in enumerate(clip.frames):
        for panel, (recipe, frame) in enumerate(zip(clip.recipes, outputs), 1):
            writer.writerow([clip.digest, i+1, clip.timestamp(i), clip.rate,
                             *(recipe[key] for key in e.DEFAULT), len(frame["points"]),
                             *(frame.get(key, "") for key in METRICS),
                             clip.path_delta(i, panel), int(i == 0),
                             clip.worker_sha256, clip.comparison_sha256])


class Clock:
    def __init__(self, count, rate):
        self.count, self.rate = count, rate
        self.index = 0
        self.anchor = None

    def tick(self, now):
        if self.anchor is not None:
            self.index = ((now-self.anchor)*self.rate//1_000_000_000) % self.count
        return self.index

    def toggle(self, now):
        if self.anchor is None:
            self.anchor = now - math.ceil(self.index*1_000_000_000/self.rate)
        else:
            self.tick(now)
            self.anchor = None

    def seek(self, index):
        self.index = index % self.count
        self.anchor = None


def vectors(canvas, frame, x, y, width):
    coords = []
    for px, py, r, g, b, on in frame["points"]:
        if not on:
            if len(coords) >= 4:
                canvas.create_line(*coords, fill=colour, width=1.8)
            coords = []
            continue
        new = f"#{r:02x}{g:02x}{b:02x}"
        if len(coords) >= 4 and new != colour:
            canvas.create_line(*coords, fill=colour, width=1.8)
            coords = coords[-2:]
        colour = new
        coords.extend([x+width*(.5+px/20000), y+width*(9/32-py/20000)])
    if len(coords) >= 4:
        canvas.create_line(*coords, fill=colour, width=1.8)


class Comparison:
    def __init__(self, window, path, start=0, end=None, rate=25, settings=None, evolution=False):
        self.evolution = evolution
        self.root = window
        window.title("Laser Live   /   Comparison   ·   Simulator only")
        width = min(2160, int(window.winfo_screenwidth()*.94))
        height = min(int(window.winfo_screenheight()*.85), int(width*.38)+110)
        window.geometry(f"{width}x{height}")
        window.minsize(960, 520)
        self.canvas = tk.Canvas(window, bg=BG, highlightthickness=0)
        self.canvas.pack(fill="both", expand=True)
        self.science = False
        self.clip = None
        self.last = None
        self.status = "Preparing both views…"
        self.session = e.Session()
        self.actions = []
        self.timeline = None
        self.closed = False
        window.protocol("WM_DELETE_WINDOW", self.close)
        window.bind("<Escape>", self.close)
        window.bind("<space>", self.toggle)
        window.bind("<Left>", lambda _: self.step(-1))
        window.bind("<Right>", lambda _: self.step(1))
        window.bind("<Key-n>", self.next_change)
        window.bind("<Key-N>", self.next_change)
        window.bind("<Home>", lambda _: self.seek(0))
        window.bind("<Key-d>", self.switch)
        window.bind("<Key-D>", self.switch)
        self.canvas.bind("<Button-1>", self.click)
        self.canvas.bind("<B1-Motion>", self.drag)
        self.canvas.bind("<Configure>", lambda _: self.invalidate())

        def build():
            try:
                prepare(self.session, path, start, end, rate, settings or e.DEFAULT, evolution)
            except Exception as exc:
                self.session.events.put(("error", str(exc)))
            finally:
                self.session.reap()
        threading.Thread(target=build, daemon=True).start()
        self.loop()

    def close(self, event=None):
        self.closed = True
        self.session.close()
        self.root.destroy()

    def invalidate(self):
        self.last = None

    def toggle(self, event=None):
        if self.clip:
            self.clock.toggle(time.monotonic_ns())
            self.invalidate()

    def seek(self, index):
        if self.clip:
            self.clock.seek(index)
            self.invalidate()

    def step(self, delta):
        if self.clip:
            self.seek(self.clock.index+delta)

    def next_change(self, event=None):
        if self.science and self.clip:
            target = self.clip.next_change(self.clock.index)
            self.status = "" if target is not None else "No retained path-count changes in either panel"
            self.seek(self.clock.index if target is None else target)

    def switch(self, event=None):
        self.science = not self.science
        self.invalidate()

    def save(self):
        self.seek(self.clock.index)
        file = filedialog.asksaveasfilename(parent=self.root, defaultextension=".csv",
                                           initialfile="laser-live-comparison.csv")
        if file:
            try:
                with open(file, "w", newline="", encoding="utf-8") as out:
                    export(self.clip, out)
                self.status = "CSV saved"
            except OSError as exc:
                self.status = str(exc)
            self.invalidate()

    def click(self, event):
        self.dragging = False
        for x, y, w, fn in self.actions:
            if x <= event.x <= x+w and y <= event.y <= y+30:
                fn()
                return
        if self.timeline and abs(event.y-self.timeline[2]) <= 15:
            self.dragging = True
            self.drag(event)

    def drag(self, event):
        if self.timeline and getattr(self, "dragging", False):
            left, right, _ = self.timeline
            ratio = min(1, max(0, (event.x-left)/(right-left)))
            self.seek(round(ratio*(len(self.clip.frames)-1)))

    def loop(self):
        if self.closed:
            return
        if not self.clip:
            try:
                while True:
                    kind, *data = self.session.events.get_nowait()
                    self.invalidate()
                    if kind == "ready":
                        self.clip = data[0]
                        self.clock = Clock(len(self.clip.frames), self.clip.rate)
                        self.clock.toggle(time.monotonic_ns())
                        self.status = ""
                        break
                    self.status = (f"Preparing frame {data[0]} / {data[1]}" if kind == "progress"
                                   else data[0])
            except queue.Empty:
                pass
        index = self.clock.tick(time.monotonic_ns()) if self.clip else -1
        if index != self.last:
            self.render(index)
            self.last = index
        self.root.after(10, self.loop)

    def label(self, x, y, text, size=13, fill=WHITE, anchor="w", bold=False):
        self.canvas.create_text(x, y, text=text, fill=fill, anchor=anchor,
                                font=("Helvetica", size, "bold" if bold else "normal"))

    def button(self, x, y, width, text, fn):
        self.actions.append((x, y, width, fn))
        self.canvas.create_rectangle(x, y, x+width, y+30, fill=PANEL, outline="#344253")
        self.label(x+width/2, y+15, text, 12, WHITE, "center", True)

    def render(self, index):
        c = self.canvas
        c.delete("all")
        self.actions = []
        self.timeline = None
        w, h = c.winfo_width(), c.winfo_height()
        self.label(26, 32, "LASER LIVE", 17, WHITE, bold=True)
        self.label(156, 32, " /   COMPARISON", 13, MUTED)
        self.label(w-(323 if self.science else 198), 32, "SIMULATOR ONLY   ·   PRE-FILTER", 11, MINT, "e", True)
        self.button(w-175, 17, 149, "Clean view    D" if self.science else "Diagnostics    D", self.switch)
        if not self.clip:
            self.label(w/2, h/2, self.status, 16, WHITE, "center")
            return
        clip = self.clip
        rgb, a, b = clip.frames[index]
        # Use the same panel geometry in both views, including during scrubbing.
        width = max(240, min((w-84)//3, int((h-345)*16/9)))//8*8
        height = width*9//16
        x0 = (w-3*width-32)//2
        y = max(100, (h-height-126)//2)
        if self.science:
            y = 108
        titles = ("Original", "001   /   Colour Outline", "002   /   Stable Colour") if self.evolution else ("Original", "Silhouette", "Colour Outline")
        for j, title in enumerate(titles):
            accent = MINT if j == 2 else WHITE
            x = x0+j*(width+16)
            self.label(x, y-23, title, 17, accent, bold=True)
            c.create_rectangle(x,y,x+width,y+height,fill="#000000",outline="#273140")
            if j == 0:
                # Nearest-neighbour proxy at the exact same scale as both vectors.
                if getattr(self, "scale", None) != width:
                    self.scale = width
                    self.xs = [3*(x*320//width) for x in range(width)]
                rows = []
                for row in range(180):
                    raw = rgb[row*960:row*960+960]
                    rows.append(b"".join(raw[k:k+3] for k in self.xs))
                pixels = b"".join(rows[k*180//height] for k in range(height))
                header = f"P6\n{width} {height}\n255\n".encode()
                self.photo = tk.PhotoImage(master=c, data=header+pixels, format="PPM")
                c.create_image(x,y,anchor="nw",image=self.photo)
            else:
                vectors(c, (a,b)[j-1], x,y,width)
            if self.science:
                self.details(x,y+height+24,j,index)
        if self.science:
            self.button(w-304,17,112,"Export CSV",self.save)
            self.label(26,h-96,self.status or "← / →   Step one frame      Home   First frame      Space   Play / pause      N   Next path change",12,MUTED)
        self.button(26,h-59,91,"Pause" if self.clock.anchor is not None else "Play",self.toggle)
        self.label(136,h-44,f"{index+1:03} / {len(clip.frames):03}",13,WHITE,bold=True)
        left, right, cy = 237,w-210,h-44
        self.timeline = left,right,cy
        pos = left+(right-left)*index/max(1,len(clip.frames)-1)
        c.create_line(left,cy,right,cy,fill="#354252",width=3)
        c.create_line(left,cy,pos,cy,fill=MINT,width=3)
        c.create_oval(pos-5,cy-5,pos+5,cy+5,fill=MINT,outline="")
        self.label(w-26,cy,f"{clip.timestamp(index)/1e6:.3f} s     ·     {clip.rate} fps     ·     Loop",13,MUTED,"e")

    def details(self, x, y, j, index):
        clip = self.clip
        if not j:
            recipe = clip.recipes[0]
            lines = [f"{clip.path.name[:27]}   ·   {recipe['width']} px analysis",
                     f"Blur {recipe['blur']}    Tolerance {recipe['detail']}",
                     f"Stability {recipe['stability']}    ·    Frame {index+1}",
                     f"Source {clip.digest[:8]}    Worker {clip.worker_sha256[:8]}"]
        else:
            frame = clip.frames[index][j]
            lines = [f"{len(frame['points'])} / 500 points    ·    {frame['kept']} paths",
                     f"Threshold {clip.recipes[j-1]['threshold']}    ·    Filtered {frame.get('filtered',0)}    ·    Specks {frame.get('specks',0)}",
                     f"Rank drops {frame.get('rank_drops',0)}    ·    Budget drops {frame.get('budget_drops',0)}",
                     (frame['warning'] or "No warning") + f"    Δ paths {clip.path_delta(index,j):+d}"]
        for i, text in enumerate(lines):
            fill = GOLD if j and i == 3 and frame['warning'] else (WHITE if i == 0 else MUTED)
            self.label(x, y+i*23, text, 13, fill, bold=i==0)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("movie", type=Path)
    parser.add_argument("--evolution", action="store_true")
    args = parser.parse_args()
    root = tk.Tk()
    Comparison(root, args.movie, evolution=args.evolution)
    root.mainloop()
