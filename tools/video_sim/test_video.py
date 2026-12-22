"""Offline regression suite. All media and senders are synthetic."""
import ast
import ctypes
import hashlib
import io
import sys
from pathlib import Path
import subprocess
import tempfile
import threading
import time
import unittest
from unittest.mock import Mock, patch

import engine as e
from live import Stream
from receiver import Frame, pixels, receive, HEADER


def pattern(x=50, color=b"\xff\x00\x00", second=False):
    row = bytearray(960)
    row[x*3:(x+40)*3] = color*40
    if second:
        row[600:720] = b"\x00\x00\xff"*40
    return bytes(960*40)+bytes(row)*40+bytes(960*100)


def fixture(path, expr="testsrc2=duration=10:size=320x180:rate=25", options=()):
    subprocess.run(["ffmpeg","-v","error","-nostdin","-f","lavfi","-i",expr,
                    "-threads","2","-pix_fmt","yuv420p","-c:v","libx264",*options,str(path)],
                   check=True, timeout=10)


class TestVideo(unittest.TestCase):
    def setUp(self):
        self.s = e.Session()
        self.addCleanup(self.s.reap)

    def test_isolated(self):
        with patch.object(subprocess,"Popen",side_effect=AssertionError("unexpected process")), \
             patch("socket.socket",side_effect=AssertionError("unexpected socket")):
            for mode in ("external","armed","hardware","",None):
                with self.assertRaises(PermissionError):
                    e.Session(mode)
            self.s.close()
            with self.assertRaises(PermissionError):
                self.s.publish("ready",{})
            with self.assertRaises(PermissionError):
                self.s.spawn(["unused"])

    def test_invalid_recipe_and_truncation(self):
        for key, value in (("detail",0), ("look","unknown"), ("stability",1)):
            result = subprocess.run([e.WORKER],input=e.encode({**e.DEFAULT,key:value})+b"\n",
                                    capture_output=True)
            self.assertNotEqual(result.returncode,0)
        result = subprocess.run([e.WORKER],input=e.encode(e.DEFAULT)+b"\nxx",capture_output=True)
        self.assertNotEqual(result.returncode,0)

    def test_black_and_budget(self):
        c = e.Converter(self.s,e.DEFAULT)
        self.assertFalse(any(p[-1] for p in c.frame(bytes(c.length))["points"]))
        noise = hashlib.shake_128(b"fixture").digest(c.length)
        for body in (noise,pattern(),noise,pattern(second=True)):
            points = c.frame(body)["points"]
            self.assertLessEqual(len(points),500)
            for p in points:
                self.assertLessEqual(max(abs(p[0]),abs(p[1])),10000)

    def test_geometry_colour_and_gaps(self):
        c = e.Converter(self.s,e.DEFAULT)
        a = c.frame(pattern(second=True))
        self.assertEqual(a,c.frame(pattern(second=True)))
        lit = [p for p in a["points"] if p[-1]]
        self.assertTrue(any(p[2]>200 for p in lit))
        self.assertTrue(any(p[4]>200 for p in lit))
        self.assertFalse(any(-3500<p[0]<1800 for p in lit))
        self.assertGreaterEqual(a["kept"],2)
        self.assertFalse(any(p[-1] for p in c.frame(bytes(c.length))["points"]))

    def test_movement_and_silhouette(self):
        c = e.Converter(self.s,dict(e.DEFAULT, look="Silhouette", threshold=128))
        def bounds(x):
            xs = [p[0] for p in c.frame(pattern(x,b"\xff"*3))["points"] if p[-1]]
            return min(xs),max(xs)
        a,b = bounds(10), bounds(110)
        self.assertAlmostEqual(b[0]-a[0],6250,delta=2)
        self.assertAlmostEqual(b[1]-a[1],6250,delta=2)

    def test_slot(self):
        for mode, expected in [("Once",[0,1,2,None,None]),("Loop",[0,1,2,0,1]),
                               ("Hold",[0,1,2,2,2]),("Ping-pong",[0,1,2,1,0])]:
            self.assertEqual([e.slot(i,3,mode) for i in range(5)],expected)
        self.assertEqual(e.slot(11,1,"Ping-pong"),0)
        self.assertEqual(e.samples(11111,111112,30,200000),4)
        with self.assertRaises(ValueError):
            e.samples(0,10000001,30,11000000)

    def test_decoder_store(self):
        with tempfile.TemporaryDirectory() as name:
            path = Path(name)/"source.mp4"
            fixture(path)
            e.bake(self.s,path,e.DEFAULT,0,10_000_000,25)
            while not self.s.events.empty():
                event = self.s.events.get()
            self.assertEqual(event[0],"ready")
            item = event[1]
            self.assertEqual(len(item["frames"]),250)
            self.assertEqual(len(self.s.thumbnails),250)
            self.assertEqual(len(self.s.thumbnails[0]),160*90*3)
            self.assertEqual(e.relink(item,path),path.resolve())
            saved = e.save(path.parent,item)
            self.assertEqual(e.save(path.parent,item),saved)
            with patch("engine.os.replace",side_effect=OSError("interrupted")):
                with self.assertRaises(OSError):
                    e.save(path.parent,dict(item,source="a"*64))
            path.write_bytes(b"invalid")
            with self.assertRaises(ValueError):
                e.relink(item,path)
            with self.assertRaises(ValueError):
                e.probe(self.s,path)
            self.assertEqual(e.load(saved),item)
            saved.write_bytes(b"broken")
            with self.assertRaises(ValueError):
                e.load(saved)
            item["frames"][0]["points"] = [[0,0,999,0,0,1]]
            with self.assertRaises(ValueError):
                e.validate(item)

    def test_timestamp_sampling(self):
        with tempfile.TemporaryDirectory() as name:
            path = Path(name)/"variable.mp4"
            fixture(path,"testsrc2=duration=2:size=180x320:rate=10",
                    ["-vf",r"select=not(eq(n\,2))","-fps_mode","vfr"])
            e.probe(self.s,path)
            c = e.Converter(self.s,e.DEFAULT)
            p = e.decoder(self.s,path,e.DEFAULT,0,10,4)
            frames = [p.stdout.read(c.length) for _ in range(4)]
            self.assertEqual(frames[1],frames[2])
            self.assertNotEqual(frames[2],frames[3])
            self.assertEqual(frames[2][:90],bytes(90))
            trimmed = e.decoder(self.s,path,e.DEFAULT,250000,10,1)
            self.assertEqual(trimmed.stdout.read(c.length),frames[2])

    def test_cancel(self):
        c = e.Converter(self.s,e.DEFAULT)
        self.s.close()
        self.assertIsNotNone(c.p.wait(timeout=2))
        with self.assertRaises(PermissionError):
            c.frame(pattern())

    def test_latest_and_expiry(self):
        now = [0.]
        live = Stream(self.s,lambda:now[0])
        live.offer(0,(1,1),1,b"a")
        now[0] = .01
        live.offer(.01,(1,1),2,b"b")
        live.offer(.009,(1,1),1,b"late")
        self.assertEqual(live.dropped,2)
        self.assertEqual(live.take(),(.01,b"b"))
        live.complete(.01,b"b",{},1)
        now[0] = .259
        self.assertEqual(live.poll(),(b"b",{}))
        now[0] = .260
        with self.assertRaises(PermissionError):
            live.poll()
        with self.assertRaises(PermissionError):
            live.complete(.01,b"b",{},1)
        self.assertIsNone(live.output)

    def test_change_and_restart(self):
        for _ in range(100):
            s = e.Session()
            live = Stream(s,lambda:0.)
            live.offer(0,(2,2),0,b"a")
            live.offer(.01,(3,3),1,b"b")
            self.assertIsNone(live.pending)
            with self.assertRaises(PermissionError):
                live.poll()
            s.reap()

    def test_live_parity(self):
        file = e.Converter(self.s,e.DEFAULT)
        live = e.Converter(self.s,e.DEFAULT)
        stream = Stream(self.s)
        for i in range(10):
            rgb = pattern(50+i)
            stream.offer(time.monotonic(),(320,180),i,rgb)
            stamp, data = stream.take()
            stream.complete(stamp,data,live.frame(data),0)
            self.assertEqual(stream.poll()[1],file.frame(rgb))

    def test_sdk_boundary(self):
        source = ["Arena", "127.0.0.1:1000"]
        sdk = Mock()
        with patch("receiver.discover",return_value=[source,source]):
            with self.assertRaises(ValueError):
                receive(sdk,source,320)
        sdk.NDIlib_recv_create_v3.assert_not_called()
        data = ctypes.create_string_buffer(b"\x10\x20\x30\x00"*16)
        calls = []
        def capture(rx, pointer, audio, metadata, timeout):
            if calls:
                return 4
            calls.append(1)
            frame = ctypes.cast(pointer,ctypes.POINTER(Frame)).contents
            frame.w = frame.h = 4
            frame.stride = 16
            frame.kind = 1
            frame.timestamp = 123
            frame.data = ctypes.addressof(data)
            frame.fourcc = int.from_bytes(b"BGRX","little")
            return 1
        sdk.NDIlib_recv_capture_v3.side_effect = capture
        output = io.BytesIO()
        with patch("receiver.discover",return_value=[source]), patch.object(sys,"stdout") as pipe:
            pipe.buffer = output
            with self.assertRaisesRegex(RuntimeError,"Source lost"):
                receive(sdk,source,320)
        sdk.NDIlib_recv_free_video_v2.assert_called_once()
        sdk.NDIlib_recv_destroy.assert_called_once()
        payload = output.getvalue()
        self.assertEqual(HEADER.unpack_from(payload)[1:],(4,4,123))
        self.assertEqual(len(payload),HEADER.size+320*180*3)
        self.assertEqual(payload[HEADER.size+480:HEADER.size+483],bytes((48,32,16)))

    def test_sender_clock_fallback_and_loss(self):
        t = [0.]
        stream = Stream(self.s,lambda:t[0])
        for i, pts in enumerate([2**63-1,2**63-1,100,100,1,2,None,3,4]):
            t[0] = i*.04
            stream.offer(t[0],(2,2),pts,b"a")
            self.assertEqual(stream.take(),(t[0],b"a"))
            stream.complete(t[0],b"a",{},1)
        self.assertEqual((stream.received,stream.dropped,stream.fallbacks),(9,0,5))
        t[0] += .251
        with self.assertRaises(PermissionError):
            stream.poll()
        self.assertIsNone(stream.output)

    def test_source_area_and_reductions(self):
        c = e.Converter(self.s,e.DEFAULT)
        for side in (1,2,3):
            body = bytearray(c.length)
            for y in range(50,50+side):
                start = (320*y+50)*3
                body[start:start+3*side] = bytes([255])*3*side
            frame = c.frame(body)
            self.assertEqual(frame["specks"],int(side<3))
            self.assertLess(len(frame["points"]),80)
            if side<3:
                self.assertFalse(any(p[-1] for p in frame["points"]))
            self.assertEqual(frame["warning"],"")
        grid = b"".join(bytes([255 if x%25<8 and y%25<8 else 0])*3
                        for y in range(180) for x in range(320))
        frame = c.frame(grid)
        self.assertGreater(frame["filtered"],0)
        self.assertGreater(frame["rank_drops"],0)
        self.assertGreater(frame["budget_drops"],0)
        self.assertEqual(frame["warning"],"reduced")
        self.assertEqual(frame["input"],sum(frame[k] for k in
                         ("filtered","rank_drops","budget_drops","kept")))
        self.assertEqual(c.frame(pattern(second=True))["warning"],"")

    def test_export_for_laser_live(self):
        frame = dict(points=[[0,0,255,0,0,1],[100,0,0,0,0,0]], input=1, kept=1, warning="")
        item = dict(version=1, recipe=e.DEFAULT, start=0, end=40000, rate=25,
                    source="0"*64, frames=[frame])
        with tempfile.TemporaryDirectory() as directory:
            preview = e.save(Path(directory), item)
            dest = Path(directory)/"logo.llvclip"
            saved = e.export_clip(dest, item, "logo", "Loop")
            self.assertEqual(saved, dest)
            clip = e.load_export(saved)
            self.assertEqual(clip["format"], "lasercube-video-clip")
            self.assertEqual(clip["name"], "logo")
            self.assertEqual(clip["fps"], 25)
            self.assertEqual(clip["playback"], "loop")
            self.assertEqual(clip["frames"], item["frames"])
            self.assertEqual(e.load(preview), item)
            with self.assertRaises(ValueError):
                e.export_clip(dest, item, "", "Loop")
            with patch("engine.os.replace", side_effect=OSError("interrupted")):
                with self.assertRaises(OSError):
                    e.export_clip(Path(directory)/"other.llvclip", item, "logo", "Once")
            self.assertFalse((Path(directory)/"other.llvclip").exists())

    def test_legacy_snapshot(self):
        frame = dict(points=[],input=1,kept=0,warning="no path fits")
        item = dict(version=1,recipe=e.DEFAULT,start=0,end=40000,rate=25,
                    source="0"*64,frames=[frame])
        with tempfile.TemporaryDirectory() as directory:
            self.assertEqual(e.load(e.save(Path(directory),item)),item)
        frame["filtered"] = -1
        with self.assertRaises(ValueError):
            e.validate(item)

    def test_anamorphic_and_decode_error(self):
        with tempfile.TemporaryDirectory() as name:
            path = Path(name)/"wide.mp4"
            fixture(path,"color=white:size=160x160:duration=1",["-vf","setsar=2/1"])
            p = e.decoder(self.s,path,e.DEFAULT,0,25,1)
            rgb = p.stdout.read(320*180*3)
            self.assertEqual(rgb[:960*8],bytes(960*8))
            self.assertGreater(min(rgb[960*12:960*13]),240)
            bad = Path(name)/"broken.mp4"
            bad.write_bytes(b"not an mp4")
            p = e.decoder(self.s,bad,e.DEFAULT,0,25,1)
            self.assertFalse(p.stdout.read())
            self.assertRegex(str(e.decode_error(p)),r"FFmpeg decode failed .*moov|Invalid data")

    def test_local_bake_isolation(self):
        for module in ("app","engine","receiver","live","compare"):
            tree = ast.parse(Path(__file__).with_name(module+".py").read_text())
            for node in ast.walk(tree):
                if isinstance(node,ast.ImportFrom):
                    names = [node.module]
                elif isinstance(node,ast.Import):
                    names = [alias.name for alias in node.names]
                else:
                    continue
                for name in names:
                    root = name.split(".")[0]
                    self.assertIn(root,sys.stdlib_module_names | {"engine","live","receiver","compare","library"})
                    self.assertNotIn(root,{"socket","http","urllib","socketserver"})
        worker = (e.ROOT/"examples/video_sim.rs").read_text()
        self.assertEqual(worker.count("lasercube_control"),1)
        self.assertIn("use lasercube_control::video_trace::{Recipe, Trace};",worker)
        # The shared tracer works on pixels only: no show, server or device.
        tracer = (e.ROOT/"src/video_trace.rs").read_text()
        for word in ("server","AppState","std::net","dac","stage","safety"):
            self.assertNotIn("use crate::"+word,tracer)
            self.assertNotIn("crate::"+word+"::",tracer)
        with tempfile.TemporaryDirectory() as name:
            path = Path(name)/"offline.mp4"
            fixture(path,"testsrc2=duration=1:size=160x90")
            with patch("socket.socket",side_effect=AssertionError), \
                 patch.object(subprocess,"Popen",wraps=subprocess.Popen) as spawn:
                e.bake(self.s,path,e.DEFAULT,0,400000,10)
                self.assertEqual([call.args[0][0] for call in spawn.call_args_list],
                                 ["ffprobe",str(e.WORKER),"ffmpeg"])
                self.assertEqual(self.s.events.get_nowait()[0],"progress")
                self.assertEqual(self.s.events.get_nowait()[0],"progress")
                self.assertEqual(self.s.events.get_nowait()[0],"ready")

    def test_bounded_decoder_diagnostic(self):
        p = self.s.spawn([sys.executable,"-c",
            "import sys; sys.stderr.write('x'*100000+'invalid filter')"],diagnostics=True)
        self.assertIn("invalid filter",str(e.decode_error(p)))
        self.assertEqual(len(p.errors),4096)

    def test_microsecond_keyframe_boundary(self):
        with tempfile.TemporaryDirectory() as name:
            path = Path(name)/"boundary.mp4"
            fixture(path,"testsrc2=duration=5:size=160x90:rate=10",["-g","20"])
            n = 320*180*3
            linear = e.decoder(self.s,path,e.DEFAULT,0,10,42).stdout.read(42*n)
            self.assertEqual(len(linear),42*n)
            self.assertNotEqual(linear[39*n:40*n],linear[40*n:41*n])
            for start in (3999900,3999990,3999999,4000000,4000001):
                i = start//100000
                p = e.decoder(self.s,path,e.DEFAULT,start,10,2)
                self.assertEqual(p.stdout.read(2*n)==linear[i*n:(i+2)*n],True,start)

    def test_shadow_specks(self):
        for level in (1,5,12):
            c = e.Converter(self.s,e.DEFAULT)
            for side in (2,3):
                body = bytearray([level])*c.length
                for y in range(50,50+side):
                    i = (320*y+50)*3
                    body[i:i+3*side] = bytes([255])*3*side
                frame = c.frame(body)
                self.assertEqual(frame["specks"],int(side==2))
                self.assertEqual(any(p[-1] for p in frame["points"]),side==3)

    def test_uneven_downsample(self):
        row = b"".join(bytes((x%251,x%239,x%233,x%256)) for x in range(1366))
        buf = ctypes.create_string_buffer((row+bytes(8))*768)
        f = Frame(w=1366,h=768,stride=len(row)+8,kind=1,data=ctypes.addressof(buf))
        for fmt in (b"BGRA",b"BGRX"):
            f.fourcc = int.from_bytes(fmt,"little")
            expected = bytearray()
            for x in range(640):
                i = 4*(x*1366//640)
                b,g,r,a = row[i:i+4]
                expected.extend(v*a//255 if fmt==b"BGRA" else v for v in (r,g,b))
            self.assertTrue(pixels(f,640)==expected*360)

    def test_late_seek_matches_linear(self):
        with tempfile.TemporaryDirectory() as name:
            path = Path(name)/"late.mp4"
            fixture(path,"testsrc2=duration=12:size=160x90:rate=10",["-g","20"])
            n = 320*180*3
            linear = e.decoder(self.s,path,e.DEFAULT,0,10,109)
            for _ in range(107):
                self.assertEqual(len(linear.stdout.read(n)),n)
            expected = linear.stdout.read(2*n)
            late = e.decoder(self.s,path,e.DEFAULT,10750000,10,2)
            self.assertLess(late.args.index("-ss"),late.args.index("-i"))
            self.assertNotIn("reset_sar",late.args[late.args.index("-vf")+1])
            self.assertEqual(late.stdout.read(2*n),expected)

    def test_watchdog(self):
        conv = e.Converter(self.s,e.DEFAULT)
        self.s.deadline(.05)
        self.assertEqual(self.s.events.get(timeout=1)[0],"error")
        self.assertIsNotNone(conv.p.wait(timeout=2))
        with self.assertRaises(PermissionError):
            self.s.publish("ready",{})

    def test_decode_cancelled_before_publish(self):
        with tempfile.TemporaryDirectory() as name:
            path = Path(name)/"cancel.mp4"
            fixture(path)
            caught = []
            def job():
                try:
                    e.bake(self.s,path,e.DEFAULT,0,10_000_000,25)
                except Exception as exc:
                    caught.append(exc)
            thread = threading.Thread(target=job)
            thread.start()
            self.assertEqual(self.s.events.get(timeout=5)[0],"progress")
            self.s.close()
            thread.join(timeout=2)
            self.assertFalse(thread.is_alive())
            self.assertTrue(caught)
            while not self.s.events.empty():
                self.assertNotEqual(self.s.events.get()[0],"ready")

    def test_rotation(self):
        with tempfile.TemporaryDirectory() as name:
            path = Path(name)/"horizontal.mp4"
            rotated = Path(name)/"rotated.mp4"
            fixture(path,"testsrc2=duration=1:size=320x180:rate=25")
            subprocess.run(["ffmpeg","-v","error","-nostdin","-display_rotation:v:0","90","-i",str(path),
                            "-c","copy",str(rotated)],check=True)
            c = e.Converter(self.s,e.DEFAULT)
            p = e.decoder(self.s,rotated,e.DEFAULT,0,25,1)
            data = p.stdout.read(c.length)
            self.assertEqual(data[:90],bytes(90))
            self.assertTrue(any(data[400:560]))

    def test_oversized_and_high_depth(self):
        for width, height in ((1920,1080),(1080,1920)):
            e.dimensions(width,height)
        for width, height in ((1921,1080),(1081,1081),(0,100)):
            with self.assertRaises(ValueError):
                e.dimensions(width,height)
        with tempfile.TemporaryDirectory() as name:
            path = Path(name)/"hdr.mp4"
            fixture(path,"testsrc2=duration=1:size=320x180:rate=25",["-bsf:v","h264_metadata=transfer_characteristics=16"])
            with self.assertRaisesRegex(ValueError,"SDR"):
                e.probe(self.s,path)

    def test_100_attach_stop_cycles(self):
        for i in range(100):
            session = e.Session()
            stream = Stream(session)
            def run():
                try:
                    stream.run(e.DEFAULT,None)
                except PermissionError:
                    pass
            thread = threading.Thread(target=run)
            thread.start()
            try:
                until = time.monotonic()+2
                while not stream.processed and time.monotonic()<until:
                    time.sleep(.005)
                self.assertGreater(stream.processed,0)
                stream.fail("stop")
                self.assertIsNone(stream.output)
            finally:
                session.close()
                thread.join(timeout=2)
                session.reap()
            self.assertFalse(thread.is_alive())
            self.assertTrue(all(p.poll() is not None for p in session.children))

    def test_owned_loops(self):
        from fixtures import synthetic
        for kind in ("logo", "figure"):
            for look in ("Colour Outline", "Silhouette", "Outline"):
                c = e.Converter(self.s,dict(e.DEFAULT,look=look))
                for i in range(50):
                    frame = c.frame(synthetic(kind,i))
                    self.assertTrue(any(p[-1] for p in frame["points"]))
                    self.assertLessEqual(len(frame["points"]),500)

    def test_640(self):
        c = e.Converter(self.s,dict(e.DEFAULT,width=640))
        result = c.frame(pattern()*4)
        self.assertGreater(result["kept"],0)
        self.assertLessEqual(len(result["points"]),500)

    def test_padded_noninteger_sampling(self):
        buf = ctypes.create_string_buffer(b"".join(bytes((1,2,i,128)) for i in range(7))
                                          + bytes(12))
        f = Frame(w=7,h=1,stride=40,kind=1,data=ctypes.addressof(buf),
                  fourcc=int.from_bytes(b"BGRA","little"))
        row = pixels(f,320)[90*960:91*960]
        self.assertEqual(row[::3],bytes((x*7//320)*128//255 for x in range(320)))

    def test_receiver_formats(self):
        buf = ctypes.create_string_buffer(b"\x00\x00\xff\x80"*4)
        f = Frame(w=2,h=2,stride=8,kind=1,data=ctypes.addressof(buf))
        for fmt, expected in [(b"BGRA",128),(b"BGRX",255)]:
            f.fourcc = int.from_bytes(fmt,"little")
            self.assertEqual(pixels(f,320)[480:483],bytes([expected,0,0]))
        for w,h,stride in [(2,2,7),(3840,2160,15360),(0,0,0)]:
            f.w,f.h,f.stride = w,h,stride
            with self.assertRaises(ValueError):
                pixels(f,320)


if __name__ == "__main__":
    unittest.main()
