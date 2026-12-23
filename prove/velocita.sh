#!/usr/bin/env bash
# Confronta la velocità di due versioni di stray nello stesso momento.
# Uso: prove/velocita.sh CARTELLA_NUOVA GIRI STRAY_A STRAY_B [STRAY_A STRAY_B ...]
set -u; R=$(realpath -m "$1"); GIRI=$2; shift 2; mkdir -m 700 "$R" || exit 1
uno() { local S=$1 D=$2 P=$3 L=$4 J A2 C W; mkdir -m 700 "$D"; mkdir "$D/www"; head -c 3000000 /dev/urandom > "$D/www/file"; echo ciao > "$D/www/index.html"
  python3 -m http.server "$P" --bind 127.0.0.1 --directory "$D/www" >/dev/null 2>&1 & J=$!
  "$S" --cartella "$D/a" crea casa --nome pc >/dev/null </dev/null; "$S" --cartella "$D/a" avvia > "$D/a.log" 2>&1 & local A=$!
  for _ in $(seq 600); do grep -qs ^Collegato "$D/a.log" && break; sleep 0.2; done
  mkfifo "$D/f"; "$S" --cartella "$D/a" invita < "$D/f" > "$D/inv" 2>&1 & exec {W}> "$D/f"
  for _ in $(seq 100); do grep -qs "Codice dell" "$D/inv" && break; sleep 0.1; done; C=$(sed -n 's/^Codice dell.invito: //p' "$D/inv")
  "$S" --cartella "$D/b" entra "$C" --nome b > "$D/ent" 2>&1 & local E=$!
  for _ in $(seq 1500); do grep -qs "Numero" "$D/inv" && break; sleep 0.2; done; echo s >&$W; wait $E
  "$S" --cartella "$D/a" esponi "$P" >/dev/null
  for _ in $(seq "$GIRI"); do "$S" --cartella "$D/b" avvia > "$D/b.log" 2>&1 & A2=$!   # a ogni giro un percorso nuovo
    for _ in $(seq 600); do grep -qs ^Collegato "$D/b.log" && break; sleep 0.2; done
    "$S" --cartella "$D/b" collega "pc:$P" --porta "$L" >/dev/null
    for _ in $(seq 40); do curl -sf -m 60 -o /dev/null "http://127.0.0.1:$L/" && break; sleep 1; done
    for _ in 1 2 3 4 5; do curl -sf -m 30 -o /dev/null -w 'ritardo %{time_total}\n' "http://127.0.0.1:$L/"; done
    curl -sf -m 60 -o /dev/null -w 'file %{speed_download}\n' "http://127.0.0.1:$L/file"
    kill $A2; wait $A2 2>/dev/null; done > "$D/misure"
  kill $A $J; }
n=0; for S in "$@"; do uno "$S" "$R/$n-$(basename "$S")" $((18000 + n)) $((19000 + n)) & n=$((n + 1)); done; wait
python3 -I - "$R" <<'P'
import sys, glob, collections, statistics as st
d = collections.defaultdict(list)
for f in glob.glob(sys.argv[1] + "/*/misure"):
    for l in open(f):
        k, v = l.split(); d[f.split("/")[-2].split("-", 1)[1], k].append(float(v))
for (n, k), v in sorted(d.items()):
    v = sorted(x / 1e6 if k == "file" else x for x in v); q = lambda p: v[round(p * (len(v) - 1))]
    print(f"{n:12} {k:8} n={len(v):3}  min {v[0]:.2f}  10% {q(.1):.2f}  tipico {st.median(v):.2f}  90% {q(.9):.2f}  max {v[-1]:.2f}")
P
