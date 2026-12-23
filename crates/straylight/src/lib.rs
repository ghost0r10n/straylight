//! Straylight: reti private sopra Tor in cui entrano solo i dispositivi
//! registrati dal proprietario.
//!
//! In questa versione esiste solo la modalita' **Solo Tor**: se Tor non va,
//! non ci si collega. Non c'e' codice per collegamenti diretti.
//!
//! Si parte da [`Node::create`] o [`Node::join`], poi [`Node::start`].

mod address;
mod channel;
mod error;
mod invite;
mod keys;
mod link;
mod local;
mod node;
mod roster;
mod store;
mod tor;
mod transport;

pub use error::{Error, Result};
pub use keys::DeviceId;
pub use link::Stream;
pub use node::{Candidate, DeviceStatus, Exposure, Forward, Invitation, NetworkStatus, Node};
