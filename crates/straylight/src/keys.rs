//! Chiavi. Solo semi casuali da 32 byte: il resto si ricava da librerie note.
use crate::error::{Error, Result, user};
use chacha20poly1305::XChaCha20Poly1305;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use data_encoding::BASE32_NOPAD;
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};
use tor_llcrypto::pk::{curve25519, ed25519};
use zeroize::Zeroizing;

pub(crate) fn random<const N: usize>() -> Zeroizing<[u8; N]> {
    let mut b = Zeroizing::new([0u8; N]);
    getrandom::fill(b.as_mut()).expect("il sistema non fornisce numeri casuali");
    b
}

/// Un segreto da 32 byte. Non si stampa mai, nemmeno con `{:?}`.
#[derive(Clone)]
pub(crate) struct Seed(Zeroizing<[u8; 32]>);

impl std::fmt::Debug for Seed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Seed(***)")
    }
}
impl Seed {
    pub fn generate() -> Self {
        Self(random())
    }
    pub fn from_bytes(b: [u8; 32]) -> Self {
        Self(Zeroizing::new(b))
    }
    pub fn bytes(&self) -> &[u8; 32] {
        &self.0
    }
    pub fn x25519_public(&self) -> Key {
        Key(*curve25519::PublicKey::from(&self.x25519()).as_bytes())
    }
    pub fn x25519(&self) -> curve25519::StaticSecret {
        curve25519::StaticSecret::from(*self.0)
    }
    pub fn signer(&self) -> SigningKey {
        SigningKey::from_bytes(&self.0)
    }
    pub fn sign_public(&self) -> Key {
        Key(self.signer().verifying_key().to_bytes())
    }
    pub fn onion_keypair(&self) -> ed25519::ExpandedKeypair {
        (&ed25519::Keypair::from_bytes(&self.0)).into()
    }
    /// L'indirizzo .onion che corrisponde a questo segreto.
    pub fn onion(&self) -> String {
        use safelog::DisplayRedacted;
        let id = tor_hscrypto::pk::HsIdKey::from(*self.onion_keypair().public()).id();
        id.display_unredacted().to_string()
    }
}
impl Serialize for Seed {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&Zeroizing::new(BASE32_NOPAD.encode(self.bytes())))
    }
}
impl<'de> Deserialize<'de> for Seed {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Self(Zeroizing::new(Key::deserialize(d)?.0)))
    }
}

/// Una chiave pubblica da 32 byte.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key(pub(crate) [u8; 32]);
/// Identita' di un dispositivo: la sua chiave pubblica.
pub type DeviceId = Key;

impl std::fmt::Display for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&BASE32_NOPAD.encode(&self.0))
    }
}
impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}…", &self.to_string()[..8])
    }
}
impl Serialize for Key {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}
impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // l'errore non deve contenere il testo: qui passano anche i segreti
        let bad = || serde::de::Error::custom("chiave non valida");
        let s = Zeroizing::new(String::deserialize(d)?);
        let v = BASE32_NOPAD.decode(s.as_bytes()).map_err(|_| bad())?;
        Ok(Key(v.try_into().map_err(|_| bad())?))
    }
}

/// Testo firmato. Si firma il testo esatto, preceduto dallo scopo della firma.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Signed {
    pub body: String,
    sig: String,
}
impl Signed {
    fn message(purpose: &str, body: &str) -> Vec<u8> {
        [b"straylight/1/", purpose.as_bytes(), b"\0", body.as_bytes()].concat()
    }
    pub fn new(seed: &Seed, purpose: &str, body: String) -> Self {
        let sig = seed.signer().sign(&Self::message(purpose, &body));
        Self {
            sig: BASE32_NOPAD.encode(&sig.to_bytes()),
            body,
        }
    }
    pub fn verify(&self, by: &Key, purpose: &str) -> Result<&str> {
        let bad = Error::Security("firma non valida");
        let Ok(sig) = BASE32_NOPAD.decode(self.sig.as_bytes()) else {
            return Err(bad);
        };
        let Ok(sig) = ed25519_dalek::Signature::from_slice(&sig) else {
            return Err(bad);
        };
        let Ok(key) = VerifyingKey::from_bytes(&by.0) else {
            return Err(bad);
        };
        match key.verify_strict(&Self::message(purpose, &self.body), &sig) {
            Ok(()) => Ok(&self.body),
            Err(_) => Err(bad),
        }
    }
}

