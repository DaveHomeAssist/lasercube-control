"""Window check using a two-second 25 fps moving figure. --play leaves it open."""
import sys
import time
import tkinter as tk
from pathlib import Path

from compare import Comparison


root = tk.Tk()
if "--evolution" in sys.argv:
    from app import App
    import engine as e
    win = tk.Toplevel(root)
    win.withdraw()
    editor = App(win)
    def widgets(widget):
        yield widget
        for child in widget.winfo_children():
            yield from widgets(child)
    slider = next(w for w in widgets(win) if isinstance(w, tk.Scale) and w.cget("label")=="Tolerance")
    for i in range(1,33):
        slider.set(i/4)
        recipe = editor.recipe()
        assert recipe["detail"] == i/4, recipe
        e.validate_recipe(recipe)
        session = e.Session()
        try:
            worker = e.Converter(session, recipe)
            worker.frame(bytes(worker.length))
        finally:
            session.reap()
    print("PASS 32 Tk tolerance steps")
    win.destroy()
view = Comparison(root, Path(sys.argv[1]), evolution="--evolution" in sys.argv)
root.lift()
root.focus_force()


def pump(test):
    until = time.monotonic()+8
    while time.monotonic()<until:
        root.update()
        if test():
            return
        time.sleep(.005)
    raise RuntimeError(view.status or "Comparison timed out")


pump(lambda: view.clip and view.last is not None and view.last >= 3)
assert len(view.clip.frames) == 50
view.seek(24)
pump(lambda: view.last == 24)
view.switch()
pump(lambda: view.last == 24)
labels = [view.canvas.itemcget(i,"text") for i in view.canvas.find_all()
          if view.canvas.type(i)=="text"]
assert "Export CSV" in labels
assert sum("500 points" in label for label in labels) == 2
assert view.clock.index == 24
view.step(1)
pump(lambda: view.last == 25)
view.switch()
view.toggle()
pump(lambda: view.last is not None and view.last > 30)
pump(lambda: view.last < 20)
assert not view.science and view.clock.anchor is not None
assert sum(view.canvas.type(i)=="image" for i in view.canvas.find_all()) == 1
assert all(view.clip.frames[view.last][i]["kept"] for i in (1,2))
print("PASS 50 frames, paused sync, diagnostics, step, clean mode, loop wrap",
      view.clip.path.name, view.last+1, root.winfo_geometry(),flush=True)
if "--play" in sys.argv:
    root.mainloop()
else:
    view.close()
