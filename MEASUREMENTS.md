# Measurements
Few samples, one home connection: take the values as **indicative**. Tor changes a lot from one hour to the next.

## Three days without a break — 25 to 28 December 2026
Two pairs of devices on one computer, over real Tor, for 72 hours. Each device asks the other for a small answer every minute, except for four quiet hours a night, and downloads 5 MB about once an hour, 20 MB once a day. "New" is the development version of 25 December: 0.5.0 without direct connections, names and the changes that came later.

| | 0.4.0 | New |
|---|---|---|
| Small answers received | 7202 out of 7202 | 7200 out of 7200 |
| Typical wait, and the longest | 0.62 s, 30 s | 0.63 s, 19 s |
| Files intact | 126 out of 126 | 126 out of 126 |
| Traffic of each device in a day | 350 and 361 MB | 371 and 442 MB |
| Paths built by each device in a day | 2,606 and 3,294 | 3,855 and **21,579** |
| Processor, share of one core | 0.15 and 0.22% | 0.15 and 0.24% |
| Memory, typical | 141 and 132 MB | 119 and 148 MB |

240 MB of each day's traffic are the files themselves, downloaded and sent. The device with 21,579 paths is why we now give Tor at least one second for a path (next section); that change came after this test, so it has never been measured over days. It was meant to last a week: after the third day the computer ran out of memory because of other tests.

## The time Tor allows for a path — 28 December 2026
Arti learns how long a path takes to build and gives up on slower ones. It can learn a limit so short that it throws good paths away and builds them again and again (its issue 1792). We raise the minimum to one second. Six devices, in three pairs, on one computer and one connection, for an hour and a half; all started from the same badly learned limit, 0.23 s, and the same first relays.

| | Paths built in an hour | Failed attempts to publish the address, in an hour | A small page, typical wait |
|---|---|---|---|
| No minimum | 878 and 637 | 478 and 192 | 0.60 and 0.58 s |
| **One second** | 286 and 130 | 57 and 21 | 0.97 and 0.58 s |
| Five seconds | 248 and 212 | 61 and 42 | 0.77 and 1.17 s |

No request failed in any of them. Twelve invites, six with one second and six with five, all went through in 4.3 to 12.6 s, with no clear difference. Two devices for each case are few: this says that a minimum spares Tor work, not which minimum is best.

## Invites — 27 December 2026
The real `stray invite` and `stray join`, over real Tor, on one computer. The code is typed the instant it appears. "Slow start" is a home computer whose Tor had learned to give up on paths after a third of a second; the newcomer is always new, with the list of relays already downloaded.

| From the command to the number on both screens | Runs | Median | Worst |
|---|---|---|---|
| Before, slow start | 10 | 13.1 s | 40.4 s |
| Now, slow start | 12 | 11.1 s | 13.5 s |
| Before, fresh start | 10 | 7.0 s | 33.2 s |
| Now, fresh start | 12 | 5.3 s | 8.1 s |

All got in. The rows "before" and "now" were measured about an hour apart, the same night. The gain is in the worst cases: a call could hang for 25 s before the next one; now a second one starts after 8 s and the first to get through wins. With a 0.4.0 device on either side: 6 out of 6 in, within 7.1 s. An intermediate version, without the second call, once failed for 80 s as the newcomer of a 0.4.0 owner.

**Line cut just after the number appears** (`e2e/invite-drop.sh`), the owner confirming meanwhile: with 60 and 100 s without network, both sides finish 6 to 18 s after it comes back (7 runs, the last 2 with the final version). Before, the invite was lost. The full Tor test: 34,322 packets, none outside Tor.

**Not solved for certain:** we once saw an invite take more than 4 minutes. It never happened again, with either version, so we cannot say that it is gone.

## Starting by itself — 27 December 2026
`stray autostart` on Debian 13 (systemd 257) in a virtual machine, with a second device outside it opening a page of the first over real Tor. One run each.

- **Restart of the computer, nobody logging in:** the page is back 7 s after it stopped answering.
- **Program killed:** the page is back after 10 s.
- After an update, running the command again replaces the old program; if nothing changed, it does not interrupt it.
- Two networks, one in a folder with spaces, quotes, `%` and `$` in its name: each has its own service.
- `stray autostart --off`: no process, no service file, keys still there.
- In the user's system log: no invite code, no address of a device, no IP address.
- **Power cut, and the Internet back only 50 s later:** the page is back 5 s after the Internet. Debian itself waited for the network before starting the program.
- **Program started with no Internet for 46 s:** it waits, and the page is back 25 s after the cable is plugged in, without a restart.
- After `--off` and a restart of the computer: nothing of ours is running.

