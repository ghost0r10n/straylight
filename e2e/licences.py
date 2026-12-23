#!/usr/bin/env python3
"""Collects the licences of everything inside the program, to ship next to it.
Usage: cargo metadata --format-version 1 --locked --filter-platform TARGET | e2e/licences.py > LICENCES.txt"""
import json, sys
from pathlib import Path

m = json.load(sys.stdin); nodes = {n["id"]: n for n in m["resolve"]["nodes"]}; packages = {p["id"]: p for p in m["packages"]}
todo, seen = [p["id"] for p in m["packages"] if p["name"] == "stray"], set()
while todo:
    if (i := todo.pop()) in seen: continue
    seen.add(i); todo += [d["pkg"] for d in nodes[i]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
missing = []
for p in sorted((packages[i] for i in seen), key=lambda p: (p["name"], p["version"])):
    print(f"{'=' * 78}\n{p['name']} {p['version']}  ({p['license'] or 'see below'})\n{p['repository'] or ''}\n")
    texts = sorted(f for f in Path(p["manifest_path"]).parent.iterdir() if f.is_file() and f.name.lower().startswith(("licen", "copying", "notice", "unlicense")))
    if not texts: missing.append(p["name"])
    for f in texts: print(f.read_text(errors="replace").strip(), "\n")
print(f"{len(seen)} packages, {len(missing)} without a licence file: {' '.join(missing)}", file=sys.stderr)
