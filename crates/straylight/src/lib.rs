//! Straylight: private networks over Tor that only devices registered by the
//! owner can enter.
//!
//! This version has a single mode, **Tor only**: if Tor does not work, nothing
//! connects. There is no code for direct connections.
//!
//! Start with [`Node::create`] or [`Node::join`], then [`Node::start`].

mod address;
mod channel;
mod error;
mod invite;
mod keys;
mod link;
mod local;
mod node;
mod resume;
mod roster;
mod store;
mod tor;
mod transport;

pub use error::{Error, Result};
pub use keys::{DeviceId, Key, Pen, Signed};
pub use node::{
    Candidate, Changes, Device, DeviceStatus, Exposure, Forward, Incoming, Invitation,
    NetworkStatus, Node,
};
pub use resume::Stream;
