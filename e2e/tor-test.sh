#!/usr/bin/env bash
# Three isolated devices on one computer, over real Tor. Usage: e2e/tor-test.sh NEW_FOLDER
# Needs pasta and tcpdump (nix-shell). No administrator rights.
for c in pasta tcpdump; do command -v $c > /dev/null || { echo "missing: $c (use nix-shell in this folder)"; exit 1; }; done
ls "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/tor-dircommon-*/data/fallback_dirs.rs > /dev/null 2>&1 || { echo "missing: Arti's list of first relays, in CARGO_HOME"; exit 1; }
set -u; R=$(realpath -m "$1"); HERE=$(cd "$(dirname "$0")" && pwd); STRAY=${STRAY:?path to the stray command};
mkdir -m 700 "$R" || exit 1
s() { local d=$1; shift; "$STRAY" --folder "$R/$d/net" "$@"; }
t() { date +%s.%N; }; since() { python3 -Ic "print(f'{$(t)-$1:.1f}s')"; }
ok() { echo "  OK    $*"; }; no() { echo "  BAD   $*"; touch "$R/bad"; }
send() { echo "$3" > "$R/$1/cmd/.$2"; mv "$R/$1/cmd/.$2" "$R/$1/cmd/$2.sh"; }          # device name command
result() { for _ in $(seq $(($3 * 10))); do [ -e "$R/$1/cmd/$2.done" ] && return "$(cat "$R/$1/cmd/$2.done")"; sleep 0.1; done; return 99; }
await() { for _ in $(seq $(($3 * 10))); do grep -qs -- "$2" "$1" && return 0; sleep 0.1; done; return 1; }
trap 'for d in pc laptop old; do touch "$R/$d/stop"; done; sleep 1' EXIT
for d in pc laptop old; do mkdir -p -m 700 "$R/$d" "$R/$d/cmd"
  setsid pasta --config-net -t none -u none -T none -U none --no-map-gw -- bash "$HERE/device.sh" "$R/$d" >/dev/null 2>"$R/$d/err" </dev/null & done
for d in pc laptop old; do for _ in $(seq 100); do [ -e "$R/$d/ready" ] && break; sleep 0.1; done; done

echo "1. creation"; T=$(t)
s pc create home --name pc > "$R/pc/create.txt" && ok "network created" || no "create"
PW='a yellow test horse'; printf '%s\n%s\n' "$PW" "$PW" | s pc password > /dev/null && grep -q '"salt"' "$R/pc/net/keys.json" && ok "owner key locked by a password" || no "password"
send pc start "exec '$STRAY' --folder '$R/pc/net' start"
send pc web "mkdir -p '$R/pc/www'; cd '$R/pc/www'; echo 'photos from home' > index.html; head -c 5000000 /dev/urandom > file; head -c 100000000 /dev/zero > huge; head -c 10000000 /dev/urandom > ten; exec python3 -m http.server 8080 --bind 127.0.0.1"
await "$R/pc/cmd/start.out" "^Connected" 150 && ok "connected to Tor in $(since $T)" || no "Tor does not start"

echo "2. two invites at once"
invite() { local d=$1 T; T=$(t); mkfifo "$R/$d/answer"
  s pc invite < "$R/$d/answer" > "$R/$d/invite.txt" 2>&1 & local P=$!; exec {W}> "$R/$d/answer"; echo "$PW" >&$W
  await "$R/$d/invite.txt" "Invite code" 20; local C; C=$(sed -n 's/.*Invite code: //p' "$R/$d/invite.txt")
  send "$d" join "printf '%s\\ny\\n' '$C' | '$STRAY' --folder '$R/$d/net' join --name $d"
  await "$R/$d/cmd/join.out" "Check number" 240; await "$R/$d/invite.txt" "Check number" 20
  local A B; A=$(sed -n 's/.*Check number: //p' "$R/$d/cmd/join.out" | tail -1); B=$(sed -n 's/.*Check number: //p' "$R/$d/invite.txt" | tail -1)
  [ -n "$A" ] && [ "$A" = "$B" ] && ok "$d: same number on both screens" && echo y >&$W || { no "$d: numbers '$A' and '$B'"; echo n >&$W; }
  wait $P; result "$d" join 60 && ok "$d: joined in $(since $T)" || no "$d: $(tail -n 2 "$R/$d/cmd/join.out")"
  send "$d" start "STRAYLIGHT_LOG=off,straylight=info exec '$STRAY' --folder '$R/$d/net' start"
  await "$R/$d/cmd/start.out" "^Connected" 150 || no "$d: Tor does not start"; }
invite laptop & P1=$!; invite old & P2=$!; wait $P1; wait $P2

echo "3. services"
s pc expose 8080 > /dev/null && ok "port exposed" || no "expose"; T=$(t)
s pc expose 8081 --to laptop > /dev/null && ok "port exposed to laptop only" || no "expose --to"
send pc web2 "cd '$R/pc/www'; exec python3 -m http.server 8081 --bind 127.0.0.1"
for d in laptop old; do s $d connect pc:8080 > "$R/$d/connect.txt" && ok "$d: connect" || no "$d: connect"
  send $d web "for i in $(seq -s " " 40); do curl -sf -m 90 http://127.0.0.1:8080/ && exit 0; sleep 2; done; exit 1"; done
