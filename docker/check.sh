#!/usr/bin/env bash
# Starts two fresh containers and proves that they are locked down and separate.
set -euo pipefail
cd "$(dirname "$0")"

# stray refuses a folder that other users can read.
mkdir -p -m 700 data/home-pc data/laptop
mkdir -p share
docker compose up -d --build --force-recreate

run() { docker compose exec -T "$@"; }

for m in home-pc laptop; do
    test "$(run "$m" hostname)" = "$m"
    test "$(run "$m" id -u)" = 1000
    run "$m" grep -qx 'CapEff:\s*0000000000000000' /proc/self/status
    run "$m" grep -qx 'NoNewPrivs:\s*1' /proc/self/status
    run "$m" sh -c '! touch /usr/probe 2>/dev/null'
    run "$m" sh -c '! command -v sudo'
    test "$(run "$m" stray --version)" = "stray $(run "$m" printenv STRAY_VERSION)"
    run "$m" touch /data/.volume-probe
    test -f "data/$m/.volume-probe"
    rm "data/$m/.volume-probe"
done

# The machines must not reach each other directly. Each one reaches its own
# socat on its network address, which proves that the probe can succeed.
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$(docker compose ps -q "$1")"; }
connect() { run "$1" socat -u /dev/null "TCP:$(ip "$2"):9000,connect-timeout=3"; }
connect home-pc home-pc
connect laptop laptop
! connect home-pc laptop || { echo "home-pc reaches laptop"; exit 1; }
! connect laptop home-pc || { echo "laptop reaches home-pc"; exit 1; }

# Each host port reaches a program that listens on 127.0.0.1 inside its machine.
reaches() { curl -fsS -o /dev/null --retry 5 --retry-delay 1 --retry-all-errors "http://127.0.0.1:$1/"; }
reaches 8080
docker compose exec -d laptop timeout 5 python3 -m http.server 7777 --bind 127.0.0.1 --directory /usr/share
reaches 7777

echo "OK: two locked-down, separate machines"
