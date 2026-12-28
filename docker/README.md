# Two devices in Docker

Two locked-down containers, `home-pc` and `laptop`, on separate networks: they
can reach each other only through Tor. Both run a released `stray`, checked
against its SHA-256, not a build of this source. The `ARG` line at the top of
the [Dockerfile](Dockerfile) names the version and the SHA-256.

Needs: an x86_64 Linux host, Docker with Compose, `curl`, Python 3.12 or newer,
and a network where Tor works. The containers run as user 1000, so run these
commands as the host user with that id.

Ports 8080 and 7777 on the host must be free. A `stray` that runs on the host
uses 7777: stop it first, or `check.sh` stops with a Docker error.

## Getting started

```bash
bash check.sh      # build, start, check the lock-down and the separation
python3 link.py    # link the two over Tor and move a file
```

To do the steps by hand, run `bash check.sh` only, then follow
[Connect two devices](../README.md#connect-two-devices) in two shells:

```bash
docker compose exec home-pc sh    # computer 1
docker compose exec laptop sh     # computer 2
```

`home-pc` serves the folder `share/` on port 8080. On this host,
`http://127.0.0.1:8080` shows it directly, and
`http://photos.home.localhost:7777` shows it as `laptop` receives it.

## What is locked down

User 1000 without `sudo`, no Linux capabilities, `no-new-privileges`, read-only
system, limits on processes and memory. Each container can write to `/tmp` and
`data/<name>` only. That folder holds the private keys.

## Tests

`check.sh` proves the lock-down and the separation. `link.py` proves that a file
arrives intact, that Straylight reports the path `tor`, that every connection
leaving each container goes to a Tor relay (list from
[Onionoo](https://onionoo.torproject.org/)), and that closing the port stops the
transfer.

## Start again, or remove

```bash
docker compose down           # stop and remove the containers
rm -rf data share received    # forget the test network
docker image rm straylight-test
```

`link.py` creates a new network, so remove `data` before you run it again.
