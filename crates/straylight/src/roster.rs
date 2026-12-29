//! The device list, signed by the owner. An older one never replaces a newer one. The recovery
//! key can only name a new owner, in a later epoch.
use crate::error::{Error, Result, user};
use crate::keys::{DeviceId, Key, Seed, Signed};
use data_encoding::BASE32_NOPAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

/// Arti's suggested limit for authorised clients, minus some margin.
pub(crate) const MAX_DEVICES: usize = 100;

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Device {
    pub name: String,
    pub id: DeviceId,
    pub discovery: Key,
    /// signs the device's own address
    pub sign: Key,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Mode {
    #[serde(rename = "tor-only")]
    TorOnly,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Genesis {
    name: String,
    mode: Mode,
    owner: Key,
    recovery: Key,
    created: u64,
}
#[derive(Serialize, Deserialize)]
struct Handover {
    network: String,
    epoch: u64,
    owner: Key,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Body {
    network: String,
    epoch: u64,
    version: u64,
    issued: u64,
    owner_device: DeviceId,
    /// when somebody was last removed (epoch, version)
    #[serde(default)]
    cut: (u64, u64),
    devices: Vec<Device>,
}

/// As sent and stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SignedRoster {
    genesis: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    handover: Option<Signed>,
    list: Signed,
}

/// Already verified.
#[derive(Clone, Debug)]
pub(crate) struct Roster {
    pub signed: SignedRoster,
    pub network: String,
    pub network_name: String,
    pub mode: Mode,
    pub epoch: u64,
    pub version: u64,
    pub issued: u64,
    pub owner_device: DeviceId,
    /// addresses older than this version must change
    pub cut: (u64, u64),
    pub devices: Vec<Device>,
    owner: Key,
    recovery: Key,
}

pub(crate) fn check_name(name: &str) -> Result<()> {
    let ok = (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-');
    if ok {
        Ok(())
    } else {
        user(format!(
            "“{}” cannot be used as a name: use plain lowercase letters, digits and dashes (32 at most)",
            name.escape_debug()
        ))
    }
}

impl SignedRoster {
    /// Checks everything from the birth of the network. `network`: `None` only while joining.
    pub fn verify(self, network: Option<&str>) -> Result<Roster> {
        let id = BASE32_NOPAD.encode(&Sha256::digest(
            [b"straylight/1/network\0", self.genesis.as_bytes()].concat(),
        ));
        if network.is_some_and(|n| n != id) {
            return Err(Error::Security("list from another network"));
        }
        let g: Genesis = serde_json::from_str(&self.genesis)?;
        check_name(&g.name)?;
        let (owner, epoch) = match &self.handover {
            None => (g.owner, 0),
            Some(h) => {
                let h: Handover = serde_json::from_str(h.verify(&g.recovery, "owner")?)?;
                if h.network != id || h.epoch == 0 {
                    return Err(Error::Security("invalid handover"));
                }
                (h.owner, h.epoch)
            }
        };
        let b: Body = serde_json::from_str(self.list.verify(&owner, "list")?)?;
        if b.network != id || b.epoch != epoch {
            return Err(Error::Security("inconsistent list"));
        }
        let (mut names, mut ids) = (HashSet::new(), HashSet::new());
        let (mut signs, mut discoveries) = (HashSet::new(), HashSet::new());
        for d in &b.devices {
            check_name(&d.name)?;
            let new = names.insert(&d.name) && ids.insert(d.id) && signs.insert(d.sign);
            // Tor refuses the same one twice: nobody could start any more
            if !new || !discoveries.insert(d.discovery) {
                return Err(Error::Security("invalid devices in the list"));
            }
        }
        if b.devices.len() > MAX_DEVICES || !ids.contains(&b.owner_device) {
            return Err(Error::Security("invalid devices in the list"));
        }
        Ok(Roster {
            network: id,
            network_name: g.name,
            mode: g.mode,
            epoch,
            version: b.version,
            issued: b.issued,
            owner_device: b.owner_device,
            cut: b.cut,
            devices: b.devices,
            owner,
            recovery: g.recovery,
            signed: self,
        })
    }
}

impl Roster {
    pub fn create(name: &str, first: Device, owner: &Seed, recovery: &Seed) -> Result<Self> {
        check_name(name)?;
        let genesis = serde_json::to_string(&Genesis {
            name: name.into(),
            mode: Mode::TorOnly,
            owner: owner.sign_public(),
            recovery: recovery.sign_public(),
            created: now(),
        })?;
        let network = BASE32_NOPAD.encode(&Sha256::digest(
            [b"straylight/1/network\0", genesis.as_bytes()].concat(),
        ));
        let body = Body {
            network,
            epoch: 0,
            version: 1,
            issued: now(),
            owner_device: first.id,
            cut: (0, 0),
            devices: vec![first],
        };
        let list = Signed::new(owner, "list", serde_json::to_string(&body)?);
        SignedRoster {
            genesis,
            handover: None,
            list,
        }
        .verify(None)
    }
    pub fn next(&self, devices: Vec<Device>, owner: &Seed) -> Result<Self> {
        if owner.sign_public() != self.owner {
            return user("this device is not the owner of the network");
        }
        let version = self.version + 1;
        let removed = self
            .devices
            .iter()
            .any(|d| !devices.iter().any(|n| n.id == d.id));
        let body = Body {
            network: self.network.clone(),
            epoch: self.epoch,
            version,
            issued: now(),
            owner_device: self.owner_device,
            cut: if removed {
                (self.epoch, version)
            } else {
                self.cut
            },
            devices,
        };
        let list = Signed::new(owner, "list", serde_json::to_string(&body)?);
        SignedRoster {
            list,
            ..self.signed.clone()
        }
        .verify(Some(&self.network))
    }
    pub fn recover(&self, recovery: &Seed, new_owner: &Seed, device: DeviceId) -> Result<Self> {
        if recovery.sign_public() != self.recovery {
            return user("this recovery key belongs to another network");
        }
        let epoch = self.epoch + 1;
        let h = Handover {
            network: self.network.clone(),
            epoch,
            owner: new_owner.sign_public(),
        };
        let body = Body {
            network: self.network.clone(),
            epoch,
            version: self.version + 1,
            issued: now(),
            owner_device: device,
            cut: self.cut,
            devices: self.devices.clone(),
        };
        SignedRoster {
            genesis: self.signed.genesis.clone(),
            handover: Some(Signed::new(recovery, "owner", serde_json::to_string(&h)?)),
            list: Signed::new(new_owner, "list", serde_json::to_string(&body)?),
        }
        .verify(Some(&self.network))
    }
    pub fn stamp(&self) -> (u64, u64) {
        (self.epoch, self.version)
    }
    pub fn device(&self, id: &DeviceId) -> Option<&Device> {
        self.devices.iter().find(|d| d.id == *id)
    }
    pub fn named(&self, name: &str) -> Result<&Device> {
        match self.devices.iter().find(|d| d.name == name) {
            Some(d) => Ok(d),
            None => user(format!(
                "there is no device called “{}” in the network",
                name.escape_debug()
            )),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::keys::DeviceKeys;

    pub fn device(name: &str, k: &DeviceKeys) -> Device {
        Device {
            name: name.into(),
            id: k.device.x25519_public(),
            discovery: k.discovery.x25519_public(),
            sign: k.sign.sign_public(),
        }
    }
    fn network() -> (Roster, Seed, Seed) {
        let (o, r) = (Seed::generate(), Seed::generate());
        (
            Roster::create("home", device("pc", &DeviceKeys::generate()), &o, &r).unwrap(),
            o,
            r,
        )
    }

    #[test]
    fn only_the_owner_can_change_the_list() {
        let (r, owner, _) = network();
        let b = device("laptop", &DeviceKeys::generate());
        let two = r
            .next(vec![r.devices[0].clone(), b.clone()], &owner)
            .unwrap();
        assert_eq!(two.stamp(), (0, 2));
        assert!(r.next(vec![b], &Seed::generate()).is_err());
    }
    /// A device chooses its own keys: copying one of another device must not break the network.
    #[test]
    fn no_key_appears_twice() {
        let (r, owner, _) = network();
        let pc = r.devices[0].clone();
        let with = |change: fn(&mut Device, &Device)| {
            let mut d = device("laptop", &DeviceKeys::generate());
            change(&mut d, &pc);
            r.next(vec![pc.clone(), d], &owner)
        };
        let good = with(|_, _| {}).unwrap();
        let keys: Vec<_> = good.devices.iter().map(|d| d.discovery).collect();
        assert!(crate::tor::config("x", &keys).is_ok());
        assert!(crate::tor::config("x", &[keys[0], keys[0]]).is_err());
        assert!(with(|d, pc| d.discovery = pc.discovery).is_err());
        assert!(with(|d, pc| d.sign = pc.sign).is_err());
        assert!(with(|d, pc| d.id = pc.id).is_err());
    }
    #[test]
    fn only_a_removal_asks_for_new_addresses() {
        let (r, owner, rec) = network();
        let b = device("laptop", &DeviceKeys::generate());
        let pc = r.devices[0].clone();
        let two = r.next(vec![pc.clone(), b], &owner).unwrap();
        assert_eq!(two.cut, (0, 0));
        let one = two.next(vec![pc.clone()], &owner).unwrap();
        assert_eq!(one.cut, one.stamp());
        assert_eq!(one.next(vec![pc.clone()], &owner).unwrap().cut, (0, 3));
        let new = Seed::generate();
        assert_eq!(one.recover(&rec, &new, pc.id).unwrap().cut, (0, 3));
    }
    #[test]
    fn tampering_is_rejected() {
        let (r, ..) = network();
        let json = serde_json::to_string(&r.signed).unwrap();
        for (from, to) in [
            ("version\\\":1", "version\\\":9"),
            ("name\\\":\\\"pc", "name\\\":\\\"xx"),
            ("tor-only", "hybrid"),
        ] {
            assert!(json.contains(from), "{from}");
            let bad: SignedRoster = serde_json::from_str(&json.replace(from, to)).unwrap();
            assert!(bad.verify(Some(&r.network)).is_err(), "{from}");
        }
        let (other, ..) = network();
        assert!(other.signed.verify(Some(&r.network)).is_err());
    }
    /// It ends up on terminals and web pages.
    #[test]
    fn a_strange_network_name_is_refused() {
        let (r, owner, _) = network();
        for name in ["\u{1b}[2J", "<img src=x>", "", "house"] {
            let mut g: Genesis = serde_json::from_str(&r.signed.genesis).unwrap();
            g.name = name.into();
            let genesis = serde_json::to_string(&g).unwrap();
            let mut b: Body = serde_json::from_str(&r.signed.list.body).unwrap();
            b.network = BASE32_NOPAD.encode(&Sha256::digest(
                [b"straylight/1/network\0", genesis.as_bytes()].concat(),
            ));
            let list = Signed::new(&owner, "list", serde_json::to_string(&b).unwrap());
            let signed = SignedRoster {
                genesis,
                handover: None,
                list,
            };
            assert_eq!(signed.verify(None).is_ok(), name == "house", "{name:?}");
        }
    }
    #[test]
    fn recovery_replaces_the_owner() {
        let (r, old, rec) = network();
        let new = Seed::generate();
        assert!(r.recover(&Seed::generate(), &new, r.owner_device).is_err());
        let r2 = r.recover(&rec, &new, r.owner_device).unwrap();
        assert!(r2.stamp() > r.next(r.devices.clone(), &old).unwrap().stamp());
        assert!(r2.next(r.devices.clone(), &old).is_err());
        assert!(r2.next(r.devices.clone(), &new).is_ok());
        // a former owner cannot fake the handover
        let mut forged = r2.signed.clone();
        forged.list = Signed::new(&old, "list", forged.list.body.clone());
        assert!(forged.verify(Some(&r.network)).is_err());
    }
    #[test]
    fn duplicate_or_bad_devices_are_rejected() {
        let (r, owner, _) = network();
        let pc = r.devices[0].clone();
        assert!(r.next(vec![pc.clone(), pc.clone()], &owner).is_err());
        assert!(r.next(vec![], &owner).is_err());
        let bad = Device {
            sign: pc.sign,
            ..device("b", &DeviceKeys::generate())
        };
        assert!(r.next(vec![pc, bad], &owner).is_err());
        for n in ["", "-a", "A", "a b", "è", "a\n", &"a".repeat(33)] {
            assert!(check_name(n).is_err(), "{n:?}");
        }
    }
}