/// Le chiavi di questo dispositivo, valide per una sola rete.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct DeviceKeys {
    /// identita' nel canale cifrato
    pub device: Seed,
    /// autorizzazione Tor a scoprire gli altri dispositivi
    pub discovery: Seed,
    /// firma l'indirizzo di questo dispositivo
    pub sign: Seed,
    /// solo sul dispositivo del proprietario
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<OwnerKey>,
}
impl DeviceKeys {
    pub fn generate() -> Self {
        Self {
            device: Seed::generate(),
            discovery: Seed::generate(),
            sign: Seed::generate(),
            owner: None,
        }
    }
}

/// La chiave del proprietario su disco: in chiaro, o chiusa da una password.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum OwnerKey {
    Open(Seed),
    /// Argon2id ricava la chiave dalla password, XChaCha20-Poly1305 chiude il segreto
    Locked {
        salt: String,
        nonce: String,
        data: String,
    },
}
const LOCK_PURPOSE: &[u8] = b"straylight/1/chiave-proprietario";
const MIN_PASSWORD: usize = 8;

fn from_password(password: &str, salt: &[u8]) -> Result<XChaCha20Poly1305> {
    // 64 MiB e 3 giri: RFC 9106, seconda scelta raccomandata
    let p = argon2::Params::new(64 * 1024, 3, 4, Some(32)).expect("parametri fissi e validi");
    let mut k = Zeroizing::new([0u8; 32]);
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, p)
        .hash_password_into(password.as_bytes(), salt, k.as_mut())
        .map_err(|_| Error::Security("password non utilizzabile"))?;
    Ok(XChaCha20Poly1305::new((&*k).into()))
}
impl OwnerKey {
    pub fn new(seed: &Seed, password: Option<&str>) -> Result<Self> {
        let Some(password) = password else {
            return Ok(Self::Open(seed.clone()));
        };
        if password.chars().count() < MIN_PASSWORD {
            return user(format!(
                "la password è troppo corta: servono almeno {MIN_PASSWORD} caratteri"
            ));
        }
        let (salt, nonce) = (random::<16>(), random::<24>());
        let text = Payload {
            msg: seed.bytes(),
            aad: LOCK_PURPOSE,
        };
        let data = from_password(password, &*salt)?
            .encrypt((&*nonce).into(), text)
            .map_err(|_| Error::Security("chiave non cifrata"))?;
        Ok(Self::Locked {
            salt: BASE32_NOPAD.encode(&*salt),
            nonce: BASE32_NOPAD.encode(&*nonce),
            data: BASE32_NOPAD.encode(&data),
        })
    }
    /// Lento apposta (circa un decimo di secondo): frena chi prova molte password.
    pub fn open(&self, password: Option<&str>) -> Result<Seed> {
        let (salt, nonce, data) = match self {
            Self::Open(s) => return Ok(s.clone()),
            Self::Locked { salt, nonce, data } => (salt, nonce, data),
        };
        let password = password.ok_or(Error::PasswordNeeded)?;
        let bad = || Error::Security("chiave del proprietario rovinata");
        let raw = |s: &str| BASE32_NOPAD.decode(s.as_bytes()).map_err(|_| bad());
        let nonce: [u8; 24] = raw(nonce)?.try_into().map_err(|_| bad())?;
        let data = raw(data)?;
        let text = Payload {
            msg: &data,
            aad: LOCK_PURPOSE,
        };
        let Ok(seed) = from_password(password, &raw(salt)?)?.decrypt((&nonce).into(), text) else {
            return user("password sbagliata");
        };
        let seed = Zeroizing::new(seed);
        Ok(Seed::from_bytes(
            seed.as_slice().try_into().map_err(|_| bad())?,
        ))
    }
}

