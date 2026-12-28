#!/usr/bin/env bash
# An invite over real Tor: the newcomer loses its connection just after the check number.
# Usage: e2e/invite-drop.sh NEW_FOLDER STRAY SECONDS_WITHOUT_NETWORK. Needs pasta and tcpdump (nix-shell).
for c in pasta tcpdump; do command -v $c > /dev/null || { echo "missing: $c (use nix-shell in this folder)"; exit 1; }; done
set -u; R=$(realpath -m "$1"); STRAY=$2; OFF=$3; HERE=$(cd "$(dirname "$0")" && pwd); mkdir -m 700 "$R" || exit 1
send() { echo "$2" > "$R/$1/cmd/.$3"; mv "$R/$1/cmd/.$3" "$R/$1/cmd/$3.sh"; }
await() { for _ in $(seq $(($3 * 10))); do grep -qs -- "$2" "$1" && return 0; sleep 0.1; done; echo "TIMEOUT: $2"; exit 1; }
trap 'touch "$R/pc/stop" "$R/b/stop"; sleep 1' EXIT
for d in pc b; do mkdir -p -m 700 "$R/$d" "$R/$d/cmd"
  setsid pasta --config-net -t none -u none -T none -U none --no-map-gw -- bash "$HERE/device.sh" "$R/$d" >/dev/null 2>"$R/$d/err" </dev/null & done
for d in pc b; do for _ in $(seq 100); do [ -e "$R/$d/ready" ] && break; sleep 0.1; done; done
"$STRAY" --folder "$R/pc/net" create home --name pc > /dev/null </dev/null
send pc "STRAYLIGHT_LOG=off,straylight=debug exec '$STRAY' --folder '$R/pc/net' start" start
await "$R/pc/cmd/start.out" ^Connected 150; mkfifo "$R/f"
"$STRAY" --folder "$R/pc/net" invite < "$R/f" > "$R/inv" 2>&1 & I=$!; exec 5> "$R/f"; await "$R/inv" "Invite code" 30
send b "printf '%s\\ny\\n' '$(sed -n 's/.*Invite code: //p' "$R/inv")' | STRAYLIGHT_LOG=off,straylight=debug,tor_hsclient=debug '$STRAY' --folder '$R/b/net' join --name b" join
await "$R/inv" "Check number" 240; await "$R/b/cmd/join.out" "Check number" 30
send b block block; sleep 5; echo y >&5; sleep $((OFF - 5)); send b unblock unblock; T=$(date +%s)
wait $I; O=$?
for _ in $(seq 2400); do [ -e "$R/b/cmd/join.done" ] && break; sleep 0.1; done; J=$(cat "$R/b/cmd/join.done")
echo "network off for ${OFF}s: owner exit $O, newcomer exit $J, $(($(date +%s) - T))s after it came back"
grep -E "dropped|Found again|Done|Error|interrupted" "$R/b/cmd/join.out" "$R/inv" | sed "s#$R/##"
python3 -I "$HERE/analyze.py" "$R" 2>/dev/null | tail -3
[ "$O$J" = 00 ]