**Not tested:** a system that refuses the start before login, other distributions.

## Names and https, not released yet — 26 December 2026
A clean Debian 13 in a virtual machine, two devices in it, real Tor, real browsers (Chromium 156, Firefox 153).

- `https://photos.home.internal` opens in both without warnings; both say that the connection is secure.
- **Packets that carry the name out of the computer:** 3 before the setup (counter-check: the question really goes out), 0 after it, and 0 with Straylight off. Ordinary names work as before.
- After a restart of the computer, and after a restart of the system's DNS, it works again by itself.
- On a system whose service folder cannot be written (as on NixOS) it works until the next restart, and says so. Without systemd-resolved it stops before touching anything.
- Going back leaves nothing: no service, no address, no certificate in the browsers, no key.
- A certificate signed with our key for another site, or for an IP address, is refused (automatic test, not in the browsers).

**On Android** (emulator, Android 15, a test app that is not published): the app is a VPN for four pretend addresses only, everything else keeps its way. Chrome opens `https://foto.casa.internal` and says that the connection is secure, once the certificate has been added by hand in the settings. 20 MB arrive identical; ordinary sites still open; it comes back after a network cut and after the program is killed. DuckDuckGo never accepts certificates added by hand: it warns, and whoever goes on gets a black page. With the app off, questions about our names do leave the phone: Android offers no way to keep them in.

On a real phone, at home, with the PC in an office: Chrome opened the page by name. There the certificate had not been added yet, so without the padlock.

**Not tested:** other systems, browsers installed as Snap or Flatpak, a browser with its own “secure DNS”.

## Direct connections, not released yet — 26 December 2026
`e2e/direct-test.sh`: three isolated devices on one computer, real Tor, a firewall on each that drops whatever was not asked for (checked), and a simulated cable between them with a delay of 20 ms there and back. Three runs that ended well: IPv4, IPv4 with 0.4.0 as third device, IPv6. A fourth, over IPv6, went well too except for the last row: the test itself had not put the address back.

| | Over Tor | Direct |
|---|---|---|
| 300 MB file | not tried; 5 MB: 0.27-0.67 MB/s | 46-48 MB/s |
| A small page | about 1 s | 0.04 s |
| From the start of a download to the switch | | 4-9 s |
| Cable cut during a download: back on Tor | | 11 s, not a wrong byte |
| Cable back: direct again | | 34-38 s |

- **Without the option, or with it on one side only: 0 packets outside Tor**, on every device. The full Tor test also passed with this version.
- With it on both sides: only packets between those two. The third device, never allowed, saw and sent nothing.
- No IP address in the files or in the most detailed log.
- Removing a device closes the direct connection within a second.
- **Two homes, each behind its own router** (simulated, and with the same address inside both): direct after 19 s, 49 MB/s, back on Tor 11 s after a cut, everything else as above. With a router that changes port numbers: it tries, and stays on Tor.
- The address seen from outside, on the real Tor: two different relays agreed 48 times out of 48, typically in half a second and at most in 3.4 s, starting from nothing 4 times. The first version often failed when no path was ready: it kept asking the same relay.
- The switch takes some seconds because the agreement travels over Tor, in line behind the file.

**For real:** an Android phone at home (Termux, Wi-Fi) and a PC in an office, two providers, two ordinary routers, no port opened on either. One phone, one evening, one complete run:

| | Over Tor | Direct |
|---|---|---|
| Download on the phone | 0.43 MB/s (3 MB) | 2.26 MB/s (100 MB) |
| A small page | 0.58 s (an earlier run) | 0.08-0.14 s |

The meeting worked both times the two devices got to it, in less than half a second. Both direct connections ended about when Termux left the screen: Android very probably stops the network of an app that is not visible. We do not know what limited the speed.

**Checked again on this version:** both full tests, and the router that changes port numbers. In the Tor test a device that had just joined waited 82 s for its first page; in three more runs, six first pages, at most 17 s. In the slowest of those the relays did not yet have a description of the PC that the newcomer could read. The 82 s were not recorded in detail, so the cause there is only likely.

**A test app on the same phone**, 98 minutes, a page asked for every 30 s or so, first with the screen on and then off:

