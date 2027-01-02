**Test version.** No outside expert has reviewed its security yet: do not rely on it for anything sensitive.

**[The guide](https://ghost0r10n.github.io/straylight/docs/)** says how to install it, connect two devices and fix common problems. Also [in italiano](https://ghost0r10n.github.io/straylight/it/docs/) and [en español](https://ghost0r10n.github.io/straylight/es/docs/).

**New in 0.5.2**
- `stray autostart --direct NAME` allows the direct connection every time the computer starts. Without `--direct` it stays on Tor only, as before.
- `stray list` says how the direct connection is going: trying, not allowed by the other one, stopped by the networks in between, open.
- It is tried as soon as you allow it, no longer up to ten minutes later, and a file already on its way moves over too.
- Two devices that called each other at the same moment could both hang up.

**Fixed in 0.5.1**
- `stray start --direct NAME` refused to start when that device was no longer in the network, and everything stayed off. Now the network starts anyway, over Tor, and says so. If a device joins with that name, the direct connection is allowed without starting again.

**New since 0.4.0**
- **Start with the computer:** `stray autostart` brings the network back by itself.
- **Names instead of port numbers,** and https on a domain of your own with `stray domain`.
- **Several networks on one computer:** `stray networks` shows them, `-n NAME` chooses one, `stray delete` takes one away.
- **Steadier invites:** they survive a dropped line, are ready sooner, and show a QR code.
- **A direct connection, without Tor, only if you ask for it on both devices:** each learns the other's Internet address.
- A faster return after a network cut, and less work for the processor.
- A clearer look in the terminal, and `stray list --json` for other programs.
- Two locked-down devices in Docker, to try it on one computer.

**What changes for you**
- **One Tor path for everything, unless you ask for more.** 0.4.0 used up to four for big files, which takes more from the volunteers. To have that speed back, start both devices with `--paths 4`.
- **Both sides confirm the check number,** and nothing is saved before the yes. Scripts that use `stray join` must now answer `y`.

**Security: update every device**
- An invited device that joined with a copy of another one's Tor key could stop Straylight from starting on the owner's computer.
- One device could open links without limit: now at most 16.
- With a slow disk, the last connection of a removed device closed only once the new list was saved: now it closes at once.

Who may attack and what we defend is in [THREAT-MODEL.md](https://github.com/ghost0r10n/straylight/blob/main/THREAT-MODEL.md). Thanks to [DrTtnk](https://github.com/DrTtnk) for the Docker setup and for the review of the first beta.

It works together with 0.5.1, 0.5.0, 0.4 and the betas. The ARM file is built in the same way but has not been tried yet. Found a problem? Open an issue, without invite codes, keys or .onion addresses.
