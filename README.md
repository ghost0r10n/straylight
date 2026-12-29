<h1><picture><source media="(prefers-color-scheme: dark)" srcset="docs/logo-dark.svg"><img src="docs/logo.svg" alt="Straylight" height="64"></picture></h1>

> **This is a beta: 0.5.0-beta.3.** If you want the version tried for longer, take 0.4.0.

**Your own private network. No company in the middle.**

Take back the free network.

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

If Tor does not work, Straylight stops. It never falls back to a direct connection by itself.

Straylight collects no data at all.

## Why not just a VPN?
Because a VPN usually makes you choose: open a port to the Internet (at home or on a rented server), or trust a company to connect your devices. Here you do neither. Your devices only make outgoing connections to Tor, and the ports Straylight opens on your computer are on 127.0.0.1 only.

Also, your devices never learn each other's Internet address, nothing is reachable until you open it, and when you remove a device the others change address.

A VPN is the better choice if you need speed, video calls or fast games (Straylight carries TCP only), a phone app today (ours is still to be made), or something outside experts have already checked. And Straylight does not hide which sites you visit: it only connects your own devices.

## Install
Linux only for now, and you need to be comfortable with a terminal.

**Ready to use:** take the file for your computer from the [releases page](https://github.com/ghost0r10n/straylight/releases): `x86_64` for most PCs, `aarch64` for ARM. Then, in the folder where it was saved:
```
tar -xf stray-*-linux-*.tar.gz
sudo install stray-*-linux-*/stray /usr/local/bin/stray
stray --version
```
Do this on both devices. It needs nothing else, on any common Linux since about 2018. Without administrator rights, skip the second line and write `./stray` from the unpacked folder wherever you read `stray`. GitHub builds these files from this source; `SHA256SUMS` lets you check the download. The ARM version is built the same way but has not been tried yet.

**From source,** with Rust 1.92 or newer:
```
git clone -b 0.5.0 https://github.com/ghost0r10n/straylight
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
The same number appears on both screens. Compare them, then answer `y` on both. If they differ, answer `n`: somebody else has the code.

**4. Use a service.** If you have nothing to share yet, open another terminal on the home computer, go into a folder you want to see from the laptop, and leave this running:
```
python3 -m http.server 8080 --bind 127.0.0.1
```
Any site or program on a port works the same way. Here it is 8080:
```
stray expose 8080              # on the home computer
stray connect home-pc:8080 --as photos     # on the laptop
```
Now the laptop finds it at `http://photos.home.localhost:7777`, or at `127.0.0.1:8080` for programs that are not browsers. The name is yours: only this computer knows it. `stray list` shows the exact addresses. Right after an invite this can take a minute.

To open it to some devices only: `stray expose 8080 --to laptop`.

See who is there with `stray list`; other programs can read `stray list --json`. Remove a device with `stray remove laptop`. Change the password, with the program stopped, with `stray password`.

## More than one network
Each network lives on its own: other keys, other addresses, other devices. Create or join another one in the same way, and see them all with:
```
stray networks
```
With more than one, say which you mean by adding `-n` and its name: `stray start -n office`, `stray invite -n office`. Straylight never guesses. If two have the same name, the second one becomes `home-2`, on this computer only.

`stray delete office` takes a network off this computer, with its keys, after asking you to write its name. It cannot be undone. To leave a network that somebody else owns, ask the owner to remove your device too.

## Leave it running
`stray start` lasts as long as its terminal. To have the network come back by itself every time the computer turns on, stop it with Ctrl-C and run this, on Linux with systemd:
```
stray autostart                # to go back: stray autostart --off
```
No administrator needed on most systems; if yours wants one, the command tells you what to run. Run it again after updating or moving the program. It always starts over Tor only: a [direct connection](#faster-without-tor-only-if-you-ask) must be asked for each time.

## Your own names, with https
On Linux with systemd-resolved, addresses can lose the port number and gain the padlock:
```
stray domain                   # or: stray domain home.internal
```
Now the page is at `https://photos.home.internal`. The command makes a certificate, adds it to Chromium and Firefox (it needs `certutil`), and prints one line to run once as administrator. No domain to buy, no company that issues certificates, no list of your names published anywhere.

- The certificate is made on this computer and its key never leaves it. It is only good for names under your domain: with the key, nobody could pretend to be your bank.
- Questions about your names stay on this computer, even when Straylight is off. The exception is a browser with its own “secure DNS”: turn that off, or exclude your domain.
- One network for each computer. On NixOS the administrator's part lasts until the next restart.
- `stray domain --remove` goes back.

## What it protects
- What your devices say to each other: nobody in between can read it.
- The door: whoever you did not invite stays out, even if they learn the address.
- Whoever you remove stays out: the other devices move to new addresses on their own, and the ones that device knew stop working.
- Your Internet address: Straylight does not tell it to your other devices, unless you choose a [direct connection](#faster-without-tor-only-if-you-ask) with one of them.

## What it does not protect
- **It does not make you invisible.** Whoever runs your connection can see that you use Tor.
- **It is not for people who would be in danger if discovered.** There is research on how to trace, with time and means, someone who keeps a service running on Tor. We use the strongest defence Tor offers, but nobody can promise it is enough.
- **It does not fix an infected device**, and it does not defend you from someone you invited.
- **Web pages from your other devices** can reveal your Internet address to whoever runs them. Open them only if you trust that device.
- Other programs on your computer can use the services you opened with `connect`. A hostile website open in your browser can try to reach them too: names like `photos.home.localhost` turn away a site that pretends to be this computer, plain ports like `127.0.0.1:8080` do not. Keep a login on what matters.
- A device that is off when you remove another cannot know. When it comes back it asks the others, but **as long as it finds none that knows, the removed device can still get in there**. After a removal, turn your devices on one at a time while the owner’s is on. `stray list` shows how old the list is.
- Whatever a device already copied stays with it after you remove it.

**In some countries and on some networks Tor is blocked or forbidden.** Check before using it. This version cannot get around blocks.

## How fast it is
Fine for documents, photos, websites and terminals. Not for video or large backups: expect about half a megabyte per second at first, about one on files of 20 MB or more, and a delay of about one second. Big files travel over up to four Tor paths at once; `stray start --paths 1` keeps to a single one, slower and a bit more discreet. If a path breaks halfway, a download pauses and then carries on from where it was. The numbers are in [MEASUREMENTS.md](MEASUREMENTS.md).

## Faster, without Tor: only if you ask
Two devices that trust each other can talk directly. It is off, and it stays off unless you ask for it **on both**, naming the other one:
```
stray start --direct laptop      # on the home computer
stray start --direct home-pc     # on the laptop
```
They still find and recognise each other through Tor. Then they switch, if the networks allow it, and `stray list` says `DIRECT`. No ports to open on the router, no company in between, and the contents stay encrypted in the same way.

**What you give up, with that device only:**
- each of the two learns the Internet address of the other, and removing it later does not make it forget;
- whoever runs your connection can see that the two talk to each other, when and how much.

It works inside the same home, and between two homes when both have IPv6 or when both routers keep port numbers as they are, as many do. On mobile networks it rarely works. Otherwise it stays on Tor, at the usual speed. If the direct connection drops, transfers go on over Tor. If Tor does not work, the direct one closes too. It is not remembered: start without `--direct` and everything goes through Tor again.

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

## Two devices in Docker
One computer is enough to try it: two locked-down containers that can reach each other only through Tor.
```
cd docker
bash check.sh && python3 link.py
```
What it needs and what it proves is in [docker/README.md](docker/README.md).

## For developers
The library is in `crates/straylight`, the command in `crates/stray`. Choices and limits are in [DESIGN.md](DESIGN.md). What comes next is in [ROADMAP.md](ROADMAP.md). It carries one corrected line of Arti: see [vendor](vendor/README.md).
```
nix-shell                      # or Rust 1.92+, pasta, tcpdump
cargo test                     # fast, without Tor
cargo clippy --workspace --all-targets
cargo build --release
STRAY=target/release/stray e2e/tor-test.sh /tmp/test    # the real thing, over Tor
STRAY=target/release/stray e2e/direct-test.sh /tmp/test2 # direct connections (KIND=4: IPv4)
```

Tor™ is a trademark of [The Tor Project](https://www.torproject.org/); all rights reserved. Straylight is an independent project: it is not endorsed or sponsored by, or affiliated with, The Tor Project.

Licence: MIT or Apache-2.0, at your choice.

*The name comes from the closed villa in William Gibson's "Neuromancer".*
