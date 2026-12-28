#!/usr/bin/env bash
# Direct connections between three isolated devices over real Tor. No administrator rights.
# Usage: e2e/direct-test.sh NEW_FOLDER      Needs pasta, tcpdump, nft (nix-shell).
# KIND: 6 or 4 (IPv6 or IPv4 cable between them), or nat (three homes, same inside address).
# NAT=change: the laptop's router changes port numbers, so everything must stay on Tor.
# KIND=nat needs a build with --features test-outside.
for c in pasta tcpdump nft ip; do command -v $c > /dev/null || { echo "missing: $c (use nix-shell in this folder)"; exit 1; }; done
ls "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/tor-dircommon-*/data/fallback_dirs.rs > /dev/null 2>&1 || { echo "missing: Arti's list of first relays, in CARGO_HOME"; exit 1; }
set -u; R=$(realpath -m "$1"); HERE=$(cd "$(dirname "$0")" && pwd); STRAY=${STRAY:?path to the stray command}; OLD=${OLD:-$STRAY}
KIND=${KIND:-6}; MS=${MS:-10}; mkdir -m 700 "$R" || exit 1; D="pc laptop old"
bin() { [ "$1" = old ] && echo "$OLD" || echo "$STRAY"; }
s() { local d=$1; shift; "$(bin "$d")" --folder "$R/$d/net" "$@"; }
ok() { echo "  OK    $*"; }; no() { echo "  BAD   $*"; touch "$R/bad"; }
send() { echo "$3" > "$R/$1/cmd/.$2"; mv "$R/$1/cmd/.$2" "$R/$1/cmd/$2.sh"; }
result() { for _ in $(seq $(($3 * 10))); do [ -e "$R/$1/cmd/$2.done" ] && return "$(cat "$R/$1/cmd/$2.done")"; sleep 0.1; done; return 99; }
await() { for _ in $(seq $(($3 * 10))); do grep -qs -- "$2" "$1" && return 0; sleep 0.1; done; return 1; }
sweep() { # everything still living in the networks made here, and only there
  local p n ours=" "; for p in $(cat "$R"/*/pid "$R"/*/router 2>/dev/null); do n=$(readlink "/proc/$p/ns/net") && [ "$n" != "$(readlink /proc/self/ns/net)" ] && ours="$ours$n "; done
  for p in /proc/[0-9]*; do n=$(readlink "$p/ns/net" 2>/dev/null) && [[ "$ours" == *" $n "* ]] && kill "${p#/proc/}"; done; kill "$(cat "$R/pid")"; } 2>/dev/null
trap 'for d in $D; do touch "$R/$d/stop"; done; sleep 1; sweep' EXIT
NAT=${NAT:-keep}; case $KIND in nat) A=203.0.113.; P=24;; 6) A=fd00:77::; P=64;; 4) A=10.77.0.; P=24;; esac
n=1; for d in $D; do n=$((n + 1)); mkdir -p -m 700 "$R/$d/cmd"; echo "$A$n" > "$R/$d/address"; [ $KIND = nat ] && echo 192.168.1.5 > "$R/$d/inside" || echo "$A$n" > "$R/$d/inside"; done

# three networks joined by a switch
cat > "$R/world.sh" <<'W'
R=$1; KIND=$2; MS=$3; P=$4; shift 4
ip link add name switch type bridge; ip link set switch up
for d in "$@"; do
  unshare -n sleep infinity & echo $! > "$R/$d/pid"; until [ "$(readlink /proc/$!/ns/net)" != "$(readlink /proc/self/ns/net)" ]; do sleep 0.02; done
  HOME1=$!; W=$HOME1
  if [ $KIND = nat ]; then # one more box in between: the router
    unshare -n sleep infinity & W=$!; echo $W > "$R/$d/router"; until [ "$(readlink /proc/$W/ns/net)" != "$(readlink /proc/self/ns/net)" ]; do sleep 0.02; done
    ip link add name home netns $W type veth peer name wire netns $HOME1; fi
  ip link add name "to-$d" type veth peer name wire netns $W; ip link set "to-$d" master switch up
done; touch "$R/made"; wait
W
setsid unshare -Urnm --kill-child bash "$R/world.sh" "$R" $KIND $MS $P $D > "$R/world.log" 2>&1 & echo $! > "$R/pid"
for _ in $(seq 50); do [ -e "$R/made" ] && break; sleep 0.1; done
for d in $D; do pid=$(cat "$R/$d/pid"); a=$(cat "$R/$d/address")
  if [ $KIND = nat ]; then CHANGE=; [ $NAT = change ] && [ $d = laptop ] && CHANGE=random
    cat > "$R/$d/router.sh" <<S
