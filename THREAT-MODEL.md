# Threat model

For whoever reviews Straylight: who may attack, what we defend, what we do not. Reasons are in [DESIGN.md](DESIGN.md), measurements in [MEASUREMENTS.md](MEASUREMENTS.md). **No outside expert has reviewed it yet.**

## What we protect
1. What devices say to each other: nobody else can read or change it.
2. The door: only invited devices reach a service, and only the services opened to them.
3. The Internet address of each device, from the others. The exception is a [direct connection](README.md#faster-without-tor-only-if-you-ask), asked for on both.
4. The keys on disk: readable only by the user, never in the logs.

## Who may attack
| Who | What they can do | What must stop them |
|---|---|---|
| Anyone on the Internet | Tries to find or call a device | Addresses are secret, and Tor shows the way only to listed keys. Whoever still gets through receives not a single byte back |
| Tor relays, or whoever watches the network | See or delay traffic, name false addresses | Tor, plus our own encryption (Noise) inside it. Two relays must agree on our outside address |
| Whoever steals an invite code | Answers first, or gets in the middle | A 6-digit number compared on both screens before anything is saved; 3 draws for each code |
| An invited device that turns hostile | Sends anything: false lists, endless pieces, thousands of links | Lists are signed by the owner, limits on memory, streams and links, no access to closed ports. It must not break the network for the others |
| A removed device | Uses what it still knows | Links cut at once, new addresses for everybody |
| A website open in the browser | Calls our local ports | Doors by name refuse foreign names. **Plain ports do not** |
| A hostile owner | Pulls a device into their network | Only the check number. After that they decide who is on the list, but still cannot open our ports |

## What we do not defend from
- Whoever controls the computer, or another program of the same user.
- Tracing by someone with means and time: Tor's limits are ours too, and a service that stays on for months is the hardest case.
- Showing that Tor is used, or getting around blocks.
- An invited device that uses, copies or passes on what it was allowed to see. It can also make us work and use up bandwidth.
- A removed device, as long as the one it calls has found nobody with the new list.
- Flaws in Tor, Arti and the other libraries. We add no cryptography of our own; the vendored `tor-circmgr` differs by one line, explained in [vendor/README.md](vendor/README.md).

## Where bytes from others enter
| From | Code |
|---|---|
| Anyone with the address and a listed key | `channel.rs` (`answer`), before any other code |
| Whoever has an invite code | `invite.rs`, `node/join.rs` |
| Invited devices | `link.rs`, `node/streams.rs`, `resume.rs` and `resume/state.rs`, `roster.rs`, `address.rs` |
| The peer of a direct connection | `direct.rs` |
| Tor relays | `tor.rs` (`address_in`) |
| Programs on this computer, browsers included | `names.rs`, `node/web.rs`, `local.rs` |
| Commands of the same user | `stray.sock`, in a folder only that user can open |

## What counts as serious
- **Critical:** getting in without an invite; reading or changing what others say; stealing keys.
- **High:** revealing an Internet address outside a direct connection; reaching a port that is not open to that device; a stolen code that beats the check number.
- **Medium:** one invited device that stops the others from working or starting; a removed device that stays in when it should not.
- **Low:** wasting memory or processor, needing an invite.

## Trying it
`docker build -f docker/tests/Dockerfile -t straylight-tests .` downloads everything and compiles; after that `docker run --rm --network none straylight-tests` runs the tests offline, on a fake network in memory. The tests over real Tor are in `e2e/`.
