//! File su disco, leggibili solo dall'utente.
use crate::error::{Result, user};
use crate::keys::random;
use serde::{Serialize, de::DeserializeOwned};
use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

pub(crate) struct Store {
    dir: PathBuf,
    _lock: File,
}
fn private(p: &Path) -> Result<()> {
    if fs::metadata(p)?.mode() & 0o077 != 0 {
        return user(format!(
            "{} è leggibile da altri utenti: correggi i permessi prima di continuare",
            p.display()
        ));
    }
    Ok(())
}
impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        let dir = dir.canonicalize()?;
        private(&dir)?;
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(dir.join("in-uso"))?;
        match lock.try_lock() {
            Ok(()) => Ok(Self { dir, _lock: lock }),
            Err(TryLockError::WouldBlock) => {
                user("Straylight è già in funzione con questa cartella")
            }
            Err(TryLockError::Error(e)) => Err(e.into()),
        }
    }
    pub fn dir(&self) -> &Path {
        &self.dir
    }
    pub fn load<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>> {
        let p = self.dir.join(name);
        match fs::read(&p) {
            Ok(b) => {
                private(&p)?;
                Ok(Some(serde_json::from_slice(&zeroize::Zeroizing::new(b))?))
            }
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    /// Scrive un file nuovo e poi lo scambia: un'interruzione non lascia file a meta'.
    pub fn save<T: Serialize>(&self, name: &str, value: &T) -> Result<()> {
        let tmp = self
            .dir
            .join(format!(".{name}.{:x}", u64::from_le_bytes(*random::<8>())));
        let data = zeroize::Zeroizing::new(serde_json::to_vec_pretty(value)?);
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        let done = f
            .write_all(&data)
            .and_then(|()| f.sync_all())
            .and_then(|()| fs::rename(&tmp, self.dir.join(name)));
        if done.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        Ok(done?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn files_are_private_and_locked() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("rete");
        let s = Store::open(&dir).unwrap();
        s.save("a.json", &1).unwrap();
        s.save("a.json", &2).unwrap();
        assert_eq!(s.load::<i32>("a.json").unwrap(), Some(2));
        assert_eq!(
            fs::metadata(dir.join("a.json")).unwrap().mode() & 0o777,
            0o600
        );
        assert_eq!(fs::metadata(&dir).unwrap().mode() & 0o777, 0o700);
        assert!(
            Store::open(&dir).is_err(),
            "due programmi sulla stessa cartella"
        );
        fs::set_permissions(dir.join("a.json"), fs::Permissions::from_mode(0o644)).unwrap();
        assert!(s.load::<i32>("a.json").is_err());
        drop(s);
        assert!(Store::open(&dir).is_ok());
    }
}
