"""Run with an owned 10 s SDR fixture. Reports worker round trip, not sender latency."""
import argparse
import time
import statistics
import resource
from engine import Session, DEFAULT, Converter, bake, decoder, probe


def rss():
    return resource.getrusage(resource.RUSAGE_SELF).ru_maxrss


def run(path, repeats, seconds):
    for i in range(repeats):
        s = Session()
        try:
            bake(s, path, DEFAULT, 0, 10000000, 25)
            while not s.events.empty():
                event = s.events.get()
            assert event[0] == "ready" and len(event[1]["frames"]) == 250
        finally:
            s.reap()
    print("bakes", repeats, flush=True)
    s = Session()
    try:
        probe(s, path)
        worker = Converter(s, DEFAULT)
        p = decoder(s, path, DEFAULT, 0, 25, 250)
        fixture = [p.stdout.read(worker.length) for _ in range(250)]
        elapsed = []
        misses = 0
        memory = []
        start = time.monotonic()
        for i in range(seconds*25):
            if i % 1500 == 0:
                memory.append(rss())
                print(i, memory[-1], flush=True)
            deadline = start+i/25
            time.sleep(max(0, deadline-time.monotonic()))
            before = time.monotonic()
            frame = worker.frame(fixture[i%250])
            assert len(frame["points"]) <= 500
            now = time.monotonic()
            elapsed.append((now-before)*1000)
            misses += now > deadline+.040
        time.sleep(max(0,start+seconds-time.monotonic()))
        print(len(elapsed), time.monotonic()-start, "p50 p95 max ms",
              statistics.median(elapsed),statistics.quantiles(elapsed,n=100)[94],
              max(elapsed),"late",misses,"host peak RSS (OS units)",memory)
    finally:
        s.reap()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("file")
    parser.add_argument("--bakes", type=int, default=100)
    parser.add_argument("--seconds", type=int, default=1800)
    args = parser.parse_args()
    run(args.file,args.bakes,args.seconds)
