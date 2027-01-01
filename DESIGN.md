# Design
Status: version 0.5.2. Everything goes through Tor; the one exception, off by default, is in "Direct connections". Numbers are in [MEASUREMENTS.md](MEASUREMENTS.md).

## Choices
| Topic | Choice | Why |
|---|---|---|
| Tor | Arti, inside the program | No separate program, suitable for Android, faster starts in our test. Replaceable: a single place in the code uses it |
| Links | One per pair of devices, with many streams | Avoids rebuilding the path, Arti's weak spot |
| Large files | One path. Up to four at once, only while a lot is going through, if both devices ask with `--paths` | Four are about twice as fast, eight or twelve do not help. They take more from the volunteers, so nobody uses them without knowing |
| Encryption between devices | Noise, through `snow`; streams with `yamux` | Known and proven. It comes on top of Tor's own |
| Network | Names and ports. No private IPs for now | No administrator rights |
| Mode | Tor only. Each device can allow a direct connection with devices it names, until it restarts | Nobody can take a device off Tor from outside, not even the owner: it takes a command on both |
| Tor path | Full defence (`vanguards` in Full mode) | An option Arti provides; its default is the light one. Makes it harder to walk back hop by hop to our IP. Costs about 40% of file speed |
| Compression | None | Risk of leaking information, little gain on files that are already compressed |
| Licence | MIT or Apache-2.0, at your choice | Same as Arti and iroh |

## Keys
- **Device:** one key per network, created on the spot, never sent.
- **Address:** each device picks and signs its own .onion address. The others pass it along with the list, so the owner need not be online.
- **Owner:** signs the device list. Lives on the device that creates the network. It can be locked by a password (Argon2id and XChaCha20-Poly1305, RustCrypto libraries), asked for at every invite and removal: the open key stays in memory only for that operation.
- **Recovery:** shown only once, to be kept away from the computer. Its only use is naming a new owner. Whoever steals it controls the network.

Keys live in files only the user can read, never in the logs. They do not protect against a malicious program running as the same user. The password protects the owner key if the files are copied, not if someone watches the keyboard. If it is set later, the old key in the clear may still be recoverable from the disk: better to choose one at creation.

## Invite
1. The owner creates a code: it works once and expires in 10 minutes (the first connection can take 2).
2. The code leads to a temporary address, used only for invites.
3. Both screens show the same 6-digit number, and it is confirmed on both. The owner keeps strangers out; the new device makes sure that it is not entering the network of a thief of the code who answered first, and saves nothing before the yes. Someone who steals the code and gets in the middle has a one in a million chance that the numbers match, each time they are drawn.
4. The new device enters the signed list. The temporary address disappears.

**If the line drops halfway** the new device calls again, with the same key. If the owner already has its number, they carry on from there and the number does not change; otherwise they draw a new one. Each side draws at most 3 numbers for each code, then the invite is void: someone in the middle could otherwise hang up and try again until two numbers happen to match. While the owner decides, their device says every 10 seconds that it is still there; after 35 seconds of silence the new one calls again. Each waits up to 3 minutes for the other to come back. Once in, the new device keeps saying so, for up to 3 minutes, until the owner has heard; the owner stays reachable for one more minute, for that device only, to repeat its last word.

Some of the relays that keep the addresses take minutes to answer. So the new device calls again after 8 and 16 seconds without waiting for the first call to fail, each time over separate paths; the first to get through goes on, the others close without a word.

If nobody can find the invite, the temporary address restarts after 1 or 2 minutes, against the 5 or 15 of ordinary ones, until somebody comes in.

## Removing a device
- The owner signs a new list with a higher number. An older list is always refused.
- Connected devices receive it and close their links to the removed one at once. Devices also pass it on to each other.
- Every remaining device picks a new random address. The old one goes off when everyone knows the new one, after 30 minutes at most.
- **Limit:** a device that was off does not know until it meets an updated one. When it comes back it first asks the others for the list, then accepts links. If it only finds the removed device it cannot notice, for as long as that lasts, and keeps letting it in: `list` shows how old the list is. Refusing everybody until an updated device answers would close this, but two devices alone could no longer talk whenever the others are off.
- Whoever returns after a long absence only knows dead addresses: the others call it, with waits of up to 5 minutes. If two devices are left without an up-to-date acquaintance in common, they find each other only when one returns.
- Removing does not erase what the device already copied.

## Permissions
A service is open to every device in the network, or only to the ones named (`expose 8080 --to laptop`). The permission follows the device's key, not its name. Changing it closes at once the links of whoever loses it; when the last allowed device is removed, the service closes.

Each device can keep at most 16 links and 256 streams towards us: past that the most silent link closes, and new streams are refused. No key may appear twice in the list, or Tor would refuse the whole configuration and nobody could start.

