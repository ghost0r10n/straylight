# Security

Straylight is a test version. **No outside expert has reviewed it yet**: do not use it for anything sensitive, nor if being discovered would put you in danger.

## Found a flaw?
Do not open a public issue. Use **Security → Report a vulnerability** on this GitHub page: only the maintainers can read it.

If the button is missing, open a public issue that only asks for a contact, without details.

Never attach keys, invite codes, recovery keys or .onion addresses.

## Where to start looking
- Invite and check number: `crates/straylight/src/invite.rs`
- Signed list and addresses: `roster.rs`, `address.rs`
- Encrypted channel: `channel.rs`
- Owner password: `keys.rs`

Choices and known limits are in [DESIGN.md](DESIGN.md).
