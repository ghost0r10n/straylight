# Straylight

**Take back the free network.**

Tor is thousands of computers lent by volunteers so that people can talk without being watched. Somewhere along the way it got a scary reputation, and most people never tried it.

We think it belongs in ordinary life. Straylight uses Tor for the most ordinary thing there is: reaching your own devices. Your home computer, your laptop, your mother's PC find each other wherever they are, and only the devices you invite can come in.

No ports open to the Internet. No company in the middle. No account, nothing to pay, nothing to change on your router.

**And we want Tor to grow.** Straylight works only because strangers lend their computers. So it is also an invitation: use the network for ordinary things, then [help carry it](#help-tor-grow). More relays, run by more different people, make it faster and harder to watch, for everyone.

[![Two computers sharing a notes app through Straylight](docs/film.jpg)](https://ghost0r10n.github.io/straylight/#film)

**[Watch it work, one minute](https://ghost0r10n.github.io/straylight/#film)** · [See the site](https://ghost0r10n.github.io/straylight/)

> **Test version.** No outside expert has reviewed its security yet. Do not rely on it for anything sensitive. Found a flaw? Read [SECURITY.md](SECURITY.md).

## What people do with it
- Look at the **photos** on the home computer while away.
- Use **your own server** without putting it on the Internet.
- **Help a parent** with their computer from far away.
- Share the **documents of a small office** among a few people.

## How it works, briefly
Your devices talk through Tor. Messages hop across several volunteers' computers around the world, and no single one of them knows who you are, who you talk to and what you say. On top of that, Straylight encrypts everything from one of your devices to the other.

If Tor does not work, Straylight stops. It never falls back to a direct connection.

Straylight collects no data at all.

## Why not just a VPN?
Because a VPN usually makes you choose: open a port to the Internet (at home or on a rented server), or trust a company to connect your devices. Here you do neither. Your devices only make outgoing connections to Tor, and the ports Straylight opens on your computer are on 127.0.0.1 only.

Also, your devices never learn each other's Internet address, nothing is reachable until you open it, and when you remove a device the others change address.

A VPN is the better choice if you need speed, video calls or fast games (Straylight carries TCP only), a phone app today (ours is still to be made), or something outside experts have already checked. And Straylight does not hide which sites you visit: it only connects your own devices.

## Install
Linux only for now, and you need to be comfortable with a terminal.

**Ready to use:** take the file for your computer from the [releases page](https://github.com/ghost0r10n/straylight/releases), unpack it and run `./stray`. It needs nothing else, on any common Linux since about 2018. GitHub builds it from this source; `SHA256SUMS` lets you check the download. The ARM version is built the same way but has not been tried yet.

**From source,** with Rust 1.92 or newer:
```
git clone https://github.com/ghost0r10n/straylight
cd straylight
cargo build --release        # the command ends up in target/release/stray
```

## Connect two devices
**1. On the home computer**, create the network and keep it running:
```
stray create home --name home-pc
stray start
```
You can choose a **password**: it will be needed to invite and remove devices. Then you are shown a **recovery key**: write it on paper. You need it if that computer breaks or you forget the password.

**2. Invite the laptop**, from another terminal on the home computer:
```
stray invite
```

**3. On the laptop**, type the code you were given:
```
stray join --name laptop
stray start
```
The same number appears on both screens. If it matches, confirm on the home computer.

**4. Use a service.** If the home computer runs a site or a program on port 8080:
```
stray expose 8080              # on the home computer
stray connect home-pc:8080     # on the laptop
```
Now the laptop finds it at `http://127.0.0.1:8080`. Right after an invite this can take a minute.

To open it to some devices only: `stray expose 8080 --to laptop`.

See who is there with `stray list`. Remove a device with `stray remove laptop`. Change the password, with the program stopped, with `stray password`.

## What it protects
- What your devices say to each other: nobody in between can read it.
- The door: whoever you did not invite stays out, even if they learn the address.
- Whoever you remove stays out: the other devices move to new addresses on their own, and the ones that device knew stop working.
- Your Internet address: Straylight does not tell it to your other devices.

## What it does not protect
- **It does not make you invisible.** Whoever runs your connection can see that you use Tor.
- **It is not for people who would be in danger if discovered.** There is research on how to trace, with time and means, someone who keeps a service running on Tor. We use the strongest defence Tor offers, but nobody can promise it is enough.
- **It does not fix an infected device**, and it does not defend you from someone you invited.
- **Web pages from your other devices** can reveal your Internet address to whoever runs them. Open them only if you trust that device.
- Other programs on your computer can use the services you opened with `connect`.
- A device that is off does not learn at once that another was removed. It finds out when it comes back, which can take a few minutes.
- Whatever a device already copied stays with it after you remove it.

**In some countries and on some networks Tor is blocked or forbidden.** Check before using it. This version cannot get around blocks.

## How fast it is
Fine for documents, photos, websites and terminals. Not for video or large backups: expect about half a megabyte per second at first, about one on files of 20 MB or more, and a delay of about one second. Big files travel over up to four Tor paths at once; `stray start --paths 1` keeps to a single one, slower and a bit more discreet. If a path breaks halfway, a download pauses and then carries on from where it was. The numbers are in [MEASUREMENTS.md](MEASUREMENTS.md).

## Help Tor grow
Everything Straylight does travels on bandwidth somebody donated. Do not waste it, and if it is useful to you, give some back:

- **From home:** [run Snowflake](https://community.torproject.org/relay/setup/snowflake/standalone/). It lends a little of your connection to people who live where Tor is blocked. No ports to open.
- **With a server:** [run a relay](https://community.torproject.org/relay/), one of the computers that carry everybody's traffic. The Tor Project advises against running an *exit* relay from home.
- **With neither:** [donate](https://donate.torproject.org/).

Whoever lends a connection shows its Internet address: relays are on a public list, and the people Snowflake helps can see yours. Use a different machine from the one that runs Straylight. Straylight never turns your computer into a relay by itself.

## See it running
A local page with two pretend devices on one computer, really connected through Tor:
```
cargo run --release -p demo      # then open http://127.0.0.1:7777
```
To open it from another device, add a port and this computer's address on your VPN: `cargo run --release -p demo -- 7777 ADDRESS`. Anyone who can reach that address can press the buttons.

A group chat with no central computer, among four pretend devices (an early trial, page in Italian): `cargo run --release -p chat`.

## For developers
The library is in `crates/straylight`, the command in `crates/stray`, the shared notebook for groups in `crates/group`. Choices and limits are in [DESIGN.md](DESIGN.md). What comes next is in [ROADMAP.md](ROADMAP.md).
```
nix-shell                      # or Rust 1.92+, pasta, tcpdump
cargo test                     # fast, without Tor
cargo clippy --workspace --all-targets
cargo build --release
STRAY=target/release/stray e2e/tor-test.sh /tmp/test    # the real thing, over Tor
```

Tor™ is a trademark of [The Tor Project](https://www.torproject.org/); all rights reserved. Straylight is an independent project: it is not endorsed or sponsored by, or affiliated with, The Tor Project.

Licence: MIT or Apache-2.0, at your choice.

*The name comes from the closed villa in William Gibson's "Neuromancer".*
