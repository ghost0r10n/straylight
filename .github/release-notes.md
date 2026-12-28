**Beta.** It is here to be tried: if you want the version tried for longer, take 0.4.0. No outside expert has reviewed its security yet.

**New in beta.2, all from a private review of beta.1 by [DrTtnk](https://github.com/DrTtnk). Thank you!**
- the new device asks its own user too whether the numbers match, and saves nothing before the yes. Until now a thief of the invite code who answered first could pull it into another network. **Scripts that use `stray join` must now answer `y`**
- a network whose name holds strange characters is refused
- a hostile invited device can no longer make another one use a lot of memory with tiny pieces
- the README says clearly when a removed device can still get in

It works together with beta.1: update both sides, because each protects only itself.

New since 0.4.0:
- invites that survive a dropped line, and are ready sooner
- `stray autostart`: the network comes back by itself when the computer turns on
- names instead of port numbers, and https on a domain of your own (`stray domain`)
- a direct connection, without Tor, only if you ask for it on both devices: each learns the other's Internet address
- a faster return after a network cut, and less work for the processor
- `stray list --json`, for other programs

It works together with 0.4. How to install it and connect two devices is in the README. Found a problem? Open an issue, without invite codes, keys or .onion addresses.
