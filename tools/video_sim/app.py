"""Laser Live · Clips / Video. Standalone, simulator-only review window."""
from pathlib import Path
import queue
import threading
import time
import tkinter as tk
from tkinter import ttk, filedialog
import webbrowser

import engine as e
import library
from live import Stream, discover

HOME = Path.home() / ".laser-live-video-preview"  # Saves from before the library; Open file… starts here.
DARK, PANEL, INK, ACCENT = "#10141b", "#19202b", "#eff3f8", "#67e9cd"


class App:
    def __init__(self, root):
        self.root = root
        root.title("Laser Live   /   Clips   /   Video simulator")
        root.configure(bg=DARK, padx=20, pady=16)
        root.option_add("*Font", "TkDefaultFont")
        self.session = self.stream = self.item = self.path = self.play = None
        self.thumbnails = []
        self.handled = None
        self.started = 0
        self.sources = {}
        self.controls = {}
        self.message = tk.StringVar(value="Choose a local H.264 MP4 or start a synthetic live preview.")
        self.info = tk.StringVar()
        self.mode = tk.StringVar(value="Loop")
        self.sender = tk.StringVar(value="Synthetic · moving square")
        self.fps = tk.StringVar(value="25")
        self.start = tk.StringVar(value="0")
        self.end = tk.StringVar(value="10")
        self.file = tk.StringVar(value="No file selected")
        self.clip_name = tk.StringVar(value="")
        self.position = tk.IntVar()
        self.library = library.Library()
        self.shelf = None
        self.row()
        self.label("LASER LIVE     /     CLIPS     /     VIDEO", 16)
        self.label("     SIMULATOR ONLY   ·   PRE-FILTER", 11, ACCENT)
        self.button("Stop / clear", self.stop)
        self.button("Compare…", self.compare)
        self.button("001 vs 002", lambda: self.compare(True))
        self.row()
        self.button("Choose MP4…", self.choose)
        self.button("Relink…", self.relink)
        self.label("", variable=self.file)
        for text, var in (("In (s)", self.start), ("Out (s)", self.end)):
            self.label(text)
            ttk.Entry(self.line, textvariable=var, width=8).pack(side="left")
        self.combo(self.fps, e.RATES, 5)
        self.label("fps")
        self.row()
        self.label("SOURCE     /     file or live feed", 11)
        self.label("                                      VECTOR PREVIEW", 11, ACCENT)
        self.row()
        self.original = tk.Canvas(self.line, width=480, height=270, bg="black", highlightthickness=0)
        self.vector = tk.Canvas(self.line, width=480, height=270, bg="black", highlightthickness=0)
        for canvas in (self.original, self.vector):
            canvas.pack(side="left", padx=4)
        self.row()
        for key, options in (("look", ["Colour Outline","Stable Colour","Outline","Silhouette"]),("width",[320,640])):
            var = self.controls[key] = tk.StringVar(value=str(e.DEFAULT[key]))
            box = self.combo(var, options, 17 if key == "look" else 6)
            if key == "look":
                box.bind("<<ComboboxSelected>>", self.look_changed)
        for key, title, lo, hi, step in (("threshold","Threshold",1,255,1),("blur","Blur",0,3,.25),
                                         ("detail","Tolerance",.25,8,.25),("stability","Stability",0,.5,.05)):
            var = self.controls[key] = tk.DoubleVar(value=e.DEFAULT[key])
            tk.Scale(self.line, label=title, from_=lo, to=hi, resolution=step, digits=3, variable=var,
                     orient="horizontal", bg=DARK, fg=INK, highlightthickness=0, length=140,
                     troughcolor=PANEL).pack(side="left", padx=6)
        self.row()
        self.button("Reset", self.reset)
        self.button("Draft at cursor", lambda: self.convert(True))
        self.button("Convert", lambda: self.convert(False))
        self.button("Play / pause", self.toggle)
        self.combo(self.mode, ["Loop","Once","Hold","Ping-pong"], 11)
        self.button("Save preview", self.save)
        self.button("Open preview…", self.open)
        self.label("Clip name")
        ttk.Entry(self.line, textvariable=self.clip_name, width=18).pack(side="left")
        self.button("Export for Laser Live", self.export)
        self.button("Next warning", self.warning)
        self.row()
        self.scrub = ttk.Scale(self.line, from_=0, to=249, variable=self.position,
                               command=self.seek, length=945)
        self.scrub.pack(side="left")
        self.row()
        self.button("Discover NDI®", lambda: self.begin(discover))
        self.senders = self.combo(self.sender, [self.sender.get()], 44)
        self.button("Start live preview", self.live)
        self.button("ndi.video ↗", lambda: webbrowser.open("https://ndi.video/"))
        self.row()
        self.label("NDI® is a registered trademark of Vizrt NDI AB", 10)
        self.row()
        self.label("", 11, ACCENT, self.info)
        self.row()
        self.label("", 12, INK, self.message)
        for v in [self.start, self.end, self.fps, *self.controls.values()]:
            v.trace_add("write", self.changed)
        self.sender.trace_add("write", lambda *_: self.stop() if self.stream else None)
        for key in ("<Escape>", "<space>"):
            root.bind(key, lambda _: self.stop())
        root.protocol("WM_DELETE_WINDOW", self.quit)
        root.after(16, self.tick)

    def row(self):
        self.line = tk.Frame(self.root, bg=DARK)
        self.line.pack(fill="x", pady=4)

    def label(self, text, size=12, color=INK, variable=None):
        tk.Label(self.line, text=text, textvariable=variable, bg=DARK, fg=color,
                 font=("Helvetica", size), wraplength=950).pack(side="left", padx=5)

    def button(self, text, action):
        button = ttk.Button(self.line, text=text, command=lambda: self.guard(action))
        button.pack(side="left", padx=3)
        button.bind("<space>", self.stop_key)
        button.bind("<Return>", lambda _: button.invoke())

    def stop_key(self, event):
        self.stop()
        return "break"

    def combo(self, var, values, width):
        box = ttk.Combobox(self.line, textvariable=var, values=values, width=width, state="readonly")
        box.pack(side="left", padx=3)
        return box

    def guard(self, action):
        try:
            action()
        except Exception as exc:
            self.stop()
            self.message.set(str(exc)[:145])

    def quit(self):
        self.stop()
        self.root.destroy()

    def stop(self):
        if self.session:
            self.session.close()
        self.play = self.stream = self.session = None
        self.vector.delete("all")
        self.original.delete("all")
        self.info.set("")
        self.message.set("Stopped. Previous successful bake available via Play." if self.item else "Stopped.")

    def changed(self, *_):
        self.stop()
        try:
            count = (float(self.end.get())-float(self.start.get()))*int(self.fps.get())
            self.scrub.configure(to=max(1, min(299, round(count)-1)))
        except ValueError:
            pass

    def look_changed(self, event):
        self.controls["threshold"].set(128 if self.controls["look"].get() in ("Silhouette","Stable Colour") else 100)

    def reset(self):
        for key, var in self.controls.items():
            var.set(e.DEFAULT[key])

    def recipe(self):
        return {key:type(e.DEFAULT[key])(var.get()) for key,var in self.controls.items()}

    def choose(self):
        self.stop()
        path = filedialog.askopenfilename(filetypes=[("MP4","*.mp4")])
        if path:
            self.path = e.local(path)
            self.file.set(self.path.name[:25])
            if not self.clip_name.get().strip():
                self.clip_name.set(self.path.stem[:40])
            self.position.set(0)
            self.start.set("0")
            self.begin(lambda s: s.publish("duration", e.probe(s,self.path)))

    def relink(self):
        if not self.item:
            raise ValueError("Open a saved preview first")
        self.stop()
        path = filedialog.askopenfilename(filetypes=[("MP4","*.mp4")])
        if path:
            item = self.item
            self.begin(lambda s: s.publish("linked", e.relink(item,path)))

    def begin(self, task):
        self.stop()
        s = self.session = e.Session()
        self.started = time.monotonic()
        self.message.set("Working…  Escape cancels")
        def work():
            try:
                task(s)
            except Exception as exc:
                s.events.put(("error",str(exc)))
            finally:
                s.reap()
        threading.Thread(target=work, daemon=True).start()

    def compare(self, evolution=False):
        if not self.path:
            raise ValueError("Choose an MP4 first")
        from compare import Comparison
        start, end = [round(float(v.get())*1e6) for v in (self.start, self.end)]
        self.stop()
        view = tk.Toplevel(self.root)
        Comparison(view, self.path, start, end, int(self.fps.get()), self.recipe(), evolution=evolution)
        view.focus_set()

    def convert(self, draft):
        if not self.path:
            raise ValueError("Choose an MP4 first")
        start, end = [round(float(v.get())*1e6) for v in (self.start,self.end)]
        fps, recipe, path = int(self.fps.get()), self.recipe(), self.path
        if draft:
            start += round(self.position.get()*1e6/fps)
        self.begin(lambda s: e.bake(s,path,recipe,start,end,fps,draft))

    def live(self):
        key = self.sender.get()
        sender = self.sources[key] if key in self.sources else None
        recipe = self.recipe()
        if sender is None and key != "Synthetic · moving square":
            raise ValueError("Select a valid sender")
        self.begin_stream(recipe,sender)

    def begin_stream(self, recipe, sender):
        self.stop()
        self.session = e.Session()
        stream = self.stream = Stream(self.session)
        self.message.set("Waiting for frames…")
        def worker():
            try:
                stream.run(recipe,sender)
            except Exception as exc:
                stream.fail(str(exc))
            finally:
                stream.s.reap()
        threading.Thread(target=worker, daemon=True).start()

    def show(self, rgb, frame):
        w,h = e.size(self.recipe())
        image = tk.PhotoImage(data=f"P6\n{w} {h}\n255\n".encode()+rgb, format="PPM")
        self.image = image.subsample(2).zoom(3) if w==320 else image.subsample(4).zoom(3)
        self.original.delete("all")
        self.original.create_image(240,135,image=self.image)
        self.draw(frame)

    def draw(self, frame):
        self.vector.delete("all")
        from compare import vectors
        vectors(self.vector, frame, 0, 0, 480)
        counts = ""
        if "filtered" in frame:
            counts = (f"   filtered {frame['filtered']}   specks {frame['specks']}"
                      f"   rank drops {frame['rank_drops']}   budget drops {frame['budget_drops']}")
        self.info.set(f"{len(frame['points'])} / 500 points     {frame['kept']} paths{counts}     {frame['warning']}")

    def seek(self, value):
        if self.session or not self.item:
            return
        self.play = None
        self.review(int(float(value)))

    def review(self, index):
        frames = self.item["frames"]
        index = min(index,len(frames)-1)
        self.position.set(index)
        if self.thumbnails:
            header = b"P6\n160 90\n255\n"
            self.image = tk.PhotoImage(data=header+self.thumbnails[index], format="PPM").zoom(3)
            self.original.delete("all")
            self.original.create_image(240,135,image=self.image)
        self.draw(frames[index])
        self.message.set(f"Baked preview   {index+1} / {len(frames)}     {index/self.item['rate']:.3f} s")

    def warning(self):
        if self.item and not self.session:
            self.play = None
            n = len(self.item["frames"])
            for i in range(n):
                j = (self.position.get()+i+1)%n
                if self.item["frames"][j]["warning"]:
                    self.review(j)
                    return
            self.message.set("No frame warnings")

    def toggle(self):
        if not self.item or self.session:
            return
        if self.play is not None:
            self.play = None
        else:
            self.scrub.configure(to=len(self.item["frames"])-1)
            self.play = time.monotonic()
            self.handled = None

    def ready(self, item, thumbnails=None):
        self.item = item
        self.thumbnails = thumbnails or []
        self.scrub.configure(to=len(item["frames"])-1)
        self.original.delete("all")
        self.review(0)
        warnings = sum(bool(f["warning"]) for f in item["frames"])
        self.message.set(f"Ready     {len(item['frames'])} frames     {warnings} with warnings")

    def name(self):
        return self.clip_name.get().strip() or (self.path.stem[:40] if self.path else "") or "video clip"

    def save(self):
        if self.item and not self.session:
            name = self.name()
            self.library.save(self.item, name, self.mode.get())
            self.message.set(f"Saved in the preview library · {name}")
            if self.shelf:
                self.shelf.refresh()

    def export(self):
        if not self.item or self.session:
            raise ValueError("Convert or open a preview first")
        name = self.name()
        dest = filedialog.asksaveasfilename(defaultextension=".llvclip",
                                            filetypes=[("Laser Live clip","*.llvclip")],
                                            initialfile=e.sanitize_name(name)+".llvclip")
        if dest:
            saved = e.export_clip(dest, self.item, name, self.mode.get())
            self.message.set("Exported for Laser Live · "+saved.name)

    def open(self):
        self.stop()
        if self.shelf:
            self.shelf.window.lift()
        else:
            self.shelf = Shelf(self)

    def open_file(self):
        file = filedialog.askopenfilename(initialdir=HOME, filetypes=[("Preview","*.preview")])
        if file:
            self.reopen(e.load(Path(file)), "", "Loop")
        return bool(file)

    def blank(self):
        self.item = self.play = None
        self.thumbnails = []
        self.original.delete("all")
        self.vector.delete("all")

    def reopen(self, item, name, playback):
        self.stop()
        self.path = None
        self.file.set("Offline · relink to edit")
        for key, value in item["recipe"].items():
            self.controls[key].set(value)
        self.fps.set(str(item["rate"]))
        self.start.set(str(item["start"]/1e6))
        self.end.set(str(item["end"]/1e6))
        self.clip_name.set(name)
        self.mode.set(playback)
        self.ready(item)

    def update(self):
        if self.stream:
            pair = self.stream.poll()
            if pair:
                self.show(*pair)
                self.message.set(self.stream.stats())
            return
        if self.session:
            if time.monotonic()-self.started >= 60:
                raise TimeoutError("Job exceeded 60 s")
            try:
                event = self.session.events.get_nowait()
            except queue.Empty:
                return
            kind,*args = event
            if kind == "progress":
                i,n,rgb,frame = args
                self.show(rgb,frame)
                self.message.set(f"Converting {i} / {n}")
                if n == 1:
                    self.message.set("Draft sample · no temporal history")
                return
            thumbnails = self.session.thumbnails
            self.session = None
            if kind == "linked":
                self.path = args[0]
                self.file.set(self.path.name[:25])
                self.message.set("Source verified. Ready to edit.")
            if kind == "error":
                raise ValueError(args[0])
            if kind == "draft":
                self.message.set("Draft sample · no temporal history")
            if kind == "duration":
                self.end.set(str(min(10,args[0]/1e6)))
                self.message.set("Set trim and choose Draft or Convert")
            if kind == "ready":
                self.ready(args[0], thumbnails)
            if kind == "sources":
                self.sources = {f"{i+1} · {a} · {b}":[a,b] for i,(a,b) in enumerate(args[0])}
                self.senders.configure(values=["Synthetic · moving square",*self.sources])
                self.sender.set("Synthetic · moving square")
                self.message.set(f"{len(self.sources)} senders found · Select one explicitly")
        elif self.play is not None:
            n = len(self.item["frames"])
            i = int((time.monotonic()-self.play)*self.item["rate"])
            j = e.slot(i,n,self.mode.get())
            if j is None:
                self.stop()
                self.message.set("Once complete · blank")
            elif j != self.handled:
                self.review(j)
                self.handled = j

    def tick(self):
        try:
            self.update()
        except Exception as exc:
            reason = self.stream.error if self.stream else ""
            self.stop()
            self.message.set(reason or str(exc))
        self.root.after(16,self.tick)