/// Codice da copiare a mano: gruppi di 5 lettere, con controllo degli errori di battitura.
pub(crate) fn to_code(secret: &[u8]) -> Zeroizing<String> {
    let mut v = Zeroizing::new(secret.to_vec());
    v.extend_from_slice(&Sha256::digest(secret)[..2]);
    let s = Zeroizing::new(BASE32_NOPAD.encode(&v).to_lowercase());
    let groups: Vec<&str> = (0..s.len())
        .step_by(5)
        .map(|i| &s[i..(i + 5).min(s.len())])
        .collect();
    Zeroizing::new(groups.join("-"))
}
pub(crate) fn from_code<const N: usize>(code: &str) -> Result<Zeroizing<[u8; N]>> {
    let s: Zeroizing<String> = Zeroizing::new(
        code.chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .flat_map(char::to_uppercase)
            .collect(),
    );
    if let Ok(v) = BASE32_NOPAD.decode(s.as_bytes()).map(Zeroizing::new)
        && v.len() == N + 2
        && Sha256::digest(&v[..N])[..2] == v[N..]
    {
        let mut out = Zeroizing::new([0u8; N]);
        out.copy_from_slice(&v[..N]);
        return Ok(out);
    }
    user("il codice non è completo o contiene un errore: ricontrollalo")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_round_trip_and_typos() {
        let s = random::<16>();
        let code = to_code(&*s);
        assert_eq!(*from_code::<16>(&code).unwrap(), *s);
        assert_eq!(
            *from_code::<16>(&format!(" {} ", code.to_uppercase().replace('-', " "))).unwrap(),
            *s
        );
        let mut wrong = code.to_string();
        let c = if wrong.starts_with('a') { "b" } else { "a" };
        wrong.replace_range(0..1, c);
        assert!(from_code::<16>(&wrong).is_err());
        assert!(from_code::<16>(&code[..code.len() - 1]).is_err());
        assert!(from_code::<16>("").is_err());
        assert!(from_code::<16>("città!").is_err());
    }
    #[test]
    fn secrets_are_not_printable() {
        let k = DeviceKeys::generate();
        let shown = format!("{k:?}");
        assert!(!shown.contains(&BASE32_NOPAD.encode(k.device.bytes())));
        let err = serde_json::from_str::<Seed>("\"SEGRETOSEGRETO\"")
            .unwrap_err()
            .to_string();
        assert!(!err.contains("SEGRETO"));
    }
    #[test]
    fn owner_key_needs_the_password() {
        let s = Seed::generate();
        let k = OwnerKey::new(&s, Some("cavallo giallo")).unwrap();
        let json = serde_json::to_string(&k).unwrap();
        assert!(!json.contains(&BASE32_NOPAD.encode(s.bytes())));
        let k: OwnerKey = serde_json::from_str(&json).unwrap();
        assert_eq!(k.open(Some("cavallo giallo")).unwrap().bytes(), s.bytes());
        assert!(matches!(k.open(None), Err(Error::PasswordNeeded)));
        assert!(k.open(Some("cavallo gialla")).is_err());
        assert!(OwnerKey::new(&s, Some("corta")).is_err());
        // senza password resta leggibile
        let json = serde_json::to_string(&OwnerKey::new(&s, None).unwrap()).unwrap();
        let k: OwnerKey = serde_json::from_str(&json).unwrap();
        assert_eq!(k.open(None).unwrap().bytes(), s.bytes());
    }
    #[test]
    fn signatures_bind_purpose_and_text() {
        let (a, b) = (Seed::generate(), Seed::generate());
        let s = Signed::new(&a, "uno", "testo".into());
        assert_eq!(s.verify(&a.sign_public(), "uno").unwrap(), "testo");
        assert!(s.verify(&a.sign_public(), "due").is_err());
        assert!(s.verify(&b.sign_public(), "uno").is_err());
        assert!(
            Signed {
                body: "altro".into(),
                ..s
            }
            .verify(&a.sign_public(), "uno")
            .is_err()
        );
    }
}