ip link set lo up; ip link set home up; ip link set wire up; ip addr add $a/24 dev wire; ip addr add 192.168.9.1/32 dev home; ip route add 192.168.1.5 dev home src 192.168.9.1
tc qdisc add dev wire root netem delay ${MS}ms limit 20000; echo 1 > /proc/sys/net/ipv4/ip_forward
nft -f - <<N
table ip router {
  chain in { type filter hook input priority 0; policy drop; }
  chain across {
    type filter hook forward priority 0; policy drop;
    iif home accept
    ct state established,related accept
  }
  chain out {
    type nat hook postrouting priority 100;
    oif wire masquerade $CHANGE
  }
}
N
exec tcpdump -i wire -nn -s 128 -U -w "$R/$d/wire.pcap"
S
    setsid nsenter -U -n --preserve-credentials -t "$(cat "$R/$d/router")" bash "$R/$d/router.sh" > "$R/$d/router.log" 2>&1 < /dev/null &
  fi
  # same address as the second cable, so that a device finds it by itself
  if [ $KIND = 6 ]; then W="-4 -a 10.88.0.2 -n 24 -g 10.88.0.1"; elif [ $KIND = nat ]; then W="-4 -a 192.168.1.5 -n 24 -g 192.168.1.1"; else W="-4 -a $a -n 24 -g 10.77.0.1"; fi
  pasta --config-net --foreground -I eth9 -t none -u none -T none -U none --no-map-gw $W --netns "/proc/$pid/ns/net" --userns "/proc/$pid/ns/user" 2> "$R/$d/pasta.log" &
  for _ in $(seq 50); do nsenter -U -n --preserve-credentials -t "$pid" ip route show default | grep -q eth9 && break; sleep 0.1; done
  cat > "$R/$d/setup.sh" <<S
ip link set lo up; ip link set wire up; while ip -6 addr show tentative | grep -q inet6; do sleep 0.1; done
[ $KIND = 6 ] && { ip -6 addr add $a/128 dev wire nodad; ip -6 route add default dev eth9 src $a; }
[ $KIND = nat ] && { ip route add 192.168.9.1 dev wire src 192.168.1.5; ip route add ${A}0/24 via 192.168.9.1 dev wire onlink src 192.168.1.5; exec bash "$HERE/device.sh" "$R/$d"; }
tc qdisc add dev wire root netem delay ${MS}ms limit 20000
F="-$KIND"; for o in $D; do x=\$(cat "$R/\$o/address"); [ \$x = $a ] || ip \$F route add \$x dev wire src $a; done
nft -f - <<N
table inet wall {
  chain in {
    type filter hook input priority 0; policy drop;
    iif lo accept
    ct state established,related accept
    icmpv6 type { nd-neighbor-solicit, nd-neighbor-advert, nd-router-advert } accept
  }
}
N
tcpdump -i wire -nn -s 128 -U -w "$R/$d/wire.pcap" 2>/dev/null &
exec bash "$HERE/device.sh" "$R/$d"
S
  setsid nsenter -U -n --preserve-credentials -t "$pid" bash "$R/$d/setup.sh" > "$R/$d/log" 2>&1 < /dev/null &
done
for d in $D; do for _ in $(seq 100); do [ -e "$R/$d/ready" ] && break; sleep 0.1; done; [ -e "$R/$d/ready" ] || { no "$d is not ready"; cat "$R/$d/log" "$R/$d/pasta.log"; exit 1; }; done
start() { rm -f "$R/$1/cmd/start.out"; local O=; [ $KIND = nat ] && O="STRAYLIGHT_TEST_OUTSIDE='$R/$1/address'"
  send "$1" start "$O RUST_BACKTRACE=0 STRAYLIGHT_LOG=${LOG:-debug} exec '$(bin "$1")' --folder '$R/$1/net' start $2"; await "$R/$1/cmd/start.out" "^Connected" 150 || no "$1: Tor does not start"; }
stop() { send "$1" kill "pkill -f -- '--folder $R/$1/net start'"; for _ in $(seq 100); do [ -e "$R/$1/cmd/start.done" ] && break; sleep 0.1; done; rm -f "$R/$1/cmd/start.done"; }
pair() { local w=and; [ $KIND = nat ] && w=or; echo "host $(cat "$R/pc/address") $w host $(cat "$R/laptop/address")"; }
out() { echo $(($(wire $1 "udp or tcp") + $(tcpdump -nn -r "$R/$1/net.pcap" "$(pair)" 2>/dev/null | wc -l))); } # outside Tor
wire() { tcpdump -nn -r "$R/$1/wire.pcap" "($2) and not port 7777" 2>/dev/null | wc -l; }
get() { send "$1" "$2" "curl -sfN -m $4 -o '$R/$1/$2' -w '%{time_total} s, %{speed_download} bytes/s' http://127.0.0.1:8080/$3"; }
state() { s "$1" list | grep -E "^  $2 "; }