class Shelf:
    """The saved previews: open or delete one. Works without the movies."""
    def __init__(self, app):
        self.app = app
        self.entries = {}
        self.window = win = tk.Toplevel(app.root, bg=DARK, padx=16, pady=16)
        win.title("Preview library   /   Simulator only")
        columns = dict(name=("Name",240), frames=("Frames",70), rate=("fps",50), playback=("Playback",90),
                       warnings=("Warnings",80), saved=("Saved (UTC)",170), state=("",110))
        box = tk.Frame(win, bg=DARK)
        box.pack(fill="both", expand=True)
        self.tree = ttk.Treeview(box, columns=list(columns), show="headings", height=12, selectmode="browse")
        for key, (title, width) in columns.items():
            self.tree.heading(key, text=title)
            self.tree.column(key, width=width, anchor="w")
        bar = ttk.Scrollbar(box, command=self.tree.yview)
        self.tree.configure(yscrollcommand=bar.set)
        self.tree.pack(side="left", fill="both", expand=True)
        bar.pack(side="left", fill="y")
        self.note = tk.StringVar()
        tk.Label(win, textvariable=self.note, bg=DARK, fg=ACCENT, anchor="w").pack(fill="x", pady=8)
        row = tk.Frame(win, bg=DARK)
        row.pack(fill="x")
        for text, action in (("Open", self.open), ("Delete", self.delete), ("Open file…", self.open_file),
                             ("Close", self.close)):
            button = ttk.Button(row, text=text, command=lambda run=action: self.guard(run))
            button.pack(side="left", padx=4)
            button.bind("<space>", self.app.stop_key)
            button.bind("<Return>", lambda _, b=button: b.invoke())
            if text == "Delete":
                self.remove = button
        self.tree.bind("<<TreeviewSelect>>", self.disarm)
        self.tree.bind("<Double-1>", lambda _: self.guard(self.open))
        win.protocol("WM_DELETE_WINDOW", self.close)
        for key in ("<Escape>", "<space>"):
            win.bind(key, lambda _: self.app.stop())
        self.confirming = None
        self.guard(self.refresh)

    def guard(self, action):
        try:
            action()
        except Exception as error:
            self.note.set(str(error))

    def refresh(self):
        self.entries = {i["id"]: i for i in reversed(self.app.library.items())}
        self.tree.delete(*self.tree.get_children())
        for id, i in self.entries.items():
            self.tree.insert("", "end", id, values=(i["name"], i["frames"], i["rate"], i["playback"], i["warnings"],
                             i["saved_utc"][:19].replace("T"," "), "bake missing" if i["missing"] else ""))
        self.note.set(str(self.app.library.dir) if self.entries else "No saved previews yet. Convert a movie, then Save preview.")
        self.disarm()

    def selected(self):
        chosen = self.tree.selection()
        if not chosen:
            raise ValueError("Select a preview first")
        return chosen[0]

    def disarm(self, _=None):
        self.confirming = None
        self.remove.configure(text="Delete")

    def open(self):
        id = self.selected()
        entry = self.entries[id]
        self.app.stop()
        try:
            item = self.app.library.load(id)
        except (ValueError, OSError):
            # Nothing usable: show nothing rather than the previous clip.
            self.app.blank()
            raise
        self.app.reopen(item, entry["name"], entry["playback"])
        self.close()

    def open_file(self):
        if self.app.open_file():
            self.close()

    def delete(self):
        id = self.selected()
        if self.confirming != id:
            self.confirming = id
            self.remove.configure(text="Delete for good?")
            return
        self.app.library.delete(id)
        self.refresh()

    def close(self):
        self.app.shelf = None
        self.window.destroy()


if __name__ == "__main__":
    window = tk.Tk()
    App(window)
    window.mainloop()
