#!/usr/bin/env bash
# Prova vera, con Tor: tre dispositivi isolati sullo stesso PC. Uso: prove/prova-tor.sh CARTELLA_NUOVA
# Servono pasta e tcpdump (nix-shell). Nessun permesso di amministratore.
set -u; R=$(realpath -m "$1"); QUI=$(cd "$(dirname "$0")" && pwd); STRAY=${STRAY:?percorso del comando stray};
mkdir -m 700 "$R" || exit 1
s() { local d=$1; shift; "$STRAY" --cartella "$R/$d/rete" "$@"; }
t() { date +%s.%N; }; passato() { python3 -Ic "print(f'{$(t)-$1:.1f}s')"; }
ok() { echo "  OK    $*"; }; no() { echo "  MALE  $*"; touch "$R/male"; }
manda() { echo "$3" > "$R/$1/cmd/.$2"; mv "$R/$1/cmd/.$2" "$R/$1/cmd/$2.sh"; }          # dispositivo nome comando
esito() { for _ in $(seq $(($3 * 10))); do [ -e "$R/$1/cmd/$2.fine" ] && return "$(cat "$R/$1/cmd/$2.fine")"; sleep 0.1; done; return 99; }
aspetta() { for _ in $(seq $(($3 * 10))); do grep -qs -- "$2" "$1" && return 0; sleep 0.1; done; return 1; }
trap 'for d in pc portatile vecchio; do touch "$R/$d/basta"; done; sleep 1' EXIT
for d in pc portatile vecchio; do mkdir -p -m 700 "$R/$d" "$R/$d/cmd"
  setsid pasta --config-net -t none -u none -T none -U none --no-map-gw -- bash "$QUI/dispositivo.sh" "$R/$d" >/dev/null 2>"$R/$d/err" </dev/null & done
for d in pc portatile vecchio; do for _ in $(seq 100); do [ -e "$R/$d/pronto" ] && break; sleep 0.1; done; done

echo "1. creazione"; T=$(t)
s pc crea casa --nome pc > "$R/pc/crea.txt" && ok "rete creata" || no "crea"
PW='cavallo giallo di prova'; printf '%s\n%s\n' "$PW" "$PW" | s pc password > /dev/null && grep -q '"salt"' "$R/pc/rete/chiavi.json" && ok "chiave del proprietario chiusa da password" || no "password"
manda pc avvia "exec '$STRAY' --cartella '$R/pc/rete' avvia"
manda pc web "mkdir -p '$R/pc/www'; cd '$R/pc/www'; echo 'foto di casa' > index.html; head -c 5000000 /dev/urandom > file; head -c 100000000 /dev/zero > enorme; head -c 10000000 /dev/urandom > dieci; exec python3 -m http.server 8080 --bind 127.0.0.1"
aspetta "$R/pc/cmd/avvia.out" "^Collegato" 150 && ok "collegato a Tor in $(passato $T)" || no "Tor non parte"

echo "2. due inviti insieme"
invito() { local d=$1 T; T=$(t); mkfifo "$R/$d/risposta"
  s pc invita < "$R/$d/risposta" > "$R/$d/invita.txt" 2>&1 & local P=$!; exec {W}> "$R/$d/risposta"; echo "$PW" >&$W
  aspetta "$R/$d/invita.txt" "Codice" 20; local C; C=$(sed -n 's/.*Codice dell.invito: //p' "$R/$d/invita.txt")
  manda "$d" entra "echo '$C' | '$STRAY' --cartella '$R/$d/rete' entra --nome $d"
  aspetta "$R/$d/cmd/entra.out" "Numero di controllo" 240; aspetta "$R/$d/invita.txt" "Numero di controllo" 20
  local A B; A=$(sed -n 's/.*Numero di controllo: //p' "$R/$d/cmd/entra.out"); B=$(sed -n 's/.*Numero di controllo: //p' "$R/$d/invita.txt")
  [ -n "$A" ] && [ "$A" = "$B" ] && ok "$d: stesso numero sui due schermi" && echo s >&$W || { no "$d: numeri «$A» e «$B»"; echo n >&$W; }
  wait $P; esito "$d" entra 60 && ok "$d: entrato in $(passato $T)" || no "$d: $(tail -n 2 "$R/$d/cmd/entra.out")"
  manda "$d" avvia "STRAYLIGHT_RIAVVIO_SECONDI=40 STRAYLIGHT_LOG=off,straylight=info exec '$STRAY' --cartella '$R/$d/rete' avvia"
  aspetta "$R/$d/cmd/avvia.out" "^Collegato" 150 || no "$d: Tor non parte"; }
