# Design
Status: version 0.4.0. Covers the Tor only mode, the only one that exists. Numbers are in [MEASUREMENTS.md](MEASUREMENTS.md).

## Choices
| Topic | Choice | Why |
|---|---|---|
| Tor | Arti, inside the program | No separate program, suitable for Android, faster starts in our test. Replaceable: a single place in the code uses it |
| Links | One per pair of devices, with many streams | Avoids rebuilding the path, Arti's weak spot |
| Large files | Up to four paths at once, only while a lot is going through | About twice as fast. Eight or twelve do not help. `stray start --paths 1` turns it off |
| Encryption between devices | Noise, through `snow`; streams with `yamux` | Known and proven. It comes on top of Tor's own |
| Network | Names and ports. No private IPs for now | No administrator rights |
| Mode | Chosen at creation, cannot change | Nobody can downgrade a Tor only network |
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
3. Both screens show the same 6-digit number; the owner compares and confirms. Someone who steals the code and gets in the middle has a one in a million chance that the numbers match.
4. The new device enters the signed list. The temporary address disappears.

## Removing a device
- The owner signs a new list with a higher number. An older list is always refused.
- Connected devices receive it and close their links to the removed one at once. Devices also pass it on to each other.
- Every remaining device picks a new random address. The old one goes off when everyone knows the new one, after 30 minutes at most.
- **Limit:** a device that was off does not know until it meets an updated one. When it comes back it first asks the others for the list, then accepts links. If it only finds the removed device it cannot notice: `list` shows how old the list is.
- Whoever returns after a long absence only knows dead addresses: the others call it, with waits of up to 5 minutes. If two devices are left without an up-to-date acquaintance in common, they find each other only when one returns.
- Removing does not erase what the device already copied.

## Permissions
A service is open to every device in the network, or only to the ones named (`expose 8080 --to laptop`). The permission follows the device's key, not its name. Changing it closes at once the links of whoever loses it; when the last allowed device is removed, the service closes.

## Streams that outlive their path
Tor paths die, sometimes without telling anyone. Every byte of a stream has a number: the sender keeps up to 1 MiB until the other side has used it, and after a drop both carry on from there over a new link (`resume.rs`). There is no cryptography in it: links are already encrypted and tied to a device.
- A stream belongs to the device that opened it. Another device that knows its name cannot take it over.
- Permission is checked again at every new link. Withdrawing a service or removing a device also cuts streams that are waiting for a link.
- A link is dead when, after a ping, **not one byte** arrives for 12 s. A slow link is left alone. Pings are only frequent right after traffic, so an idle phone can sleep.
- **Side effect:** a removed device is not told. Its open downloads get no more bytes at once, and fail within about three minutes.

## Big transfers over several paths
A big file is cut into numbered pieces that travel over up to four links between the same two devices and are put back in order on arrival (`resume.rs`). The first one is the usual link; the others are opened by whoever opened the stream.
- **When:** more than 512 KB within 12 seconds, or 128 KB and still going after 4 seconds, which means a slow path. Pages and messages stay on the main link.
- **Clogged paths:** each path is entrusted with about a second and a half of its own pace. A piece that is late (2 s) is sent again over a path with nothing new to carry.
- **Brakes:** at most 24 extra paths an hour for each device, longer and longer waits when they cannot be opened, closed after a few minutes without use. Either side can refuse. Permissions are checked again for every path.
- **Older versions** (0.3.0) do not know about it: the transfer goes on over one path.

**What it costs.** Each path crosses other relays, so a few more of them see that something is going through, though not who or what. All paths enter Tor from the same place. Tor's own study of using several paths (proposal 329) warns that this may help someone who watches both ends to match them. A registered device could already make us open paths by connecting again and again, so for that attack nothing new is given away. This is our reading, not a proof: an outside review should look at it. Whoever prefers discretion to speed uses `--paths 1`.

## The group's notebook
`crates/group` keeps a chat, or any short texts, on every device of a network, with no central computer. It sits on top of the library and adds no cryptography: Ed25519 signatures from the same keys, SHA-256 fingerprints.

