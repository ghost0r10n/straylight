#!/usr/bin/env python3
"""Ogni destinazione registrata deve essere un nodo Tor noto. Uso: analizza.py ELENCO_NODI IP_MIEI FILE.pcap..."""
import ipaddress, re, subprocess, sys

known = set()
for line in open(sys.argv[1], errors="ignore"):
    f = line.split()
    if f and f[0] == "r" and len(f) == 8: known.add((f[5], f[6]))
    elif f and f[0] == "a": h, p = f[1].rsplit(":", 1); known.add((h.strip("[]"), p))
    for h, p in re.findall(r'"\[?([0-9a-fA-F.:]+?)\]?:(\d+)"', line): known.add((h, p))
known = {(str(ipaddress.ip_address(h)), p) for h, p in known}
mine, bad, total = set(sys.argv[2].split(",")), 0, 0
print(f"nodi Tor noti: {len(known)}")
for path in sys.argv[3:]:
    out = subprocess.run(["tcpdump", "-nn", "-r", path], capture_output=True, text=True).stdout.splitlines()
    dest, other = set(), {}
    for l in out:
        m = re.search(r" IP6? (\S+) > (\S+): ", l)
        if not m or "ICMP6" in l: continue
        (s, _, _), (d, _, p) = (x.rpartition(".") if x.count(".") != 3 or ":" in x else (x, "", "-") for x in m.groups())
        if s not in mine: continue
        dest.add((d, p))
        if (d, p) not in known: other[(d, p)] = other.get((d, p), 0) + 1
    total += len(out); bad += len(other)
    print(f"{'/'.join(path.split('/')[-2:]):28} pacchetti={len(out):6} destinazioni={len(dest):3} non-Tor={len(other)} {list(other.items())[:5] if other else ''}")
print(f"TOTALE pacchetti={total} destinazioni non-Tor={bad}")
sys.exit(bad != 0 or total == 0 or len(known) < 1000)