# counter-check: the firewall must stop a packet nobody asked for, and let in an answer
send laptop wall "timeout 5 python3 -Ic 'import socket as s;u=s.socket(s.AF_INET$([ $KIND = 6 ] && echo 6),s.SOCK_DGRAM);u.bind((\"$(cat "$R/laptop/inside")\",7777));u.settimeout(3);print(u.recv(9))'"
sleep 1; send pc wall "python3 -Ic 'import socket as s;u=s.socket(s.AF_INET$([ $KIND = 6 ] && echo 6),s.SOCK_DGRAM);u.bind((\"$(cat "$R/pc/inside")\",7778));u.sendto(b\"x\",(\"$(cat "$R/laptop/address")\",7777))'"
result laptop wall 8; grep -q TimeoutError "$R/laptop/cmd/wall.out" && [ "$(tcpdump -nn -r "$R/laptop/wire.pcap" "udp port 7777" 2>/dev/null | wc -l)" = 1 ] && ok "firewall: the packet arrives at the door and is dropped" || { no "firewall not working"; cat "$R"/*/cmd/wall.out "$R"/*/log; exit 1; }
if [ -n "${TRY:-}" ]; then for d in $D; do send $d try "$TRY"; result $d try 10; cat "$R/$d/cmd/try.out"; done; exit; fi

echo "1. a network of three, nobody asked for a direct connection"
s pc create home --name pc > "$R/pc/create.txt" || no create; start pc ""
send pc web "mkdir -p '$R/pc/www'; cd '$R/pc/www'; echo hi > index.html; head -c 5000000 /dev/urandom > five; head -c 300000000 /dev/urandom > big; exec python3 -m http.server 8080 --bind 127.0.0.1"
for d in laptop old; do
  mkfifo "$R/$d/answer"; s pc invite < "$R/$d/answer" > "$R/$d/invite.txt" 2>&1 & I=$!; exec {W}> "$R/$d/answer"
  await "$R/$d/invite.txt" "Invite code" 20; C=$(sed -n 's/.*Invite code: //p' "$R/$d/invite.txt")
  send $d join "printf '%s\\ny\\n' '$C' | '$(bin $d)' --folder '$R/$d/net' join --name $d"; await "$R/$d/invite.txt" "Check number" 240; echo y >&$W; wait $I
  result $d join 60 && ok "$d is in" || no "$d: join"
done
start laptop "" & start old "" & wait %?laptop %?old 2>/dev/null; sleep 1
s pc expose 8080 > /dev/null; for d in laptop old; do s $d connect pc:8080 > /dev/null || no connect; done
get laptop tor five 150; result laptop tor 160 && ok "5 MB over Tor: $(cat "$R/laptop/cmd/tor.out")" || no "over Tor"
sleep 3; state laptop pc; N=0; for d in $D; do N=$((N + $(out $d))); done
[ $N = 0 ] && ok "nobody sent a packet outside Tor" || no "$N packets outside Tor"

echo "2. only pc allows it (laptop and old do not)"
stop pc; start pc "--direct laptop,old"; get laptop one five 200; get old two five 200
result laptop one 210 || no "laptop: file"; result old two 210 || no "old: file"
sleep 5; N=0; for d in $D; do N=$((N + $(out $d))); done
[ $N = 0 ] && ok "still nobody: one side is not enough" || no "$N packets outside Tor"

echo "3. both allow it"
stop laptop; start laptop "--direct pc"
if [ $NAT = change ]; then
  get laptop small five 200; sleep 45; result laptop small 160 && cmp -s "$R/laptop/small" "$R/pc/www/five" && ok "file intact, over Tor" || no "file"
  state laptop pc | grep -q DIRECT && no "direct? the router should have prevented it" || ok "a router that changes the ports: stays on Tor"
  [ "$(out laptop)" -gt 3 ] && ok "they did try ($(out laptop) packets)" || no "they did not even try"
  [ -e "$R/bad" ] && { echo "SOMETHING IS WRONG"; exit 1; }; echo "ALL GOOD"; exit
fi
get laptop big big 200; T=$(date +%s)
for _ in $(seq 300); do state laptop pc | grep -q DIRECT && break; sleep 0.1; done; state laptop pc | grep -q DIRECT && ok "direct after $(($(date +%s) - T)) s, through two closed firewalls" || no "never direct"
result laptop big 210 && cmp -s "$R/laptop/big" "$R/pc/www/big" && ok "300 MB file, started over Tor, intact: $(cat "$R/laptop/cmd/big.out")" || no "big file"
get laptop fast big 200; result laptop fast 210 && ok "again, all direct: $(cat "$R/laptop/cmd/fast.out")" || no "second file"
send laptop delay "for i in 1 2 3 4 5; do curl -sf -m 30 -o /dev/null -w '%{time_total}\n' http://127.0.0.1:8080/; done"; result laptop delay 60; ok "page, seconds: $(sort -n "$R/laptop/cmd/delay.out" | tr '\n' ' ')"
[ "$(out old)" = 0 ] && ok "old: still nothing outside Tor" || no "old"
s laptop list | sed 's/^/        /'

