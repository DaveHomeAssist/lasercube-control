"""The converter's own shelf in Laser Live's media folder (T217). Simulator only.

    <media dir>/video-sim/
      index.json        names, playback, recipe and timing of each saved bake
      <sha256>.preview  one validated bake, named by its content

Laser Live never lists this folder: its index does not name these bakes, and a
64 digit id is not a media id a show can hold. A clip reaches a cue pad only
through Export for Laser Live and an import there. No movie is copied.
"""
import hashlib
import json
import os
from pathlib import Path
import re
import tempfile
import time

import engine as e

FOLDER = "video-sim"
FORMAT = "lasercube-video-preview"
VERSION = 1
CONVERTER = "video_sim-1"
MAX_ITEMS = 256
MAX_BYTES = 1 << 30
MAX_INDEX = 4 << 20
MODES = ("Loop", "Once", "Hold", "Ping-pong")


def media_dir():
    """The folder the engine uses: resolve_dir() in src/media.rs."""
    if os.environ.get("LASERCUBE_MEDIA_DIR"):
        return Path(os.environ["LASERCUBE_MEDIA_DIR"])
    if os.name == "nt" and os.environ.get("APPDATA"):
        return Path(os.environ["APPDATA"]) / "lasercube-control" / "media"
    return Path(os.environ.get("HOME") or os.environ.get("USERPROFILE") or ".") / ".lasercube-control" / "media"


def describe(id, item, name, playback):
    return dict(id=id, name=name, playback=playback, converter=CONVERTER, source=item["source"],
                recipe=item["recipe"], start=item["start"], end=item["end"], rate=item["rate"],
                frames=len(item["frames"]), warnings=sum(bool(f["warning"]) for f in item["frames"]),
                saved_utc=time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()))


class Library:
    def __init__(self, media=None):
        self.dir = Path(media or media_dir()) / FOLDER
        self.index = self.dir / "index.json"

    def path(self, id):
        if not isinstance(id, str) or not re.fullmatch("[0-9a-f]{64}", id):
            raise ValueError("Invalid preview id")
        return self.dir / (id+".preview")

    def items(self):
        """Saved previews, oldest first. `missing` marks one whose bake is gone."""
        return [dict(i, missing=not self.path(i["id"]).exists()) for i in self._read()]

    def load(self, id):
        path = self.path(id)
        if not path.exists():
            raise ValueError("The saved bake is missing")
        return e.load(path)

    def save(self, item, name, playback):
        """Save a bake. The same bake again only updates its name and playback."""
        e.validate(item)
        name = e.sanitize_name(name)
        if playback not in MODES:
            raise ValueError("Invalid playback")
        items = self._read()
        data = e.encode(item)
        id = hashlib.sha256(data).hexdigest()
        others = [i for i in items if i["id"] != id]
        used = sum(p.stat().st_size for p in self.dir.glob("*.preview") if p.stem != id)
        if len(others) >= MAX_ITEMS or used+len(data) > MAX_BYTES:
            raise ValueError("The preview library is full. Delete a preview first")
        e.save(self.dir, item)
        self._write(others+[describe(id, item, name, playback)])
        return id

    def delete(self, id):
        path = self.path(id)
        # Bake first: an entry without a bake says so, a bake without an entry
        # would come back as recovered.
        path.unlink(missing_ok=True)
        self._write([i for i in self._read() if i["id"] != id])

    def _read(self):
        items = []
        if self.index.exists():
            with self.index.open("rb") as f:
                data = f.read(MAX_INDEX+1)
            try:
                items = self._parse(data)
            except (ValueError, TypeError, KeyError, AttributeError) as err:
                if isinstance(err, NewerIndex):
                    raise
                os.replace(self.index, self.dir / f"index.damaged-{time.time_ns()}")
        known = {i["id"] for i in items}
        for path in sorted(self.dir.glob("*.preview")):
            if path.stem in known:
                continue
            try:
                items.append(describe(path.stem, e.load(self.path(path.stem)), "Recovered "+path.stem[:8], "Loop"))
            except (ValueError, TypeError, KeyError, OSError):
                pass  # Not a bake this converter can open; leave the file alone.
        return items

    def _parse(self, data):
        if len(data) > MAX_INDEX:
            raise ValueError("Oversized index")
        doc = json.loads(data)
        if doc["format"] != FORMAT:
            raise ValueError("Not a preview index")
        if type(doc["version"]) is int and doc["version"] > VERSION:
            raise NewerIndex("This preview library was written by a newer converter")
        if doc["version"] != VERSION:
            raise ValueError("Unknown index version")
        for i in doc["items"]:
            self.path(i["id"])
            e.sanitize_name(i["name"])
            e.validate_recipe(i["recipe"])
            if i["playback"] not in MODES or not all(
                    type(i[k]) is int and i[k] >= 0 for k in ("start", "end", "rate", "frames", "warnings")):
                raise ValueError("Invalid index entry")
        return doc["items"]

    def _write(self, items):
        self.dir.mkdir(parents=True, exist_ok=True)
        data = json.dumps(dict(format=FORMAT, version=VERSION, items=items), allow_nan=False, indent=1).encode()
        with tempfile.NamedTemporaryFile(dir=self.dir, delete=False, suffix=".partial") as f:
            f.write(data)
            f.flush()
            os.fsync(f.fileno())
        try:
            os.replace(f.name, self.index)
        except OSError:
            os.unlink(f.name)
            raise


class NewerIndex(ValueError):
    """Written by a later version: refuse, and leave it alone."""
