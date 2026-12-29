# Security

Straylight is a test version. **No outside expert has reviewed it yet**: do not use it for anything sensitive, nor if being discovered would put you in danger.

## Found a flaw?
Do not open a public issue. Use **Security → Report a vulnerability** on this GitHub page: only the maintainers can read it.

If the button is missing, open a public issue that only asks for a contact, without details.

Never attach keys, invite codes, recovery keys or .onion addresses.

## Where to start looking
- Invite and check number: `crates/straylight/src/invite.rs`, and `node/join.rs` for who calls whom
- Signed list and addresses: `roster.rs`, `address.rs`; how changes spread and take effect: `node/list.rs`
- Encrypted channel: `channel.rs`
- Who may use a service: `node/streams.rs`
- Owner password: `keys.rs`
- Web pages by name, certificate and small DNS: `names.rs`, and `node/web.rs`
- Direct connections, the only code that talks outside Tor: `direct.rs`; who may use it: `node/meet.rs`

Who may attack and what we defend is in [THREAT-MODEL.md](THREAT-MODEL.md), choices and known limits are in [DESIGN.md](DESIGN.md).
