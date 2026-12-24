# Roadmap

The aim: private networks anyone can use, and a bigger Tor to carry them.

What comes next, in order. There are no dates: a step is finished when its check passes.

## 1. Publish what is here
Video, version 0.3.0, ready-made files.
**Done when** a stranger can download it and connect two devices with only the instructions.

## 2. Make it solid
- Deal with the few Tor paths that are very slow from the start. Done for big files, which now use up to four paths; still to do for the rest.
- Long runs: days without stopping, networks that drop, computers that restart.
- A real Android phone, battery included. So far it has only run in an emulator.

**Done when** it runs for a week without anyone touching it.

## 3. A group that lives on its own
- "I'm here": whoever joins becomes known to the whole group.
- Encrypted copies on several devices, so an app carries on when one of them is switched off.
- Join with a phrase, besides the QR and the code.

Started: a signed notebook that every device keeps a copy of (`crates/group`), tried with four pretend devices over real Tor. Encrypting the copies on disk, photos, and the phrase are still to do.

**Done when** any one device can be switched off and the others carry on.

## 4. The first app: a group chat for Android
One person creates the group, the others join with a QR or a phrase. Messages and photos stay encrypted on the phones.
**Done when** a few friends have used it for two weeks.

## 5. A review by outsiders
Independent experts check the design and the code, and we fix what they find.
**Done when** the serious problems are closed. Until then, every version is a test version.

## 6. Open it to everyone
A stable version, and an app anyone can install.

## Maybe later
Chats between people in different groups, introductions between friends, iPhone, a public site kept separate from the private network.

## Not planned
A worldwide list of users. Connections outside Tor. Statistics of any kind.
