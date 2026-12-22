"""Display-session smoke test. Tk stays withdrawn. No device or network sources."""
import sys
import tempfile
from unittest.mock import patch
import app
import time
from pathlib import Path
import tkinter as tk
from app import App


def pump(until, timeout=10):
    deadline = time.monotonic()+timeout
    while time.monotonic() < deadline:
        window.update()
        if until():
            return
        time.sleep(.005)
    raise AssertionError(ui.message.get())


window = tk.Tk()
window.withdraw()
ui = App(window)
ui.path = Path(sys.argv[1]).resolve()
try:
    buttons = [child for row in window.winfo_children() for child in row.winfo_children()
               if isinstance(child, app.ttk.Button)]
    button = next(b for b in buttons if b.cget("text")=="Convert")
    with patch.object(ui,"guard") as action, patch.object(ui,"stop") as stop:
        # A withdrawn window cannot take OS focus. Check tag priority and callback.
        assert button.bindtags()[0] == button._w and "stop_key" in button.bind("<space>")
        assert ui.stop_key(None) == "break"
        stop.assert_called_once()
        action.assert_not_called()
    ui.controls["look"].set("Silhouette")
    ui.look_changed(None)
    assert ui.recipe()["threshold"] == 128
    ui.reset()
    assert ui.recipe() == app.e.DEFAULT
    ui.convert(True)
    pump(lambda: ui.session is None)
    assert "Draft" in ui.message.get(), ui.message.get()
    ui.convert(False)
    pump(lambda: ui.session is None)
    assert len(ui.item["frames"]) == 250
    ui.toggle()
    pump(lambda: ui.position.get() >= 3)
    ui.stop()
    assert len(ui.thumbnails)==250
    with tempfile.TemporaryDirectory() as tmp:
        ui.library = app.library.Library(Path(tmp))
        ui.clip_name.set("Window check")
        ui.mode.set("Hold")
        ui.save()
        saved = ui.item
        ui.clip_name.set("")
        ui.mode.set("Loop")
        ui.open()
        shelf = ui.shelf
        id, = shelf.tree.get_children()
        shelf.tree.selection_set(id)
        window.update()
        shelf.guard(shelf.open)
        assert ui.shelf is None and ui.path is None and ui.item == saved and ui.vector.find_all(), ui.message.get()
        assert (ui.clip_name.get(), ui.mode.get()) == ("Window check", "Hold")
        # A bake that is gone previews blank and says so.
        copy = ui.library.path(id).read_bytes()
        ui.library.path(id).unlink()
        ui.open()
        shelf = ui.shelf
        shelf.tree.selection_set(id)
        window.update()
        shelf.guard(shelf.open)
        assert ui.item is None and not ui.vector.find_all() and "missing" in shelf.note.get()
        ui.library.path(id).write_bytes(copy)
        shelf.guard(shelf.open)
        assert ui.item == saved
        ui.open()
        shelf = ui.shelf
        shelf.tree.selection_set(id)
        window.update()
        shelf.guard(shelf.delete)
        assert ui.library.items(), "Delete asks first"
        shelf.guard(shelf.delete)
        assert not ui.library.items() and not shelf.tree.get_children()
        shelf.close()
        with patch.object(app.filedialog,"askopenfilename",return_value=sys.argv[1]):
            ui.relink()
            pump(lambda: ui.session is None)
            assert ui.path == Path(sys.argv[1]).resolve()
    ui.live()
    pump(lambda: ui.stream is None or ui.stream.processed >= 5)
    assert ui.stream and ui.vector.find_all(), ui.message.get()
    ui.stream.fail("test disconnect")
    pump(lambda: ui.stream is None)
    assert not ui.vector.find_all()
    ui.convert(False)
    ui.stop()
    assert ui.item and not ui.session
    print("PASS draft, 250 frames, playback, library save, reopen, missing bake, delete, relink, mock live, disconnect, cancel")
finally:
    ui.quit()
