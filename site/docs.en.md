# The guide

From nothing to your first open app, and then the rest. You need Linux and a terminal.

> **Test version.** No outside expert has reviewed its security yet. Do not rely on it for anything sensitive.

## {install} Install

Take the file for your computer from the [releases page](https://github.com/ghost0r10n/straylight/releases): `x86_64` for most PCs, `aarch64` for ARM. Then, in the folder where it was saved:

```
tar -xf stray-*-linux-*.tar.gz
sudo install stray-*-linux-*/stray /usr/local/bin/stray
stray --version
```

Do this on both devices. It needs nothing else, on any common Linux since about 2018. The ARM version has not been tried yet.

Without administrator rights, skip the second line and write `./stray` from the unpacked folder wherever you read `stray`.

To check the download, `SHA256SUMS` is on the same page. To build it yourself, with Rust 1.92 or newer:

```
git clone https://github.com/ghost0r10n/straylight
cd straylight
cargo build --release
```

The program ends up in `target/release/stray`.

To update, do the same with the new file, then stop and start Straylight. Your networks stay.

## {connect} Connect two devices

The names are examples: choose your own, with lowercase letters, digits and dashes.

**1. On the home computer**, create the network and keep it running:

```
stray create home --name home-pc
stray start
```

You can choose a password: it will be needed to invite and remove devices. Then you see the **recovery key**, only once. Write it on paper.

**2. In another terminal on the home computer**, make an invite:

```
stray invite
```

**3. On the laptop**, type the code when it asks:

```
stray join --name laptop
```

**4. The same number appears on both screens.** Compare them, then answer `y` on both. If they differ, answer `n`: somebody else has the code.

**5. Still on the laptop**, turn the network on:

```
stray start
```

The code works once, for ten minutes. It is a secret: give it only to whoever you want in.

## {services} Open a service

Anything that answers on a TCP port will do. If you have nothing yet, go into a folder on the home computer and leave this running:

```
python3 -m http.server 8080 --bind 127.0.0.1
```

On the home computer, open it to your devices, or only to some:

```
stray expose 8080
stray expose 8080 --to laptop
```

On the laptop, connect to it and give it a name:

```
stray connect home-pc:8080 --as photos
```

Now open the address it shows in the browser, usually `http://photos.home.localhost:7777`. Programs that are not browsers use `127.0.0.1:8080`. If that port was taken, the command tells you which one it chose.

To choose the port yourself:

```
stray connect home-pc:8080 --port 9000
```

To close, on the laptop and on the home computer:

```
stray connect home-pc:8080 --close
stray expose 8080 --close
```

> A web page from another device can reveal your Internet address to whoever runs it. Open it only if you trust that device.

## {devices} See and remove devices

```
stray list
```

It shows who is connected, what is open and the exact addresses. Other programs can read `stray list --json`.

To remove a device, from the owner’s computer:

```
stray remove laptop
```

Its connections close at once and the others move to new addresses. What it already copied stays with it.

> A device that was off cannot know. After a removal, turn your devices on one at a time while the owner’s is on.

## {networks} More than one network

Each network has its own keys, addresses and devices. Create or join another in the same way, then see them all:

```
stray networks
```

With more than one, say which you mean:

```
stray start -n office
stray invite -n office
```

If two have the same name, the second becomes `home-2`, on this computer only.

To take a network off this computer, with its keys:

```
stray delete office
```

It asks you to write its name, and it cannot be undone. If somebody else owns that network, ask them to remove your device too.

## {autostart} Start with the computer

`stray start` lasts as long as its terminal. To have the network come back by itself, stop it with Ctrl-C and run, on Linux with systemd:

```
stray autostart
```

If your system wants an administrator, it tells you what to run. Do it again after updating or moving the program. To go back:

```
stray autostart --off
```

## {names} Your own names, with https

On Linux with systemd-resolved, addresses can lose the port number and gain the padlock:

```
stray domain
```

It makes a certificate, adds it to Chromium and Firefox, and prints one line to run once as administrator. Then the page is at `https://photos.home.internal`.

- The certificate and its key never leave this computer, and are only good for these names.
- If your browser has its own “secure DNS”, turn it off or exclude your domain.
- One network for each computer.
- It needs `certutil`: the package is called `libnss3-tools`, `nss-tools` or `nss.tools`.

To go back:

```
stray domain --remove
```

## {speed} Speed

Over Tor, expect about half a megabyte per second and a delay of about one second. Fine for documents, photos, websites and terminals. Not for video or large backups.

### Big files, about twice as fast
Straylight can use up to four Tor paths at once for big files. Start it this way on **both** devices, or nothing changes:

```
stray start --paths 4
```

If it starts with the computer:

```
stray autostart --paths 4
```

> This is your choice. More paths take more of the bandwidth volunteers lend, and some relays may slow you down or refuse you. With one path, as usual, you use Tor like anybody else, and are a bit more discreet.

### Without Tor, only if you ask

Two devices that trust each other can also talk **directly, without Tor**. Ask for it on both, naming the other. On the home computer:

```
stray start --direct laptop
```

On the laptop:

```
stray start --direct home-pc
```

If the networks allow it, `stray list` says `DIRECT`. If not, everything stays on Tor.

**What you give up, with that device only:** each learns the other’s Internet address, for good, and whoever runs your connection can see that you talk to each other. To go back, start without `--direct`: it is Tor only again.

If it starts with the computer, ask once and it holds every time:

```
stray autostart --direct laptop
```

It also holds for a new device that joins with that name. To go back, run `stray autostart` again without `--direct`.

## {recovery} Password and recovery key

To set, change or remove the password, stop the program and run:

```
stray password
```

**Lost the password, or the owner’s computer?** On a device that is still in the network, with the program stopped:

```
stray recover
```

It asks for the recovery key and makes that device the new owner. Then start it, and remove the lost one.

Whoever has the recovery key can take over the network. Give it to nobody.

## {limits} What it does not protect

- **It does not make you invisible.** Whoever runs your connection can see that you use Tor.
- **It is not for people who would be in danger if discovered.** There is research on how to trace, with time and means, someone who keeps a service running on Tor.
- **It does not fix an infected device**, and it does not defend you from someone you invited.
- **Other programs on your computer** can use the services you opened with `connect`. Keep a login on what matters.
- **In some countries and on some networks Tor is blocked or forbidden.** Check first. This version cannot get around blocks.

The full list, for those who want the details, is in the [threat model](https://github.com/ghost0r10n/straylight/blob/main/THREAT-MODEL.md), in English.

## {trouble} When something does not work

### “Straylight is not running”
Run `stray start` in another terminal and leave it open, or use `stray autostart`.

### “Straylight is already running with this folder”
It is already on, maybe by itself. Stop it with Ctrl-C in its terminal. If it starts by itself, the message tells you how to stop it.

### “which network? Add --network NAME”
This computer has more than one. Add `-n` and the name, for example `stray list -n home`.

### The laptop keeps looking for the other device
Usually it takes seconds, sometimes a few minutes. Check that `stray start` and `stray invite` are still running at home. After ten minutes the code expires: make a new one.

### The numbers are different
Answer `n` on both and make a new invite. Nobody got in.

### The page does not open
1. Right after an invite, wait a minute.
2. Run `stray list` on both: is the other device connected? Is the port open to this one?
3. On the home computer, does the page open at `http://127.0.0.1:8080`? If not, the trouble is in the app, not in Straylight.

### “Tor cannot be reached”
Check the Internet connection and the computer’s clock: Tor needs the right time. Some networks block Tor. Straylight waits and tries again, and never takes another road.

### Something else
Tell us on [GitHub](https://github.com/ghost0r10n/straylight/issues). Never paste invite codes or recovery keys. If it is a security flaw, read [SECURITY.md](https://github.com/ghost0r10n/straylight/blob/main/SECURITY.md) first.

## {commands} All the commands

| Command | What it does |
|---|---|
| `stray create NETWORK --name DEVICE` | Creates a network. This device is its owner |
| `stray start` | Keeps this device on. Ctrl-C stops it |
| `stray start --paths 4` | Uses up to four Tor paths for big files, if the other device does too. Also for `autostart` |
| `stray start --direct NAMES` | Allows a direct connection with these devices. Also for `autostart` |
| `stray autostart` | Starts with the computer. `--off` to stop |
| `stray invite` | Makes an invite code |
| `stray join --name DEVICE` | Enters a network with a code |
| `stray list` | Shows devices and services. `--json` for other programs |
| `stray remove DEVICE` | Removes a device |
| `stray expose PORT` | Opens a service to your devices. `--to NAMES` for some, `--close` to stop |
| `stray connect DEVICE:PORT` | Reaches a service. `--as NAME`, `--port PORT`, `--close` |
| `stray domain` | Names with https. `--remove` to go back |
| `stray networks` | Shows the networks on this computer. `--json` for other programs |
| `stray delete NETWORK` | Deletes a network from this computer |
| `stray password` | Sets, changes or removes the password |
| `stray recover` | Makes this device the owner, with the recovery key |

`-n NAME` chooses the network, in every command except `create` and `join`. `--folder FOLDER` uses a network kept somewhere else. `stray COMMAND --help` says more.

**Building an app?** The library, the design and the measurements are on [GitHub](https://github.com/ghost0r10n/straylight#for-developers).
