**Beta.** It is here to be tried: if you want the version tried for longer, take 0.4.0. No outside expert has reviewed its security yet: do not rely on it for anything sensitive.

**New in beta.3:**
- several networks on one computer: `stray networks` shows them, `-n NAME` chooses one, `stray delete` takes one away
- a clearer look in the terminal, and an invite QR code that can be read on dark screens too; scripts still get plain text

New since 0.4.0:
- **one Tor path for everything, unless you ask for more.** 0.4.0 used up to four for big files, which takes more from the volunteers. To have that speed back, start both devices with `--paths 4`; `stray autostart` takes it too
- invites that survive a dropped line, and are ready sooner
- both sides confirm the check number, and nothing is saved before the yes. **Scripts that use `stray join` must now answer `y`**
- `stray autostart`: the network comes back by itself when the computer turns on
- names instead of port numbers, and https on a domain of your own (`stray domain`)
- a direct connection, without Tor, only if you ask for it on both devices: each learns the other's Internet address
- a faster return after a network cut, and less work for the processor
- `stray list --json`, for other programs
- two locked-down devices in Docker, to try it on one computer

**Fixed since beta.2, update every device:**
- an invited device that joined with a copy of another one's Tor key could stop Straylight from starting on the owner's computer
- one device could open links without limit: now at most 16
- with a slow disk, the last connection of a removed device closed only once the new list was saved: now it closes at once

Thanks to [DrTtnk](https://github.com/DrTtnk) for the Docker setup and for the review of beta.1. Who may attack and what we defend is now written in THREAT-MODEL.md.

It works together with 0.4 and with the betas. How to install it and connect two devices is in the README. Found a problem? Open an issue, without invite codes, keys or .onion addresses.