echo "4. the cable is cut during a download"
send laptop slow "curl -sfN -m 200 --limit-rate 4M -o '$R/laptop/slow' -w '%{time_total} s' http://127.0.0.1:8080/five"; get laptop cut big 60; sleep 2
send laptop unplug "ip link set wire down"; T=$(date +%s); sleep 1; got() { stat -c %s "$R/laptop/cut"; }; B=$(got)
for _ in $(seq 400); do [ "$(got)" -gt $((B + 200000)) ] && break; sleep 0.1; done
[ "$(got)" -gt $((B + 200000)) ] && [ "$(got)" -lt 300000000 ] && ok "it goes on over Tor after $(($(date +%s) - T)) s" || no "stuck at $(got) bytes, $B at the cut"
state laptop pc | grep -q "over Tor" && ok "the list says so" || no "$(state laptop pc)"
cmp -s -n "$(($(got) - 100000))" "$R/laptop/cut" "$R/pc/www/big" && ok "not a wrong byte" || no "wrong bytes"
X="ip link set wire up"; [ $KIND = 6 ] && X="$X; ip -6 addr add $(cat "$R/laptop/address")/128 dev wire nodad"; [ $KIND = nat ] && X="$X; ip route replace 192.168.9.1 dev wire src 192.168.1.5; ip route replace ${A}0/24 via 192.168.9.1 dev wire onlink src 192.168.1.5" || for o in pc old; do X="$X; ip -$KIND route replace $(cat "$R/$o/address") dev wire src $(cat "$R/laptop/address")"; done
send laptop plug "$X"; T=$(date +%s); for _ in $(seq 1300); do state laptop pc | grep -q DIRECT && break; [ $((RANDOM % 40)) = 0 ] && send laptop poke "curl -sf -m 20 -o /dev/null http://127.0.0.1:8080/"; sleep 0.1; done
state laptop pc | grep -q DIRECT && ok "cable back: direct again after $(($(date +%s) - T)) s" || no "not direct again"

echo "5. removal"
send laptop last "curl -sN -m 60 -o '$R/laptop/last' --limit-rate 3M http://127.0.0.1:8080/big"; sleep 3; echo | s pc remove laptop > /dev/null || no remove
sleep 1; B=$(stat -c %s "$R/laptop/last"); K=$(wire pc "udp"); sleep 4; [ "$(stat -c %s "$R/laptop/last")" -le $((B + 9000000)) ] && [ $(($(wire pc udp) - K)) -lt 5 ] && ok "removed: the direct connection closes at once" || no "still talking"

echo "6. traces"
cat "$R"/*/net/tor/cache/dir_blobs/con* "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/tor-dircommon-*/data/fallback_dirs.rs > "$R/relays" 2>/dev/null
# expected: while the cable was out, the direct packets left from here
for d in $D; do tcpdump -nn -r "$R/$d/net.pcap" -w "$R/$d/rest.pcap" "not ($(pair))" 2>/dev/null; done
python3 -I "$HERE/analyze.py" "$R/relays" "10.88.0.2,192.168.1.5,$(cat "$R"/*/address | paste -sd,)" "$R"/*/rest.pcap | sed 's/^/        /'; [ "${PIPESTATUS[0]}" = 0 ] && ok "on the way out: only Tor relays" || no "non-Tor destinations"
W=$(tcpdump -nn -r "$R/pc/wire.pcap" "(udp or tcp) and not port 7777" 2>/dev/null | grep -vcE " (${A//./\\.}2\.[0-9]+ > ${A//./\\.}3|${A//./\\.}3\.[0-9]+ > ${A//./\\.}2)\.[0-9]+: UDP"); [ "$W" = 0 ] && ok "on the second cable: only pc and laptop, UDP" || no "$W strange packets"
grep -rlF -e "$(cat "$R/pc/inside")" -e "$(cat "$R/pc/address")" -e "$(cat "$R/laptop/address")" "$R"/{pc,laptop}/net "$R"/{pc,laptop}/cmd/start.out | grep . && no "an IP address was written there" || ok "no IP address in files or in the most detailed log"
echo; [ -e "$R/bad" ] && { echo "SOMETHING IS WRONG"; exit 1; }; echo "ALL GOOD"