- **One chain for each author.** Every page has a number, the fingerprint of the page before it and of its own content, and how far its author had read the others. A page cannot be changed, dropped or slipped in without it showing. The content is kept apart from its fingerprint, so one day it can be deleted without breaking the chain.
- **Passing it on.** Two devices that meet say how far they have got with each author, and send only what the other lacks, whoever wrote it. So a message arrives even if its author is off, as long as somebody got it.
- **Who enters** reads only what comes after its welcome, a page the owner signs. It shows that page to whoever has not heard of it yet. **Who leaves** gets nothing more; the owner signs up to which page its words are good.
- **Two stories.** Whoever signs two different pages with the same number leaves a proof anyone can check. Devices that notice pass the proof on, stop passing on that author's pages, and mark its words. It is not prevented, it is found out, and only when the people who were told different things meet, directly or through others.
- **Order.** By the authors' clocks, but an answer never comes before what its author had read. Everybody with the same pages sees the same order. A wrong clock can put a message in the wrong place.
- **Power cuts.** A page is on disk before anyone hears of it. Half a line at the end of the file is dropped at the next start.
- **Old copies.** After a start nothing is signed until another device is met, which first gives back our own lost pages. If that device lacks them too, putting back an old copy of the folder looks like telling two stories: that device has to be removed and invited again.

**Limits.** Two devices must be on together now and then. If a device leaves before the owner got its last messages, those stay marked as doubtful, or are lost. A message written before somebody entered, but which the owner had not seen yet, can reach the newcomer. The notebook is a file only the user can read, but it is not encrypted, like the keys. Everybody calls everybody: fine for about ten devices, not measured beyond four. Each author can fill 64 MB, then has to stop: nothing is deleted yet. Text only.

## Failures
| What happens | Effect |
|---|---|
| Tor blocked or down | We stop and say so. Never a direct connection |
| Owner off | The network works, without invites or removals |
| Owner lost | The recovery key names another one. Without it, start a new network |
| Service unreachable for 5 minutes | It restarts by itself |
| Path dies during a transfer | Noticed after about 15-20 s of silence. The stream carries on over a new link from the last byte received |
| Other device away for more than 150 s, or restarted | The stream fails, with an error and never as a normal end |

## What it protects and what it does not
**Protects:** contents, keeping strangers out, the IP address from other devices.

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
| Destinations outside Tor | 0 | 0 |

Version 0.4.0 reaches the typical speed only on files of about 20 MB or more, because the extra paths take a few seconds to open, and still misses the delay targets: that is the price of the full path defence.

## Out of scope for now
Hybrid mode, private IPs, Android, graphical interface, sending files, networks where Tor is blocked. Linux only, command line only. `start` has to stay open: the other commands talk to it.

## Still open
- Some paths are very slow from the start (about 3 in 84 stay under 0.06 MB/s). Big files now get help from other paths. Everything else stays on the slow one: we only leave a path when it goes silent. Leaving slow ones too would mean more paths, and a hostile relay could use that to push us towards others: to be studied first.
- In the first minute or two after an invite the new device may be unable to call the others, until Tor has spread the updated access list. They can call it, so the network works, but if that one link breaks there is a wait.
- A standalone program that needs no system libraries (musl) does not start on some systems: Arti fails to read the user list. Releases use the ordinary system libraries instead.
- Rebuilding the path every few minutes, as one study suggests: not even its authors measured the effect. Only as a separate experiment.
- Keys of old addresses stay in Arti's local keystore: they are not deleted.
- Stability of an Arti service running for hours: **not tested**. There is an automatic restart, but we do not know if it is enough.
- The invite and check number scheme: the first thing an outside review should look at.
- In Arti, authorised clients are announced as stable, but `arti-client` still lists them among its experimental features.
- Android: the same code builds, and in an Android 15 emulator it joined a network, used a service and offered one, over real Tor. **Not tested:** a real phone, a real app, screen off for hours, battery use.
- Devices on different connections, not tested.
- Name: trademarks and namesakes. `stray` is taken on crates.io.