- 184 pages out of 185 arrived; with the screen off, 59 out of 59.
- 87 minutes direct, 10 over Tor. Those were on the mobile network, where it did not find a direct way; back on Wi-Fi it returned to direct by itself.
- 1.4-2.4 MB/s. A well-known commercial VPN between the same two devices: 1.2-2.3. The home connection is the limit.
- This phone's own battery saver stops apps in the background. It let this one live only after “manage manually” was chosen for it.

**A fault found this way: the processor worked for nothing.** From ten minutes after the start, with a direct connection allowed, use went up and stayed up: 687 s of processor in those 98 minutes on the phone. The cause is in Arti 0.49.0, which checks the age of its paths against an instant that never moves on, and so starts again at once, for ever. Its authors have already corrected it, but not in a version yet: until then we carry that piece with their line in it (`vendor/README.md`). Two pairs side by side on a PC, one with only that line changed: after ten minutes 12-17 hundredths of a second of processor every 28 s against 1-3. On the phone the difference has not been measured yet.

**Not tested:** other routers, a real provider with IPv6. The speed in the first table is that of one computer talking to itself.

## After 0.4.0, not released yet — 25 December 2026
**When the network comes back.** Pairs of devices on real Tor; one loses the network for 20-60 s, again and again, and asks for a page as soon as it is back. Five pairs with each version, at the same time.

| | 0.4.0 | Now |
|---|---|---|
| Requests | 45 | 44 |
| Failed | 21 | 5, all in one pair whose other device could not be found for about 5 minutes |
| Typical wait | 7 s | 8 s |
| Longer than 30 s | 0, they had failed | 6, at most 81 s |

Cause: after a cut Arti believes that its first relays are down, and refuses at once for a minute or two. Repeated cuts make it worse, so this is a hard case. This table, the traffic of the one device and the Android test come from the build just before the last: after it only the restart rule and some log lines changed.

**Traffic of a device that stays on.** One device, one of whose introduction points never answers, with a guest looking for it all the time: from 515 to 85 KB a minute. **Provisional:** one device only, and longer tests under way may correct it. In 14 hours 0.4.0 had restarted that service 145 times, nearly always for nothing. The first 8 minutes after a start still cost as much as before (527 KB a minute). With healthy introduction points the two versions use the same: 5.3-10.3 and 6.0-7.2 MB in 35 minutes, six devices each.

**Is a device that stays on always found?** A guest starts from zero every minute, for 35 minutes, six pairs for each version: found 280 times out of 280 with 0.4.0 and 265 out of 265 now, typically in 4.5 and 5.3 s. More than 12 s: 2 and 34 times. That looked like a fault of the new version, so we swapped the programs between the same devices: guests, 22 slow out of 259 with 0.4.0 and 19 out of 259 now; devices that stay on, 27 out of 268 and 14 out of 317. It depends on the pair and the relays it was given, not on the version.

**Also checked:** the full test passed twice on the final version, nothing outside Tor; a download carried on after 20 and 60 s without network; 0.4.0 together with the new version, both ways; an Android 15 emulator read from a PC after the screen had been off, 9 times out of 9, in 3-9 s (before: one wait of 78 s in 5). **Not tested:** whole days, a real phone, cuts longer than a minute.

## Version 0.4.0 — 24 December 2026
**Big files over four paths.** Since 0.5.0 this is off unless both devices are started with `--paths 4`. The real program, a 20 MB file over real Tor, one download after the other in random order, all with the same entry point into Tor. 15 rounds, of which one did not start because the devices were not connected in time.

| 14 rounds | 0.3.0, one path | 0.4.0, four paths |
|---|---|---|
| Typical speed | 0.63 MB/s | 1.22 MB/s |
| Typical time | 32 s | 16 s |
| Slowest | 84 s | 34 s |
| Files intact | 14 | 14 |

Four paths won 13 times out of 14. The first 5 MB take as long as before (about 8 s): an extra path takes 4 s to open, up to 13. The target speed of 1 MB/s is met on 20 MB, not on 10. An earlier series with a nearly final version gave 0.60 and 1.20 MB/s, with one download out of 15 lost: the only link broke a minute after the invite (see "Still open" in DESIGN).

On 29 December, with the new default, one download each at the same time over real Tor: 20 MB at 0.53 MB/s with one path and at 0.87 with `--paths 4` on both. With `--paths 4` on one side only, three files of 8 MB in a row opened two extra paths in all: the refusal is remembered.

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
