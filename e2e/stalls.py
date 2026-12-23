#!/usr/bin/env python3
"""Looks for downloads that stall. Several pairs of devices at once, over real Tor.
Usage: e2e/stalls.py NEW_FOLDER STRAY PAIRS ROUNDS [MEGABYTES]
Every round restarts the second device, so it gets a new path. During a silence it
asks for a tiny page on the same link, to tell a dead link from a stuck stream."""
import http.client, json, os, re, subprocess, sys, threading, time
from pathlib import Path

root, stray, pairs, rounds = Path(sys.argv[1]).resolve(), sys.argv[2], int(sys.argv[3]), int(sys.argv[4])
size = int(float(sys.argv[5]) * 1e6) if len(sys.argv) > 5 else 3_000_000
BASE = int(os.environ.get("BASE_PORT", 21000))
SILENCE, GIVE_UP = 8, 100
root.mkdir(mode=0o700)
(root / "www").mkdir(); (root / "www/file").write_bytes(os.urandom(size)); (root / "www/index.html").write_text("hi")
procs, out, guard = [], [], threading.Lock()
env = dict(os.environ, STRAYLIGHT_LOG=os.environ.get("STRAYLIGHT_LOG",
    "off,straylight=debug,tor_proto=debug,tor_circmgr=debug,tor_hsclient=debug,tor_hsservice=debug"))
def run(args, log):
    p = subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=open(log, "ab"), stderr=subprocess.STDOUT, env=env); procs.append(p); return p
def until(f, limit):
    end = time.time() + limit
    while time.time() < end:
        if (x := f()): return x
        time.sleep(0.2)
    raise TimeoutError
def seen(p, rx): return lambda: (m := re.search(rx, p.read_text(errors="replace"), re.M)) and m
def get(port, path, limit, sink=None):
    c = http.client.HTTPConnection("127.0.0.1", port, timeout=limit); n = 0
    try:
        c.request("GET", path); r = c.getresponse()
        while (b := r.read1(65536)):
            n += len(b)
            if sink: sink(n)
        return n
    finally: c.close()
def pair(i):
    d = root / f"{i:02}"; d.mkdir(); web, local = BASE + i, BASE + 500 + i
    run([sys.executable, "-m", "http.server", str(web), "--bind", "127.0.0.1", "--directory", str(root / "www")], d / "web.log")
    s = lambda who, *a: [stray, "--folder", str(d / who), *a]
    subprocess.run(s("a", "create", "home", "--name", "pc"), stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, check=True)
    run(s("a", "start"), d / "a.log"); until(seen(d / "a.log", "^Connected"), 150)
    inv = subprocess.Popen(s("a", "invite"), stdin=subprocess.PIPE, stdout=open(d / "inv", "wb"), stderr=subprocess.STDOUT); procs.append(inv)
    code = until(seen(d / "inv", r"^Invite code: (\S+)"), 30)[1]
    j = run(s("b", "join", code, "--name", "b"), d / "join"); until(seen(d / "inv", "Check number"), 300)
    inv.stdin.write(b"y\n"); inv.stdin.flush(); j.wait(90)
    subprocess.run(s("a", "expose", str(web)), stdout=subprocess.DEVNULL, check=True)
    for k in range(rounds):
        log = d / f"b{k}.log"; b = run(s("b", "start"), log)
        try:
            until(seen(log, "^Connected"), 150)
            subprocess.run(s("b", "connect", f"pc:{web}", "--port", str(local)), stdout=subprocess.DEVNULL, check=True)
            def ready():
                try: return get(local, "/", 60)
                except OSError: return 0
            until(ready, 200)
            rec = dict(pair=i, round=k, start=time.time(), marks=[], silences=[], probes=[]); last = [time.time(), 0]; end = threading.Event()
            def sink(n):
                now = time.time()
                if now - last[0] > 3: rec["silences"].append((round(last[0] - rec["start"], 1), round(now - last[0], 1), last[1]))
                last[:] = [now, n]
            def watch():
                while not end.wait(1):
                    if time.time() - last[0] > SILENCE:
                        t = time.time()
                        try: get(local, "/", 40); r = "answers"
                        except Exception as e: r = type(e).__name__
                        rec["probes"].append((round(t - rec["start"], 1), r, round(time.time() - t, 1), last[1]))
            w = threading.Thread(target=watch); w.start()
            try: n = get(local, "/file", GIVE_UP, sink); rec["end"] = "ok" if n == size else "cut"
            except Exception as e: rec["end"] = type(e).__name__
            end.set(); w.join(); rec.update(got=last[1], seconds=round(time.time() - rec["start"], 1), start=time.strftime("%H:%M:%S", time.gmtime(rec["start"])))
        except Exception as e: rec = dict(pair=i, round=k, end=f"not ready: {type(e).__name__}")
        with guard: out.append(rec); (root / "results.json").write_text(json.dumps(out))
        b.terminate(); b.wait()
def safe(i):
    try: pair(i)
    except Exception as e:
        with guard: out.append(dict(pair=i, end=f"setup: {type(e).__name__} {e}"))
try:
    ts = [threading.Thread(target=safe, args=(i,)) for i in range(pairs)]
    for t in ts: t.start()
    for t in ts: t.join()
finally:
    for p in procs:
        if p.poll() is None: p.terminate()
good = [r for r in out if r["end"] == "ok"]; sp = sorted(size / 1e6 / r["seconds"] for r in good)
bad = [r for r in out if r["end"] != "ok" or any(q > SILENCE for _, q, _ in r.get("silences", []))]
print(f"{len(out)} downloads, {len(good)} complete, {len(bad)} stalled or failed", f"median {sp[len(sp)//2]:.2f} MB/s" if sp else "")
for r in bad: print(json.dumps({k: v for k, v in r.items() if k != "marks"}))
