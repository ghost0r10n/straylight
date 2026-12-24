# Measurements
Few samples, one home connection: take the values as **indicative**. Tor changes a lot from one hour to the next.

## Version 0.4.0 — 24 December 2026
**Big files over four paths.** The real program, a 20 MB file over real Tor, one download after the other in random order, all with the same entry point into Tor. 15 rounds, of which one did not start because the devices were not connected in time.

| 14 rounds | 0.3.0, one path | 0.4.0, four paths |
|---|---|---|
| Typical speed | 0.63 MB/s | 1.22 MB/s |
| Typical time | 32 s | 16 s |
| Slowest | 84 s | 34 s |
| Files intact | 14 | 14 |

Four paths won 13 times out of 14. The first 5 MB take as long as before (about 8 s): an extra path takes 4 s to open, up to 13. The target speed of 1 MB/s is met on 20 MB, not on 10. An earlier series with a nearly final version gave 0.60 and 1.20 MB/s, with one download out of 15 lost: the only link broke a minute after the invite (see "Still open" in DESIGN).

**A very big file:** 500 MB in 269 s, 1.86 MB/s, intact. Three extra paths opened in all, none lost; at most 57 MB of memory on each side. One run only.

**Is sending late pieces again worth it?** Without it, and with a fixed allowance for each path: 1.11 MB/s and 63 s at worst in the same rounds, which is too close to tell. In a simulation with 200 transfers for each method, where one path crawls and one may die: 28 s against 40 s typically, 71 s against 99 s at worst. With well-behaved paths there is no real difference.

**Also checked:** full test (`e2e/tor-test.sh`) passed, 40,193 packets, no destination outside Tor; network off for 20 s in the middle of a download, file intact; 0.4.0 and 0.3.0 together, both ways, files intact.

## Version 0.2.0 — 23 December 2026
**What the full path defence costs.** Versions 0.1.0 and 0.2.0 at the same time, on the same computer (`e2e/speed.sh`): 8 pairs of devices per version, a new path every round.

| What | Before, median | After, median |
|---|---|---|
| 3 MB file (30 per version) | 0.60 and 0.63 MB/s | 0.35 and 0.36 MB/s |
| Opening a page (150 per version) | 0.77 and 0.57 s | 0.99 and 0.89 s |
| Downloads nearly stopped, not done in 60 s | 0 out of 30 | **3 out of 30** |

The two values are the two series of tests. The computer was busy with other work too, equally for both versions.

**Full test** (`e2e/tor-test.sh`):

| What | Outcome |
|---|---|
| From code to device inside (two invites at once) | 6.1 and 10.2 s |
| Removal during a download | 1.12 s |
| Everyone on a new address, old ones off | 1.3 s |
| 10 MB file of a remaining device, during the move | intact, not interrupted |
| Service open to one device only | the other is kept out |
| Wrong password | nothing removed |
| Removed device | 0 entries out of 5 |
| Back after Tor was blocked | 6.7 s |
| Destinations outside Tor | 0 (about 33,000 packets) |

## Version 0.1.0 — 23 December 2026
The real `stray` command, Arti, three isolated devices on one computer (`e2e/tor-test.sh`), three times.

| What | Run A | Run B | Run C |
|---|---|---|---|
| Tor start | 5.1 s | 2.1 s | 2.1 s |
| From code to device inside (two invites at once) | 6.0 and 22.8 s | 4.8 and 7.2 s | 4.4 and 7.5 s |
| From `connect` to the first page seen | 5 and 5 s | 0.7 and 9.6 s | **62 and 62 s** |
| Opening a page, typical (worst) | 0.8 s (1.0) | 0.4 s (0.6) | 0.7 s (0.8) |
| 5 MB file | 0.47 MB/s | 0.77 MB/s | 0.45 MB/s |
| Removal during a download | 0.42 s | 0.53 s | 0.31 s |
| Back after Tor was blocked | 17 s | 7.6 s | 6.7 s |

The 62 seconds: after an invite Arti waits up to a minute before telling newcomers how to reach a device. It only happens right after an invite.

## Test 0 — 23 December 2026
Throwaway prototype. One computer, devices in isolated network environments, real Tor. Arti (`arti-client` 0.49) and the official tor 0.4.8.16.

| What | Arti | official tor |
|---|---|---|
| From network created to device inside (3 runs) | 6, 13, 20 s | 11, 35, 113 s |
| Tor start, worst case seen | 65 s | 125 s |
| Message delay, round trip | 0.16-0.50 s, worst 0.8 s | 0.36-0.51 s, worst 3.6 s |
| Reconnection, typical | 1.6-4.9 s | 0.9-2.0 s |
| Reconnection, worst | 43 s, plus 2 failures out of 80 | 7.3 s |
| Resuming a file after a drop | 2.0 s | 1.1-1.5 s |
| Removal: from order to link closed | 0.17 s | 0.17 s |

In the reconnection rows each column uses the same Tor on both sides.

10 MB file, all runs together (MB/s):

| Paths | Runs | Lowest | Typical | Highest |
|---|---|---|---|---|
| 1 | 8 | 0.34 | 0.56 | 1.67 |
| 2 | 7 | 0.51 | 1.13 | 1.90 |
| 4 | 7 | 0.43 | 1.14 | 2.11 |

What we learned:
- Two paths roughly double the typical speed; four add nothing.
- With the authorisation key, Arti does not reuse the path: it builds a new one for each connection (seen in the log and in the source).
- An Arti service that had been up for 20-45 minutes became unreachable at times; a freshly started one was fine. Cause not established.
- The official tor sometimes waits about 2 minutes on a start relay that does not answer.

Runs not completed in time: 2 file rounds with Arti, 2 combinations of the cross test.

## IP leaks (test 0)
- 53 network recordings, about 354,000 packets: no destination that is not a Tor relay, no DNS. Local ICMPv6 system traffic is not counted.
- Tor blocked at start or halfway: only attempts towards Tor relays, no fallback.
- Page received from the other device: no IP, computer name or user name.
- Counter-checks: a direct connection, a DNS query and a computer name leaked on purpose were all detected.

## Strangers (Arti and tor, test 0)
| Who tries | Outcome |
|---|---|
| Without the address (makes one up) | Out: service not found |
| With the address | Out: Tor does not reveal how to reach it |
| With the address and a stolen Tor key | Out: reaches the service, which closes without answering |
| Removed device, with all its old keys | Out: 0 entries out of 5 for each Tor |

## Stalled downloads (23 December 2026, version 0.3.0)
`e2e/stalls.py`: 3 MB downloads over real Tor, a new path each time, all with the full defence.

| Version | Downloads | Lost | Typical speed |
|---|---|---|---|
| 0.2.0, alone | 84 | 1 | 0.27 MB/s |
| 0.2.0, side by side with 0.3.0 | 63 | 1 | 0.27 MB/s |
| 0.3.0 | 63 | 0 | 0.25 MB/s |

Too few to prove anything by themselves. What the two lost ones showed: the path was poor, then went silent without being closed; 0.2.0 took up to 75 s to notice and dropped the download with the link. The "3 out of 30" seen earlier were probably slow paths hitting that test's 60 s limit.

`e2e/drop.sh` makes it happen every time: the network goes away in the middle of an 8 MB download, over real Tor.

| Network off for | 0.2.0 | 0.3.0 |
|---|---|---|
| 20 s | broken at 2.1 MB | intact, resumed by itself |
| 45 s | broken at 2.2 MB | intact, resumed by itself |

One run for each case. The full test (`e2e/tor-test.sh`) passes on 0.3.0: about 33,000 packets, no destination outside Tor.
