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
    with tempfile.TemporaryDirectory() as tmp, patch.object(app,"HOME",Path(tmp)):
        ui.save()
        saved, = Path(tmp).glob("*.preview")
        with patch.object(app.filedialog,"askopenfilename",return_value=str(saved)):
            ui.open()
        assert ui.path is None and ui.item and ui.vector.find_all()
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
    print("PASS draft, 250 frames, playback, save, reopen, relink, mock live, disconnect, cancel")
finally:
    ui.quit()