invito portatile & P1=$!; invito vecchio & P2=$!; wait $P1; wait $P2

echo "3. servizi"
s pc esponi 8080 > /dev/null && ok "porta esposta" || no "esponi"; T=$(t)
s pc esponi 8081 --a portatile > /dev/null && ok "porta esposta solo a portatile" || no "esponi --a"
manda pc web2 "cd '$R/pc/www'; exec python3 -m http.server 8081 --bind 127.0.0.1"
for d in portatile vecchio; do s $d collega pc:8080 > "$R/$d/collega.txt" && ok "$d: collega" || no "$d: collega"
  manda $d web "for i in $(seq -s " " 40); do curl -sf -m 90 http://127.0.0.1:8080/ && exit 0; sleep 2; done; exit 1"; done
for d in portatile vecchio; do esito $d web 200; grep -q "foto di casa" "$R/$d/cmd/web.out" && ok "$d: vede il sito di pc dopo $(passato $T)" || no "$d: sito non raggiunto"; done
manda portatile file "curl -sf -m 120 -o '$R/portatile/file' -w '%{time_total}s, %{speed_download} byte/s' http://127.0.0.1:8080/file"
esito portatile file 130 && cmp -s "$R/portatile/file" "$R/pc/www/file" && ok "file da 5 MB intatto: $(cat "$R/portatile/cmd/file.out")" || no "file"
manda portatile ritardo "for i in 1 2 3 4 5 6 7 8 9 10; do curl -sf -m 30 -o /dev/null -w '%{time_total}\n' http://127.0.0.1:8080/ || exit 1; done"
esito portatile ritardo 200 && ok "10 aperture del sito (secondi, dalla più rapida): $(sort -n "$R/portatile/cmd/ritardo.out" | tr '\n' ' ')" || no "ritardo"
for d in portatile vecchio; do s $d collega pc:8081 > /dev/null; manda $d solo "curl -sf -m 60 http://127.0.0.1:8081/"; done
esito portatile solo 70 && ok "porta riservata: portatile entra" || no "porta riservata: portatile resta fuori"
esito vecchio solo 70; C=$? # 52 e 56: collegamento chiuso senza risposta; 28 sarebbe solo lentezza
{ [ $C = 52 ] || [ $C = 56 ]; } && [ ! -s "$R/vecchio/cmd/solo.out" ] && ok "porta riservata: vecchio resta fuori" || no "porta riservata: vecchio ($C)"
s portatile lista | sed 's/^/        /'

echo "4. rimozione durante uno scaricamento"
manda vecchio scarica "curl -s -m 100 -o /dev/null http://127.0.0.1:8080/enorme; c=\$?; date +%s.%N; exit \$c"
sleep 6; [ -e "$R/vecchio/cmd/scarica.fine" ] && no "lo scaricamento era già finito: prova non valida"
echo sbagliata | s pc togli vecchio > /dev/null 2>&1 && no "tolto con la password sbagliata" || ok "password sbagliata: niente rimozione"
cp "$R/pc/rete/indirizzi.json" "$R/indirizzi-prima.json"
manda portatile lungo "curl -sf -m 150 -o '$R/portatile/lungo' http://127.0.0.1:8080/dieci"; sleep 2
T=$(t); echo "$PW" | s pc togli vecchio > /dev/null || no "togli"
esito vecchio scarica 20; C=$?; [ $C != 0 ] && [ $C != 99 ] && ok "collegamento chiuso dopo $(python3 -Ic "print(f'{$(tail -n 1 "$R/vecchio/cmd/scarica.out")-$T:.2f}s')")" || no "non chiuso ($C)"
manda vecchio riprova "for i in 1 2 3 4 5; do curl -s -m 15 http://127.0.0.1:8080/ && exit 0; sleep 2; done; exit 1"
s pc lista | grep -q vecchio && no "ancora in lista" || ok "non è più nella lista"
C=$(sed -n 's/.*Codice dell.invito: //p' "$R/portatile/invita.txt")
manda vecchio codice "echo '$C' | timeout 45 '$STRAY' --cartella '$R/vecchio/altra' entra --nome intruso"

