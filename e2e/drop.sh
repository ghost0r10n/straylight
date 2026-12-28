#!/usr/bin/env bash
# A download over real Tor while the connection goes away for a while.
# Usage: e2e/drop.sh NEW_FOLDER STRAY SECONDS_WITHOUT_NETWORK. Needs pasta and tcpdump (nix-shell).
set -u; R=$(realpath -m "$1"); STRAY=$2; OFF=$3; HERE=$(cd "$(dirname "$0")" && pwd); mkdir -m 700 "$R" || exit 1
send() { echo "$2" > "$R/$1/cmd/.$3"; mv "$R/$1/cmd/.$3" "$R/$1/cmd/$3.sh"; }
await() { for _ in $(seq $(($3 * 10))); do grep -qs -- "$2" "$1" && return 0; sleep 0.1; done; echo "TIMEOUT: $2"; exit 1; }
trap 'touch "$R/pc/stop" "$R/b/stop"; sleep 1' EXIT
for d in pc b; do mkdir -p -m 700 "$R/$d" "$R/$d/cmd"
  setsid pasta --config-net -t none -u none -T none -U none --no-map-gw -- bash "$HERE/device.sh" "$R/$d" >/dev/null 2>"$R/$d/err" </dev/null & done
for d in pc b; do for _ in $(seq 100); do [ -e "$R/$d/ready" ] && break; sleep 0.1; done; done
"$STRAY" --folder "$R/pc/net" create home --name pc > /dev/null </dev/null
export L='STRAYLIGHT_LOG=off,straylight=debug'
send pc "$L exec '$STRAY' --folder '$R/pc/net' start" start
send pc "mkdir '$R/pc/www'; cd '$R/pc/www'; head -c 8000000 /dev/urandom > file; exec python3 -m http.server 8080 --bind 127.0.0.1" web
await "$R/pc/cmd/start.out" ^Connected 150; mkfifo "$R/f"
"$STRAY" --folder "$R/pc/net" invite < "$R/f" > "$R/inv" 2>&1 & exec 5> "$R/f"; await "$R/inv" "Invite code" 30
send b "printf '%s\\ny\\n' '$(sed -n 's/.*Invite code: //p' "$R/inv")' | '$STRAY' --folder '$R/b/net' join --name b" join
await "$R/inv" "Check number" 240; echo y >&5; await "$R/b/cmd/join.out" ^Done 60; sleep 1
send b "$L exec '$STRAY' --folder '$R/b/net' start" start; await "$R/b/cmd/start.out" ^Connected 150
"$STRAY" --folder "$R/pc/net" expose 8080 > /dev/null; "$STRAY" --folder "$R/b/net" connect pc:8080 > /dev/null
send b "curl -s -m 300 -o '$R/b/file' -w '%{http_code} %{size_download} bytes in %{time_total}s' http://127.0.0.1:8080/file; echo \" curl \$?\"" get
size() { stat -c %s "$R/b/file" 2>/dev/null || echo 0; }
for _ in $(seq 1200); do [ "$(size)" -gt 1500000 ] && break; sleep 0.1; done
send b "block" block; T=$(date +%s); A=$(size); sleep "$OFF"; Z=$(size); send b "unblock" unblock
for _ in $(seq 2400); do [ -e "$R/b/cmd/get.done" ] && break; sleep 0.1; done
echo "network off for ${OFF}s at $A bytes (then $Z): $(cat "$R/b/cmd/get.out"), $(cmp -s "$R/b/file" "$R/pc/www/file" && echo FILE INTACT || echo "FILE BROKEN at $(size) of 8000000")"
sed 's/\x1b\[[0-9;]*m//g' "$R/b/cmd/start.out" | grep -E "resumed after|link dead" | cut -c12-120
python3 -I "$HERE/analyze.py" "$R" 2>/dev/null | tail -3