for d in laptop old; do result $d web 200; grep -q "photos from home" "$R/$d/cmd/web.out" && ok "$d: sees pc's site after $(since $T)" || no "$d: site not reached"; done
send laptop file "curl -sf -m 120 -o '$R/laptop/file' -w '%{time_total}s, %{speed_download} bytes/s' http://127.0.0.1:8080/file"
result laptop file 130 && cmp -s "$R/laptop/file" "$R/pc/www/file" && ok "5 MB file intact: $(cat "$R/laptop/cmd/file.out")" || no "file"
send laptop delay "for i in 1 2 3 4 5 6 7 8 9 10; do curl -sf -m 30 -o /dev/null -w '%{time_total}\n' http://127.0.0.1:8080/ || exit 1; done"
result laptop delay 200 && ok "10 page loads (seconds, fastest first): $(sort -n "$R/laptop/cmd/delay.out" | tr '\n' ' ')" || no "delay"
for d in laptop old; do s $d connect pc:8081 > /dev/null; send $d only "curl -sf -m 60 http://127.0.0.1:8081/"; done
result laptop only 70 && ok "restricted port: laptop gets in" || no "restricted port: laptop is kept out"
result old only 70; C=$? # 52 and 56: connection closed without an answer; 28 would only mean slow
{ [ $C = 52 ] || [ $C = 56 ]; } && [ ! -s "$R/old/cmd/only.out" ] && ok "restricted port: old is kept out" || no "restricted port: old ($C)"
s laptop list | sed 's/^/        /'

echo "4. removal during a download"
send old download "curl -sN -m 240 -o '$R/old/huge' http://127.0.0.1:8080/huge"
sleep 6; [ -e "$R/old/cmd/download.done" ] && no "the download had already ended: test not valid"
echo wrong | s pc remove old > /dev/null 2>&1 && no "removed with the wrong password" || ok "wrong password: nothing removed"
cp "$R/pc/net/addresses.json" "$R/addresses-before.json"
send laptop long "curl -sf -m 150 -o '$R/laptop/long' http://127.0.0.1:8080/ten"; sleep 2
T=$(t); echo "$PW" | s pc remove old > /dev/null || no "remove"
got() { stat -c %s "$R/old/huge"; }; B0=$(got); sleep 5; B1=$(got); sleep 6; B2=$(got) # what was on its way may still land
[ "$B1" = "$B2" ] && [ "$B2" -lt 100000000 ] && ok "download stopped: $((B1 - B0)) bytes in the first 5 s after removal, then none" || no "still downloading: $B0 $B1 $B2"
send old retry "for i in 1 2 3 4 5; do curl -s -m 15 http://127.0.0.1:8080/ && exit 0; sleep 2; done; exit 1"
s pc list | grep -qw old && no "still on the list" || ok "no longer on the list"
C=$(sed -n 's/.*Invite code: //p' "$R/laptop/invite.txt")
send old code "printf '%s\\ny\\n' '$C' | timeout 45 '$STRAY' --folder '$R/old/other' join --name intruder"
moved() { python3 -Ic '
import json,sys
b=lambda p:{k:json.loads(v["body"])["onion"] for k,v in json.load(open(p)).items()}
old,pc,lap=map(b,sys.argv[1:4]); off=all(not json.load(open(p))["old"] for p in sys.argv[4:6])
sys.exit(not(len(old)==3 and len(pc)==2 and pc==lap and not set(pc.values())&set(old.values()) and off))' "$R/addresses-before.json" "$R"/{pc,laptop}/net/addresses.json "$R"/{pc,laptop}/net/address.json; }
for _ in $(seq 300); do moved && break; sleep 0.1; done; moved && ok "everyone on a new address, old ones off, after $(since $T)" || no "addresses did not change"
result laptop long 160 && cmp -s "$R/laptop/long" "$R/pc/www/ten" && ok "laptop: 10 MB download not interrupted by the move" || no "download interrupted by the address change"

echo "5. Tor blocked on laptop"
send laptop block block; result laptop block 10; sleep 1
send laptop down "curl -s -m 25 http://127.0.0.1:8080/"
result laptop down 40; [ $? != 0 ] && ok "without Tor nothing gets through" || no "it gets through anyway!"
result old retry 120; [ $? = 1 ] && ok "old: refused, 5 times out of 5" || no "old got back in"
result old download 200; C=$?; [ $C != 0 ] && [ $C != 99 ] && [ "$(got)" = "$B2" ] && ok "old's download fails, with not a byte more" || no "old's download ($C, $(got) bytes)"
result old code 60; ! grep -q Done "$R/old/cmd/code.out" && ok "used code: does not work" || no "code reused"
grep -q "restarting it" "$R/laptop/cmd/start.out" && no "the service was restarted for a short cut" || ok "a short cut does not restart the service"
send laptop unblock unblock; result laptop unblock 10; T=$(t)
send laptop up "for i in \$(seq 40); do curl -sf -m 60 http://127.0.0.1:8080/ && exit 0; sleep 2; done; exit 1"
result laptop up 240 && ok "Tor is back: reconnected after $(since $T)" || no "did not reconnect"

echo "6. leaks"
cat "$R"/*/net/tor/cache/dir_blobs/con* "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/tor-dircommon-*/data/fallback_dirs.rs > "$R/relays" 2>/dev/null
MINE=$(ip -o addr | awk '{split($4,a,"/");print a[1]}' | paste -sd,),10.99.0.2
python3 -I "$HERE/analyze.py" "$R/relays" "$MINE" "$R"/*/*.pcap | sed 's/^/        /'; [ "${PIPESTATUS[0]}" = 0 ] && ok "only Tor relays" || no "non-Tor destinations"
grep -hoE '[a-z2-7]{56}\.onion|([a-z2-7]{5}-){5}' "$R"/*/cmd/start.out | grep -q . && no "addresses or codes in the logs" || ok "no addresses or codes in the logs"
[ -z "$(find "$R"/*/net -maxdepth 1 -type f -perm /077)" ] && ok "files are private" || no "files readable by others"
echo; [ -e "$R/bad" ] && { echo "SOMETHING IS WRONG"; exit 1; }; echo "ALL GOOD"
