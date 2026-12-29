//! Files on disk, readable only by the user.
use crate::error::{Error, Result, user};
use crate::keys::random;
use rustix::fs::{FlockOperation, flock};
use rustix::io::Errno;
use serde::{Serialize, de::DeserializeOwned};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

pub(crate) struct Store {
    dir: PathBuf,
    _lock: Option<File>,
    /// extra milliseconds for each file
    #[cfg(test)]
    pub slow: std::sync::atomic::AtomicU64,
}
fn private(p: &Path) -> Result<()> {
    if fs::metadata(p)?.mode() & 0o077 != 0 {
        return user(format!(
            "{} can be read by other users: fix its permissions before going on",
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
            .open(dir.join("in-use"))?;
        // not File::try_lock: unsupported on Android
        match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(Self {
                dir,
                _lock: Some(lock),
                #[cfg(test)]
                slow: Default::default(),
            }),
            Err(Errno::WOULDBLOCK) => Err(Error::AlreadyRunning),
            Err(e) => Err(std::io::Error::from(e).into()),
        }
    }
    /// To read only, even while a program holds the folder. Creates nothing.
    pub fn look(dir: &Path) -> Self {
        Self {
            dir: dir.into(),
            _lock: None,
            #[cfg(test)]
            slow: Default::default(),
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
    pub fn remove(&self, name: &str) -> Result<()> {
        match fs::remove_file(self.dir.join(name)) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
    /// Deletes these files, half-written copies included, and these folders. Then the main one,
    /// if nothing else is in it.
    pub fn wipe(self, files: &[&str], folders: &[&str]) -> Result<()> {
        for name in files {
            for e in fs::read_dir(&self.dir)? {
                let n = e?.file_name();
                let half = n
                    .to_str()
                    .is_some_and(|n| n.starts_with(&format!(".{name}.")));
                if half {
                    fs::remove_file(self.dir.join(n))?;
                }
            }
            self.remove(name)?;
        }
        for name in folders {
            match fs::remove_dir_all(self.dir.join(name)) {
                Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        self.remove("in-use")?;
        let _ = fs::remove_dir(&self.dir);
        Ok(())
    }
    /// Writes and swaps: an interruption never leaves half a file.
    pub fn save<T: Serialize>(&self, name: &str, value: &T) -> Result<()> {
        #[cfg(test)]
        std::thread::sleep(std::time::Duration::from_millis(
            self.slow.load(std::sync::atomic::Ordering::Relaxed),
        ));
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
            .and_then(|()| fs::rename(&tmp, self.dir.join(name)))
            // or a power cut could bring back the old file, with a removed device in it
            .and_then(|()| File::open(&self.dir)?.sync_all());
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
        let dir = t.path().join("net");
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
            "two programs on the same folder"
        );
        fs::set_permissions(dir.join("a.json"), fs::Permissions::from_mode(0o644)).unwrap();
        assert!(s.load::<i32>("a.json").is_err());
        drop(s);
        assert!(Store::open(&dir).is_ok());
    }
}
