//! The devices' .onion addresses.
//!
//! Each device picks and signs its own; the others pass it along together with
//! the device list. When someone is removed, everybody changes address: the ones
//! the removed device knew stop working.
use crate::error::{Error, Result};
use crate::keys::{DeviceId, Key, Seed, Signed};
use crate::roster::{SignedRoster, now};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const PURPOSE: &str = "address";
/// The old address stays up until everyone has the new one, at most for this long.
const OLD_FOR: u64 = 30 * 60;

/// Signed addresses, as they travel and as they are stored on disk.
pub(crate) type Signatures = BTreeMap<DeviceId, Signed>;

/// What two devices exchange to stay up to date.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct News {
    pub roster: SignedRoster,
    pub addresses: Signatures,
}

#[derive(Serialize, Deserialize)]
struct Body {
    seq: u64,
    onion: String,
}
/// An address that has already been verified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Address {
    pub seq: u64,
    pub onion: String,
    pub signed: Signed,
}
impl Address {
    pub fn check(signed: Signed, by: &Key) -> Result<Self> {
        let b: Body = serde_json::from_str(signed.verify(by, PURPOSE)?)?;
        if b.onion.len() != 62 || !b.onion.ends_with(".onion") {
            return Err(Error::Security("not an .onion address"));
        }
        Ok(Self {
            seq: b.seq,
            onion: b.onion,
            signed,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Old {
    onion: Seed,
    until: u64,
}
/// This device's own address, with its secret keys.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Mine {
    onion: Seed,
    pub seq: u64,
    /// version of the device list when it was chosen
    since: (u64, u64),
    old: Vec<Old>,
}
impl Mine {
    pub fn new(since: (u64, u64)) -> Self {
        Self {
            onion: Seed::generate(),
            seq: 1,
            since,
            old: vec![],
        }
    }
    pub fn since(self, since: (u64, u64)) -> Self {
        Self { since, ..self }
    }
    pub fn is_older_than(&self, cut: (u64, u64)) -> bool {
        self.since < cut
    }
    /// A new address, picked at random: knowing the old one does not help to find it.
    pub fn renewed(&self, since: (u64, u64)) -> Self {
        let mut old = self.old.clone();
        old.push(Old {
            onion: self.onion.clone(),
            until: now() + OLD_FOR,
        });
        Self {
            seq: self.seq.saturating_add(1),
            old,
            ..Self::new(since)
        }
    }
    /// Same address, higher number: needed when the others already have a newer one.
    pub fn after(&self, seq: u64) -> Self {
        Self {
            seq: seq.saturating_add(1),
            ..self.clone()
        }
    }
    /// Without the old addresses nobody needs any more; `None` if nothing changes.
    pub fn tidy(&self, everyone_knows: bool) -> Option<Self> {
        let mut m = self.clone();
        m.old.retain(|o| !everyone_knows && o.until > now());
        (m.old.len() != self.old.len()).then_some(m)
    }
    pub fn signed(&self, by: &Seed) -> Result<Address> {
        let body = serde_json::to_string(&Body {
            seq: self.seq,
            onion: self.onion.onion(),
        })?;
        Address::check(Signed::new(by, PURPOSE, body), &by.sign_public())
    }
    /// Every address we must still answer on.
    pub fn listening(&self) -> impl Iterator<Item = &Seed> {
        std::iter::once(&self.onion).chain(self.old.iter().map(|o| &o.onion))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_device_signs_its_address() {
        let (a, b) = (Seed::generate(), Seed::generate());
        let x = Mine::new((0, 1)).signed(&a).unwrap();
        assert!(Address::check(x.signed.clone(), &a.sign_public()).is_ok());
        assert!(Address::check(x.signed, &b.sign_public()).is_err());
        let body = r#"{"seq":1,"onion":"example.com"}"#.into();
        assert!(Address::check(Signed::new(&a, PURPOSE, body), &a.sign_public()).is_err());
    }
    #[test]
    fn a_new_address_is_unrelated_and_the_old_one_ends() {
        let m = Mine::new((0, 1));
        assert!(m.is_older_than((0, 2)) && m.is_older_than((1, 0)));
        let n = m.renewed((0, 2));
        assert!(!n.is_older_than((0, 2)));
        assert_ne!(n.onion.bytes(), m.onion.bytes());
        assert_eq!((n.seq, n.listening().count()), (2, 2));
        assert!(n.tidy(false).is_none());
        assert_eq!(n.tidy(true).unwrap().listening().count(), 1);
        let mut late = n;
        late.old[0].until = now();
        assert_eq!(late.tidy(false).unwrap().listening().count(), 1);
    }
}
