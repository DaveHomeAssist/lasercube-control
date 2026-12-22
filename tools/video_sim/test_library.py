"""T217: the converter's shelf in the shared media folder. Offline, no Tk, no FFmpeg."""
import copy
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import engine as e
import library


def bake(source="0", frames=2, warning=""):
    points = [[0, 0, 255, 0, 0, 1], [0, 400, 0, 0, 0, 0]]
    return dict(version=1, recipe=dict(e.DEFAULT), start=0, end=frames*100000, rate=10, source=source*64,
                frames=[dict(points=copy.deepcopy(points), kept=1, warning=warning) for _ in range(frames)])


class LibraryTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.media = Path(tmp.name) / "media"
        self.lib = library.Library(self.media)

    def test_saved_item_reopens_without_the_movie(self):
        item = bake(warning="reduced")
        id = self.lib.save(item, "Logo spin", "Hold")
        again = library.Library(self.media)
        entry, = again.items()
        self.assertEqual((entry["id"], entry["name"], entry["playback"]), (id, "Logo spin", "Hold"))
        self.assertEqual((entry["frames"], entry["rate"], entry["start"], entry["end"]), (2, 10, 0, 200000))
        self.assertEqual((entry["source"], entry["recipe"], entry["warnings"]), ("0"*64, e.DEFAULT, 2))
        self.assertEqual(entry["converter"], library.CONVERTER)
        self.assertEqual(again.load(id), item)

    def test_same_bake_is_one_item_with_the_newest_name(self):
        first = self.lib.save(bake(), "a", "Loop")
        self.assertEqual(self.lib.save(bake(), "b", "Once"), first)
        entry, = self.lib.items()
        self.assertEqual((entry["name"], entry["playback"]), ("b", "Once"))
        self.assertEqual(len(list(self.lib.dir.glob("*.preview"))), 1)

    def test_interrupted_index_write_keeps_the_old_index_and_loses_nothing(self):
        self.lib.save(bake("0"), "kept", "Loop")
        with patch.object(library.os, "replace", side_effect=OSError("power cut")):
            with self.assertRaises(OSError):
                self.lib.save(bake("0"), "renamed", "Loop")
        self.assertEqual([i["name"] for i in self.lib.items()], ["kept"])
        # A bake that landed before its index entry is found again.
        e.save(self.lib.dir, bake("1"))
        found = library.Library(self.media).items()
        self.assertEqual(len(found), 2)
        self.assertTrue(any(i["name"].startswith("Recovered") for i in found))

    def test_damaged_index_is_set_aside_and_rebuilt(self):
        id = self.lib.save(bake(), "logo", "Loop")
        for bad in (b"{broken", b"[]", b'{"format":"other","version":1,"items":[]}'):
            self.lib.index.write_bytes(bad)
            self.assertEqual([i["id"] for i in self.lib.items()], [id])
        self.assertTrue(list(self.lib.dir.glob("index.damaged-*")))

    def test_newer_index_is_refused_and_left_alone(self):
        self.lib.save(bake(), "logo", "Loop")
        newer = json.dumps(dict(format=library.FORMAT, version=2, items=[])).encode()
        self.lib.index.write_bytes(newer)
        with self.assertRaisesRegex(ValueError, "newer"):
            self.lib.items()
        with self.assertRaisesRegex(ValueError, "newer"):
            self.lib.save(bake("1"), "x", "Loop")
        self.assertEqual(self.lib.index.read_bytes(), newer)

    def test_missing_or_damaged_bake_is_listed_but_does_not_open(self):
        a, b = self.lib.save(bake("0"), "gone", "Loop"), self.lib.save(bake("1"), "bad", "Loop")
        self.lib.path(a).unlink()
        self.lib.path(b).write_bytes(b"broken")
        self.assertEqual({i["name"]: i["missing"] for i in self.lib.items()}, dict(gone=True, bad=False))
        for id in (a, b):
            with self.assertRaises(ValueError):
                self.lib.load(id)

    def test_ids_cannot_leave_the_folder(self):
        for id in ("../index", "", "a"*63, "A"*64, "/etc/passwd"):
            with self.assertRaises(ValueError):
                self.lib.load(id)
            with self.assertRaises(ValueError):
                self.lib.delete(id)

    def test_delete_removes_only_that_item(self):
        a, b = self.lib.save(bake("0"), "a", "Loop"), self.lib.save(bake("1"), "b", "Loop")
        self.lib.delete(a)
        self.assertEqual([i["id"] for i in self.lib.items()], [b])
        self.assertFalse(self.lib.path(a).exists())

    def test_limits_refuse_before_writing(self):
        self.lib.save(bake("0"), "a", "Loop")
        with patch.object(library, "MAX_ITEMS", 1), self.assertRaisesRegex(ValueError, "full"):
            self.lib.save(bake("1"), "b", "Loop")
        with patch.object(library, "MAX_BYTES", 10), self.assertRaisesRegex(ValueError, "full"):
            self.lib.save(bake("1"), "b", "Loop")
        self.assertEqual(len(list(self.lib.dir.glob("*.preview"))), 1)
        with self.assertRaises(ValueError):
            self.lib.save(bake("1"), "b", "Sideways")
        with self.assertRaises(ValueError):
            self.lib.save(bake("1"), "x"*41, "Loop")

    def test_engine_files_are_never_touched(self):
        self.media.mkdir()
        shared = self.media / "index.json"
        shared.write_bytes(b"engine owns this")
        self.lib.delete(self.lib.save(bake(), "a", "Loop"))
        self.assertEqual(shared.read_bytes(), b"engine owns this")
        self.assertEqual({p.name for p in self.media.iterdir()}, {"index.json", library.FOLDER})

    def test_media_folder_matches_the_engine(self):
        with patch.dict(os.environ, LASERCUBE_MEDIA_DIR="/x/media"):
            self.assertEqual(library.media_dir(), Path("/x/media"))
        env = dict(HOME="/home/op", USERPROFILE="/home/op", APPDATA="/roam")
        with patch.dict(os.environ, env, clear=True):
            base = Path("/roam/lasercube-control") if os.name == "nt" else Path("/home/op/.lasercube-control")
            self.assertEqual(library.media_dir(), base / "media")


if __name__ == "__main__":
    unittest.main()
