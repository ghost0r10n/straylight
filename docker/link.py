#!/usr/bin/env python3
"""Links the two containers with Straylight and proves a file transfer over Tor.

Run after check.sh. It creates a new network, so data/ must hold none.
"""

import hashlib
import http.client
import ipaddress
import json
import re
import secrets
import signal
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
RELAYS = "https://onionoo.torproject.org/details?type=relay&fields=or_addresses"
FORWARDER_PORT = 9000


def compose(*args):
    return ["docker", "compose", "--project-directory", str(HERE), *args]


def run(machine, *command):
    return subprocess.run(
        compose("exec", "-T", machine, *command), check=True, stdout=subprocess.PIPE, text=True
    ).stdout


def talk(machine, *command):
    """A stray command that needs a conversation."""
    return subprocess.Popen(
        compose("exec", "-T", machine, "stray", *command),
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
    )


def expect(process, pattern):
    for line in process.stdout:
        if found := re.search(pattern, line):
            return found[1]
    sys.exit(f"{pattern!r} never came from: {process.args}")


def say(process, text):
    process.stdin.write(text + "\n")
    process.stdin.flush()


def wait_until(what, done, seconds=300):
    deadline = time.monotonic() + seconds
    while not done():
        if time.monotonic() > deadline:
            sys.exit(f"timed out: {what}")
        time.sleep(2)


def start(machine):
    subprocess.run(
        compose("exec", "-d", machine, "sh", "-c", "exec stray start > /data/start.log 2>&1"),
        check=True,
    )
    log = HERE / "data" / machine / "start.log"
    wait_until(f"{machine} connects to Tor", lambda: log.exists() and "Connected." in log.read_text())
    print(f"{machine}: connected to Tor")


def invite():
    host = talk("home-pc", "invite")
    code = expect(host, r"Invite code: (\S+)")
    guest = talk("laptop", "join", "--name", "laptop")
    say(guest, code)
    theirs = expect(guest, r"Check number: (.+)")
    ours = expect(host, r"Check number: (.+)")
    if ours != theirs:
        sys.exit("the two check numbers differ")
    say(guest, "y")  # from beta.2 the new device asks too
    say(host, "y")
    for process in (host, guest):
        expect(process, r"(Done:)")
        process.communicate()
        if process.returncode:
            sys.exit(f"failed: {process.args}")
    print("laptop: joined, same check number on both")


def download():
    """The file as the host gets it through the entry point of the laptop."""
    request = urllib.request.Request(
        "http://127.0.0.1:7777/payload.bin", headers={"Host": "photos.home.localhost:7777"}
    )
    try:
        with urllib.request.urlopen(request, timeout=60) as answer:
            return answer.read()
    except (OSError, http.client.IncompleteRead):
        return b""


def peers(machine):
    """Remote ends of every TCP connection that leaves the machine."""
    for line in run(machine, "cat", "/proc/net/tcp", "/proc/net/tcp6").splitlines():
        fields = line.split()
        if fields[0] == "sl" or fields[3] != "01":  # 01: established
            continue
        address = decode(fields[2])
        inbound_from_host = int(fields[1].split(":")[1], 16) == FORWARDER_PORT
        if not address.is_loopback and not inbound_from_host:
            yield address


def decode(field):
    """An address as /proc/net writes it: little-endian 32-bit words in hex."""
    text = field.split(":")[0]
    raw = b"".join(bytes.fromhex(text[i : i + 8])[::-1] for i in range(0, len(text), 8))
    address = ipaddress.ip_address(raw)
    return getattr(address, "ipv4_mapped", None) or address


def tor_relays():
    with urllib.request.urlopen(RELAYS, timeout=60) as answer:
        relays = json.load(answer)["relays"]
    return {
        ipaddress.ip_address(entry.rsplit(":", 1)[0].strip("[]"))
        for relay in relays
        for entry in relay["or_addresses"]
    }


def path_to(machine, other):
    devices = json.loads(run(machine, "stray", "list", "--json"))["devices"]
    return next(d["path"] for d in devices if d["name"] == other)


def main():
    if any(HERE.glob("data/*/settings.json")):
        sys.exit("data/ already holds a network: run `docker compose down`, remove data/, then check.sh")
    signal.alarm(900)  # a silent stray must not hang the run

    run("home-pc", "stray", "create", "home", "--name", "home-pc")  # output holds the recovery key
    start("home-pc")
    invite()
    start("laptop")
    run("home-pc", "stray", "expose", "8080")
    run("laptop", "stray", "connect", "home-pc:8080", "--as", "photos")

    payload = secrets.token_bytes(3_000_000)
    (HERE / "share" / "payload.bin").write_bytes(payload)
    wait_until("the file arrives", lambda: download() == payload)
    began = time.monotonic()
    received = download()
    took = time.monotonic() - began
    if received != payload:
        sys.exit("the second download differs")
    (HERE / "received").mkdir(exist_ok=True)
    (HERE / "received" / "payload.bin").write_bytes(received)
    print(f"file: {len(received)} bytes in {took:.1f}s, sha256 {hashlib.sha256(received).hexdigest()}")

    for machine, other in (("home-pc", "laptop"), ("laptop", "home-pc")):
        if (path := path_to(machine, other)) != "tor":
            sys.exit(f"{machine} reaches {other} by {path!r}, not by Tor")
    relays = tor_relays()
    for machine in ("home-pc", "laptop"):
        seen = set(peers(machine))
        if not seen or seen - relays:
            sys.exit(f"{machine}: connections {len(seen)}, not to Tor relays: {seen - relays}")
        print(f"{machine}: path 'tor', all {len(seen)} outside connections go to Tor relays")

    run("home-pc", "stray", "expose", "8080", "--close")
    if download() == payload:
        sys.exit("the file still arrives after home-pc closed the port")
    run("home-pc", "stray", "expose", "8080")
    wait_until("the file arrives again", lambda: download() == payload)
    print("control: the file stops when the port is closed, and comes back when it is open")
    print("OK: file transfer over Tor")


if __name__ == "__main__":
    main()