## Streams that outlive their path
Tor paths die, sometimes without telling anyone. Every byte of a stream has a number: the sender keeps up to 1 MiB until the other side has used it, and after a drop both carry on from there over a new link (`resume.rs`). There is no cryptography in it: links are already encrypted and tied to a device.
- A stream belongs to the device that opened it. Another device that knows its name cannot take it over.
- Permission is checked again at every new link. Withdrawing a service or removing a device also cuts streams that are waiting for a link.
- A link is dead when, after a ping, **not one byte** arrives for 12 s. A slow link is left alone. Pings are only frequent right after traffic, so an idle phone can sleep.
- **Side effect:** a removed device is not told. Its open downloads get no more bytes at once, and fail within about three minutes.

## Big transfers over several paths
Off unless both devices are started with `--paths`. Then a big file is cut into numbered pieces that travel over up to four links between the same two devices and are put back in order on arrival (`resume.rs`). The first one is the usual link; the others are opened by whoever opened the stream.
- **When:** more than 512 KB within 12 seconds, or 128 KB and still going after 4 seconds, which means a slow path. Pages and messages stay on the main link.
- **Clogged paths:** each path is entrusted with about a second and a half of its own pace. A piece that is late (2 s) is sent again over a path with nothing new to carry.
- **Brakes:** at most 24 extra paths an hour for each device, longer and longer waits when they cannot be opened, closed after a few minutes without use. Either side can refuse; whoever wants one path says so, and is not asked again until the two connect anew. Permissions are checked again for every path.
- **Older versions** (0.3.0) do not know about it: the transfer goes on over one path.

**What it costs.** Each path crosses other relays, so a few more of them see that something is going through, though not who or what. All paths enter Tor from the same place. Tor's own study of using several paths (proposal 329) warns that this may help someone who watches both ends to match them. A registered device could already make us open paths by connecting again and again, so for that attack nothing new is given away. This is our reading, not a proof: an outside review should look at it. This, and the load on the volunteers, is why one path is the default.

## Names for web pages
One door on 127.0.0.1 answers for all the web pages of the other devices: it reads the name in the request (`Host`) and leads it to the right service. The names are chosen by whoever connects, so another device cannot make one appear here.

- **`photos.home.localhost`** needs nothing: names under `.localhost` always mean this computer.
- **A domain of one's own** needs the system: its DNS must send questions about that domain to us, and port 443 must lead to our door. A short script does it, to be read first and run once as administrator. The program itself never has those powers.
- **No public certificates.** They need a bought domain and a company, and every name ends up in a public list. Each device makes its own authority instead, limited to its domain, IP addresses excluded. The key is readable by the user only and never leaves the device.
- **Unknown names are refused** (421). A site on the Internet could point its own name at 127.0.0.1 and use the visitor's browser to reach the services: this stops it. The plain ports opened by `connect` do not have this defence.
- Our DNS answers for our domain only, and never asks anybody. With Straylight off, questions about our names get no answer, but still do not leave.
- HTTP/1.1 only: with HTTP/2 a browser may send requests for several names down one connection.

**Limits.** Another program of the same user can read the key, like the other keys. Services see the new name in `Host`: a few refuse names they do not know, and need a setting. A browser with its own “secure DNS” asks an outside company. Links from `.localhost` to the outside, and every other risk of a web page, stay as they were.

## Direct connections
Off by default. With `stray start --direct NAME`, or the same option of `stray autostart`, **on both devices** the two may talk without Tor (`direct.rs`, the only file that does). Without the option no port is opened and no address is sent.
1. The two are already connected over Tor, so they have recognised each other.
2. One asks "may we?", without an address. The other says no unless it was started naming that very device.
3. If yes, they exchange over Tor their IP addresses and a certificate made for this occasion. Each has opened a UDP port with a random number, which stays silent to any address but the agreed one.
4. One calls and the other sends one-byte packets, so that both firewalls see an answer to something that went out. No router settings.
5. QUIC (`quinn`) carries the bytes. **Inside it runs the same Noise channel used over Tor**, and that is what decides who is on the other side and protects the contents.
6. Streams already open move over without losing their place. If the direct link goes silent for 10 s they go back to Tor, and a new attempt is made after 1, 2, 4… up to 10 minutes. After 3 minutes without use it closes.

**What it costs**, with that device only: it learns our IP address, and does not forget it when removed; whoever runs either connection, or watches the network, sees that the two talk, when and how much. A device could also tell others the address it learned.

**The address seen from outside.** Behind a router a computer does not know it. We do not ask a company: Tor relays tell whoever downloads from them which address they see (`X-Your-Address-Is`, part of the directory protocol). We ask only the relays we already enter Tor from, for a document of about 1 KB, and only when a direct connection has been agreed. Two different relays must say the same: a single one could name itself, and so learn the address of the other device when it tries to reach us. Two relays run by the same person could still do it.

