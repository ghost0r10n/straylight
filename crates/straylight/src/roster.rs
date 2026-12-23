//! L'elenco dei dispositivi, firmato dal proprietario.
//!
//! Un elenco piu' vecchio non sostituisce mai uno piu' nuovo. La chiave di
//! recupero serve solo a nominare un nuovo proprietario, in un'epoca successiva.
use crate::error::{Error, Result, user};
use crate::keys::{DeviceId, Key, Seed, Signed};
use data_encoding::BASE32_NOPAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

/// Limite consigliato da Arti per i client autorizzati, meno un margine.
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
    /// con questa chiave il dispositivo firma il proprio indirizzo
    pub sign: Key,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Mode {
    #[serde(rename = "solo-tor")]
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
    /// quando e' stato tolto qualcuno l'ultima volta (epoca, versione)
    #[serde(default)]
    cut: (u64, u64),
    devices: Vec<Device>,
}

/// Cio' che viaggia tra i dispositivi e resta su disco.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SignedRoster {
    genesis: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    handover: Option<Signed>,
    list: Signed,
}

/// Un elenco gia' verificato.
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
    /// chi ha un indirizzo piu' vecchio di questa versione deve cambiarlo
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
            "il nome «{}» non va bene: usa lettere minuscole senza accenti, numeri e trattini (massimo 32)",
            name.escape_debug()
        ))
    }
}

impl SignedRoster {
    /// Controlla tutto, partendo dalla nascita della rete.
    /// `network`: la rete attesa; `None` solo quando ci si sta entrando.
    pub fn verify(self, network: Option<&str>) -> Result<Roster> {
        let id = BASE32_NOPAD.encode(&Sha256::digest(
            [b"straylight/1/rete\0", self.genesis.as_bytes()].concat(),
        ));
        if network.is_some_and(|n| n != id) {
            return Err(Error::Security("elenco di un'altra rete"));
        }
        let g: Genesis = serde_json::from_str(&self.genesis)?;
        let (owner, epoch) = match &self.handover {
            None => (g.owner, 0),
            Some(h) => {
                let h: Handover = serde_json::from_str(h.verify(&g.recovery, "proprietario")?)?;
                if h.network != id || h.epoch == 0 {
                    return Err(Error::Security("nomina non valida"));
                }
                (h.owner, h.epoch)
            }
        };
        let b: Body = serde_json::from_str(self.list.verify(&owner, "elenco")?)?;
        if b.network != id || b.epoch != epoch {
            return Err(Error::Security("elenco non coerente"));
        }
        let (mut names, mut ids, mut signs) = (HashSet::new(), HashSet::new(), HashSet::new());
        for d in &b.devices {
            check_name(&d.name)?;
            if !names.insert(&d.name) || !ids.insert(d.id) || !signs.insert(d.sign) {
                return Err(Error::Security("dispositivi non validi nell'elenco"));
            }
        }
        if b.devices.len() > MAX_DEVICES || !ids.contains(&b.owner_device) {
            return Err(Error::Security("dispositivi non validi nell'elenco"));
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
            [b"straylight/1/rete\0", genesis.as_bytes()].concat(),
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
        let list = Signed::new(owner, "elenco", serde_json::to_string(&body)?);
        SignedRoster {
            genesis,
            handover: None,
            list,
        }
        .verify(None)
    }
    /// Nuova versione con questi dispositivi, firmata dal proprietario.
    pub fn next(&self, devices: Vec<Device>, owner: &Seed) -> Result<Self> {
        if owner.sign_public() != self.owner {
            return user("questo dispositivo non è il proprietario della rete");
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
        let list = Signed::new(owner, "elenco", serde_json::to_string(&body)?);
        SignedRoster {
            list,
            ..self.signed.clone()
        }
        .verify(Some(&self.network))
    }
    /// Usa la chiave di recupero per nominare un nuovo proprietario.
    pub fn recover(&self, recovery: &Seed, new_owner: &Seed, device: DeviceId) -> Result<Self> {
        if recovery.sign_public() != self.recovery {
            return user("questa chiave di recupero non è di questa rete");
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
            handover: Some(Signed::new(
                recovery,
                "proprietario",
                serde_json::to_string(&h)?,
            )),
            list: Signed::new(new_owner, "elenco", serde_json::to_string(&body)?),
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
                "nella rete non c'è nessun dispositivo «{}»",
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
            Roster::create("casa", device("pc", &DeviceKeys::generate()), &o, &r).unwrap(),
            o,
            r,
        )
    }

    #[test]
    fn only_the_owner_can_change_the_list() {
        let (r, owner, _) = network();
        let b = device("portatile", &DeviceKeys::generate());
        let two = r
            .next(vec![r.devices[0].clone(), b.clone()], &owner)
            .unwrap();
        assert_eq!(two.stamp(), (0, 2));
        assert!(r.next(vec![b], &Seed::generate()).is_err());
    }
    #[test]
    fn only_a_removal_asks_for_new_addresses() {
        let (r, owner, rec) = network();
        let b = device("portatile", &DeviceKeys::generate());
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
            ("solo-tor", "ibrido"),
        ] {
            assert!(json.contains(from), "{from}");
            let bad: SignedRoster = serde_json::from_str(&json.replace(from, to)).unwrap();
            assert!(bad.verify(Some(&r.network)).is_err(), "{from}");
        }
        let (other, ..) = network();
        assert!(other.signed.verify(Some(&r.network)).is_err());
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
        // un ex proprietario non puo' fingere la nomina
        let mut forged = r2.signed.clone();
        forged.list = Signed::new(&old, "elenco", forged.list.body.clone());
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
