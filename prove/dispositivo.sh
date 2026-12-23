#!/usr/bin/env bash
# Gira DENTRO un ambiente di rete isolato: registra il traffico ed esegue i comandi
# che trova in $D/cmd/NOME.sh, scrivendo l'esito in NOME.out e poi NOME.fine
D=$1; IF=$(ip -o route show default | sed -n 's/.* dev \([^ ]*\).*/\1/p' | head -1)
tcpdump -i "$IF" -nn -s 128 -U -w "$D/rete.pcap" 2>"$D/tcpdump.log" &
blocca() { # Tor irraggiungibile, ma ogni tentativo resta visibile
  ip route show default > "$D/rotte"; ip link add bad type dummy; ip addr add 10.99.0.2/24 dev bad; ip link set bad up
  tcpdump -i bad -nn -s 128 -U -w "$D/bloccato.pcap" 2>/dev/null & sleep 0.5
  while ip route del default 2>/dev/null; do :; done; while ip -6 route del default 2>/dev/null; do :; done
  ip route add default dev bad; ip -6 route add default dev bad; }
sblocca() { ip route del default; ip -6 route del default; head -1 "$D/rotte" | while read -r r; do ip route add $r; done; ip link del bad; }
export -f blocca sblocca; export D IF; touch "$D/pronto"
while [ ! -e "$D/basta" ]; do
  for c in "$D"/cmd/*.sh; do [ -e "$c" ] || continue; n=${c%.sh}; mv "$c" "$n.run"
    ( bash "$n.run" > "$n.out" 2>&1; echo $? > "$n.fine" ) & done; sleep 0.05
done
kill $(jobs -p) 2>/dev/null; pkill -P $$ ; wait
