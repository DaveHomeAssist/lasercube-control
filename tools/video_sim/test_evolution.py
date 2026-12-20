"""Offline LL-VD-001 reference and LL-VD-002 comparison."""
from collections import Counter
from pathlib import Path
import hashlib
import sys
import engine as e
from compare import prepare, vectors
from unittest.mock import Mock

FIGURE = "782d3e60b08140c461a7c9a4dd1895efa7b4e4d4c4fd78fab6e76edd8ecc35b5"


def measure(path):
    s = e.Session()
    try:
        assert e.fingerprint(path) == FIGURE
        prepare(s,path,0,2000000,25,e.DEFAULT,evolution=True)
        while not s.events.empty():
            event = s.events.get()
        clip = event[1]
        assert len(clip.frames)==50
        for mode in (1,2):
            frames = [pair[mode] for pair in clip.frames]
            counts = [f["kept"] for f in frames]
            print(mode, Counter(counts), "changes including seam",
                  sum(a!=b for a,b in zip(counts,counts[1:]+counts[:1])),
                  hashlib.sha256(e.encode(frames)).hexdigest())
            assert all(len(f["points"])<=500 and not f["warning"] for f in frames)
            if mode == 1:
                assert hashlib.sha256(e.encode(frames)).hexdigest() == "7eef29df3c043f36a892f8957a5a16529646dd3e8b4dba2b42015a250c05a485"
            else:
                assert counts == [2]*50
            good = total = 0
            worst = 1.
            for row in clip.frames:
                rgb = row[0]
                orange = [i for i in range(57600) if rgb[i*3]>180 and
                          rgb[i*3+1]<210 and rgb[i*3+2]<140]
                xs,ys = zip(*[(i%320,i//320) for i in orange])
                l,r,t,b=min(xs)-1,max(xs)+1,min(ys)-1,max(ys)+1
                head = [p for p in row[mode]["points"] if p[-1] and
                        l<=160+p[0]*.016<=r and t<=90-p[1]*.016<=b]
                assert len(head)>10
                if mode == 2:
                    body = [p for p in row[mode]["points"] if p[-1] and 90-p[1]*.016>b+3]
                    assert len(body)>100 and sum(p[3]>p[2] for p in body) >= .95*len(body)
                hits=sum(p[2]>p[3] for p in head)
                worst=min(worst,hits/len(head))
                good+=hits
                total+=len(head)
            print("warm head",good,total,good/total,"worst",worst)
            if mode == 2:
                assert worst >= .95
    finally:
        s.reap()


if __name__=="__main__":
    canvas = Mock()
    points = [[x,0,255 if x<2 else 0,255 if x>=2 else 0,0,int(x!=3)] for x in range(6)]
    vectors(canvas, {"points":points}, 0, 0, 200)
    calls = canvas.create_line.call_args_list
    assert [c.kwargs["fill"] for c in calls] == ["#ff0000","#00ff00","#00ff00"]
    assert calls[0].args[-2:] == calls[1].args[:2]
    assert calls[1].args[-2:] != calls[2].args[:2]
    measure(Path(sys.argv[1]))