**Limits.** With IPv4 between two homes we assume that each router leaves the port number as it is. Many do; if one of the two changes it, or if a provider puts another router in the middle, as on mobile networks, everything stays on Tor. If the outside address of one of the two is not known, we try the inside one: a few packets may then reach whoever has the same address on the local network. They carry no names and no keys of ours. IP addresses are never written on disk, on screen or in the logs, not even the detailed ones.

## Failures
| What happens | Effect |
|---|---|
| Tor blocked or down | We stop and say so. No direct connection is opened, and those already open close within about a minute |
| Owner off | The network works, without invites or removals |
| Owner lost | The recovery key names another one. Without it, start a new network |
| A call gets no answer for 15 s | Another one starts on a new path, without giving up the first; the same after 30 s, then no more. The first to answer wins |
| The network comes back after a cut | Tor may refuse at once for a minute or two, until it tries its first relays again. We keep asking for up to 75 s instead of giving up. If the other device is off we say so at once |
| Nobody can find a service for 5 minutes, or Arti is not sure for 15 | It restarts by itself. Each restart that does not help doubles the wait, 4 hours at most |
| Path dies during a transfer | Noticed after about 15-20 s of silence. The stream carries on over a new link from the last byte received |
| Other device away for more than 150 s, or restarted | The stream fails, with an error and never as a normal end |

## What it protects and what it does not
**Protects:** contents, keeping strangers out, the IP address from other devices (except those named with `--direct`).

**Does not protect:**
- from a registered device that is infected or malicious;
- from a site opened from another device: in a normal browser it can find out your IP. This must be said before opening it;
- from an exposed service that reveals the computer's IP or name by itself;
- from other programs on your computer, which can use the ports open on 127.0.0.1;
- the fact that you use Tor can be seen, and an adversary able to watch much of the network is out of reach.

## Targets, to check again at every version
| Measure | Typical | Worst case |
|---|---|---|
| From network created to device inside | 20 s | 2 minutes, with visible progress |
| Reconnection | 2 s | 15 s |
| Message, round trip | 0.5 s | 2 s |
| 10 MB file | 1 MB/s | 0.4 MB/s |
| Removal, connected devices | 1 s | 3 s |
| Destinations outside Tor, without `--direct` | 0 | 0 |

Version 0.4.0 reaches the typical speed only on files of about 20 MB or more, because the extra paths take a few seconds to open, and still misses the delay targets: that is the price of the full path defence.

## Out of scope for now
Private IPs, Android, graphical interface, sending files, networks where Tor is blocked. Linux only, command line only. `start` has to keep running, in a terminal or by itself with `stray autostart`: the other commands talk to it.

## Still open
- Some paths are very slow from the start (about 3 in 84 stay under 0.06 MB/s). Big files now get help from other paths. Everything else stays on the slow one: we only leave a path when it goes silent. Leaving slow ones too would mean more paths, and a hostile relay could use that to push us towards others: to be studied first.
- In the first minute or two after an invite the new device may be unable to call the others, until Tor has spread the updated access list. They can call it, so the network works, but if that one link breaks there is a wait.
- A standalone program that needs no system libraries (musl) does not start on some systems: Arti fails to read the user list. Releases use the ordinary system libraries instead.
- Rebuilding the path every few minutes, as one study suggests: not even its authors measured the effect. Only as a separate experiment.
- Keys of old addresses stay in Arti's local keystore: they are not deleted.
- An Arti service running for hours: seen for 14 hours. It stays reachable nearly all the time, even when Arti says it is not sure. At times nobody can find it for some minutes: the automatic restart is for that, and we do not know yet if it is enough.
- An introduction point that never answers is kept by Arti for hours, across restarts, and makes it publish the address again and again.
- Arti learns how long to wait for a path, and on fast connections it learns too little for the long paths we use: about a third of a second, so good paths are thrown away. It is known to its authors ([issue 1792](https://gitlab.torproject.org/tpo/core/arti/-/issues/1792)). The Tor written in C grants long paths one more second; we get about the same by raising the network parameter `cbtmintimeout` to 1 second, through Arti's own configuration. To be removed when Arti has its own remedy.
- The invite and check number scheme: the first thing an outside review should look at.
- In Arti, authorised clients are announced as stable, but `arti-client` still lists them among its experimental features.
- Android: the same code builds, and in an Android 15 emulator it joined a network, used a service and offered one, over real Tor. On a real phone we have only tried opening a page of another device (see MEASUREMENTS). **Not tested:** screen off for hours, battery use, a published app.
- Name: trademarks and namesakes. `stray` is taken on crates.io.
