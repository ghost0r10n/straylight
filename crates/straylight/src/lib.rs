//! Straylight: private networks over Tor that only invited devices can enter.
//!
//! Everything goes through **Tor only**: if Tor does not work, nothing connects. The one
//! exception is [`Node::allow_direct`]: off by default, asked for on both devices at every start,
//! and each learns the other's IP address.
//!
//! Start with [`Node::create`] or [`Node::join`], then [`Node::start`].

mod address;
mod channel;
mod direct;
mod error;
mod invite;
mod keys;
mod link;
mod local;
mod names;
mod node;
mod resume;
mod roster;
mod store;
mod tor;
mod transport;

pub use error::{Error, Result};
pub use keys::DeviceId;
pub use names::Names;
pub use node::{
    Candidate, DeviceStatus, DirectState, Exposure, Forward, Invitation, Joining, NetworkStatus,
    Node, SavedNetwork,
};
pub use resume::Stream;
