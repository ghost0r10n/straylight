#!/usr/bin/env bash
# Runs INSIDE an isolated network namespace: records the traffic and runs the commands
# it finds in $D/cmd/NAME.sh, writing the output to NAME.out and then the status to NAME.done
D=$1; IF=$(ip -o route show default | sed -n 's/.* dev \([^ ]*\).*/\1/p' | head -1)
tcpdump -i "$IF" -nn -s 128 -U -w "$D/net.pcap" 2>"$D/tcpdump.log" &
block() { # Tor becomes unreachable, but every attempt stays visible
  ip route show default > "$D/routes"; ip link add bad type dummy; ip addr add 10.99.0.2/24 dev bad; ip link set bad up
  tcpdump -i bad -nn -s 128 -U -w "$D/blocked.pcap" 2>/dev/null & sleep 0.5
  while ip route del default 2>/dev/null; do :; done; while ip -6 route del default 2>/dev/null; do :; done
  ip route add default dev bad; ip -6 route add default dev bad; }
unblock() { ip route del default; ip -6 route del default; head -1 "$D/routes" | while read -r r; do ip route add $r; done; ip link del bad; }
export -f block unblock; export D IF; touch "$D/ready"
while [ ! -e "$D/stop" ]; do
  for c in "$D"/cmd/*.sh; do [ -e "$c" ] || continue; n=${c%.sh}; mv "$c" "$n.run"
    ( bash "$n.run" > "$n.out" 2>&1; echo $? > "$n.done" ) & done; sleep 0.05
done
kill $(jobs -p) 2>/dev/null; pkill -P $$ ; wait