nuovi() { python3 -Ic '
import json,sys
b=lambda p:{k:json.loads(v["body"])["onion"] for k,v in json.load(open(p)).items()}
old,pc,po=map(b,sys.argv[1:4]); spenti=all(not json.load(open(p))["old"] for p in sys.argv[4:6])
sys.exit(not(len(old)==3 and len(pc)==2 and pc==po and not set(pc.values())&set(old.values()) and spenti))' "$R/indirizzi-prima.json" "$R"/{pc,portatile}/rete/indirizzi.json "$R"/{pc,portatile}/rete/indirizzo.json; }
for _ in $(seq 300); do nuovi && break; sleep 0.1; done; nuovi && ok "tutti con un indirizzo nuovo, vecchi spenti, dopo $(passato $T)" || no "indirizzi non cambiati"
esito portatile lungo 160 && cmp -s "$R/portatile/lungo" "$R/pc/www/dieci" && ok "portatile: scaricamento di 10 MB non interrotto dal cambio" || no "scaricamento interrotto dal cambio di indirizzo"

echo "5. Tor bloccato su portatile"
manda portatile blocca blocca; esito portatile blocca 10; sleep 1
manda portatile giu "curl -s -m 25 http://127.0.0.1:8080/"
esito portatile giu 40; [ $? != 0 ] && ok "senza Tor non si passa" || no "si passa lo stesso!"
esito vecchio riprova 120; [ $? = 1 ] && ok "vecchio: rientro negato, 5 volte su 5" || no "vecchio è rientrato"
esito vecchio codice 60; ! grep -q Fatto "$R/vecchio/cmd/codice.out" && ok "codice già usato: non funziona" || no "codice riusato"
aspetta "$R/portatile/cmd/avvia.out" "lo riaccendo" 90 && ok "servizio irraggiungibile: riacceso da solo" || no "nessun riavvio del servizio"
manda portatile sblocca sblocca; esito portatile sblocca 10; T=$(t)
manda portatile su "for i in \$(seq 40); do curl -sf -m 60 http://127.0.0.1:8080/ && exit 0; sleep 2; done; exit 1"
esito portatile su 240 && ok "Tor torna: di nuovo collegato dopo $(passato $T)" || no "non si è ricollegato"

echo "6. fughe"
cat "$R"/*/rete/tor/cache/dir_blobs/con* "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/tor-dircommon-*/data/fallback_dirs.rs > "$R/nodi" 2>/dev/null
MIEI=$(ip -o addr | awk '{split($4,a,"/");print a[1]}' | paste -sd,),10.99.0.2
python3 -I "$QUI/analizza.py" "$R/nodi" "$MIEI" "$R"/*/*.pcap | sed 's/^/        /'; [ "${PIPESTATUS[0]}" = 0 ] && ok "solo nodi Tor" || no "destinazioni non Tor"
grep -hoE '[a-z2-7]{56}\.onion|([a-z2-7]{5}-){5}' "$R"/*/cmd/avvia.out | grep -q . && no "indirizzi o codici nei registri" || ok "nessun indirizzo o codice nei registri"
[ -z "$(find "$R"/*/rete -maxdepth 1 -type f -perm /077)" ] && ok "file privati" || no "file leggibili da altri"
echo; [ -e "$R/male" ] && { echo "QUALCOSA NON VA"; exit 1; }; echo "TUTTO BENE"
