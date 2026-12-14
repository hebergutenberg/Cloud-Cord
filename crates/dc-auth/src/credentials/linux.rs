//! Linux: the Secret Service (GNOME Keyring, KWallet, KeePassXC) through oo7, the same library gpui's Linux platform
//! uses for its own credentials. A desktop with no Secret Service gets a file per entry instead, AES-256-GCM sealed
//! with a key derived from the machine id and the user, readable by the user alone (mode 0600). That file is no
//! stronger than its permissions: whoever can read the user's files on this machine can derive the key. It is the
//! same trade Chromium's and Electron's `basic` store makes on Linux when no keyring answers.

use super::CredentialError;
use std::path::{Path, PathBuf};

/// The attributes every entry carries, so a search never meets another program's items.
const APPLICATION: &str = "gravecord";
const LABEL: &str = "gravecord";

fn attributes(target: &str) -> Vec<(&str, &str)> {
    vec![("application", APPLICATION), ("target", target)]
}

/// `None`: no Secret Service on this session bus (or no session bus at all).
fn keyring() -> Option<oo7::Keyring> {
    futures_lite::future::block_on(oo7::Keyring::new()).ok()
}

pub fn read(target: &str) -> Result<Option<Vec<u8>>, CredentialError> {
    let Some(keyring) = keyring() else {
        return file::read(&file::dir().ok_or(CredentialError::NoStore)?, target);
    };
    futures_lite::future::block_on(async {
        keyring
            .unlock()
            .await
            .map_err(|_| CredentialError::Unavailable)?;
        let items = keyring
            .search_items(&attributes(target))
            .await
            .map_err(|_| CredentialError::Unavailable)?;
        let Some(item) = items.into_iter().next() else {
            return Ok(None);
        };
        item.unlock()
            .await
            .map_err(|_| CredentialError::Unavailable)?;
        let secret = item
            .secret()
            .await
            .map_err(|_| CredentialError::Unavailable)?;
        Ok(Some(secret.to_vec()))
    })
}

pub fn write(target: &str, secret: &[u8]) -> Result<(), CredentialError> {
    let Some(keyring) = keyring() else {
        return file::write(
            &file::dir().ok_or(CredentialError::NoStore)?,
            target,
            secret,
        );
    };
    futures_lite::future::block_on(async {
        keyring
            .unlock()
            .await
            .map_err(|_| CredentialError::Unavailable)?;
        keyring
            .create_item(LABEL, &attributes(target), secret, true)
            .await
            .map_err(|_| CredentialError::Unavailable)
    })
}

pub fn delete(target: &str) -> Result<(), CredentialError> {
    // A file left from a session without a Secret Service goes as well.
    if let Some(dir) = file::dir() {
        file::delete(&dir, target)?;
    }
    let Some(keyring) = keyring() else {
        return Ok(());
    };
    futures_lite::future::block_on(async {
        keyring
            .unlock()
            .await
            .map_err(|_| CredentialError::Unavailable)?;
        keyring
            .delete(&attributes(target))
            .await
            .map_err(|_| CredentialError::Unavailable)
    })
}

/// The sealed files of a session without a Secret Service.
pub(super) mod file {
    use super::{CredentialError, Path, PathBuf};
    use aes_gcm::aead::{Aead, KeyInit};
    use aes_gcm::{Aes256Gcm, Key, Nonce};
    use sha2::{Digest, Sha256};
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
    use zeroize::Zeroize;

    const MAGIC: &[u8; 4] = b"GCV1";
    const NONCE: usize = 12;

    /// `$XDG_DATA_HOME/gravecord/credentials`, else `~/.local/share/gravecord/credentials`.
    pub fn dir() -> Option<PathBuf> {
        let data = std::env::var_os("XDG_DATA_HOME")
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|dir| !dir.is_empty())
                    .map(|home| Path::new(&home).join(".local/share"))
            })?;
        Some(data.join("gravecord").join("credentials"))
    }

    fn path(dir: &Path, target: &str) -> PathBuf {
        let name: String = Sha256::digest(target.as_bytes())
            .iter()
            .take(16)
            .map(|byte| format!("{byte:02x}"))
            .collect();
        dir.join(name)
    }

    /// The machine id and the folder's owner: the same on every launch, different for another user or machine.
    fn key(dir: &Path) -> [u8; 32] {
        let machine = ["/etc/machine-id", "/var/lib/dbus/machine-id"]
            .iter()
            .find_map(|path| std::fs::read_to_string(path).ok())
            .unwrap_or_default();
        let owner = std::fs::metadata(dir).map(|meta| meta.uid()).unwrap_or(0);
        let mut hash = Sha256::new();
        hash.update(b"gravecord credential file\0");
        hash.update(machine.trim().as_bytes());
        hash.update(owner.to_le_bytes());
        hash.finalize().into()
    }

    fn cipher(dir: &Path) -> Aes256Gcm {
        let mut key = key(dir);
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key));
        key.zeroize();
        cipher
    }

    pub fn read(dir: &Path, target: &str) -> Result<Option<Vec<u8>>, CredentialError> {
        let bytes = match std::fs::read(path(dir, target)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(CredentialError::Unavailable),
        };
        let sealed = bytes
            .strip_prefix(MAGIC)
            .filter(|rest| rest.len() > NONCE)
            .ok_or(CredentialError::Invalid)?;
        let (nonce, sealed) = sealed.split_at(NONCE);
        cipher(dir)
            .decrypt(Nonce::from_slice(nonce), sealed)
            .map(Some)
            .map_err(|_| CredentialError::Invalid)
    }

    pub fn write(dir: &Path, target: &str, secret: &[u8]) -> Result<(), CredentialError> {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|_| CredentialError::Unavailable)?;
        let nonce: [u8; NONCE] = rand::random();
        let sealed = cipher(dir)
            .encrypt(Nonce::from_slice(&nonce), secret)
            .map_err(|_| CredentialError::Unavailable)?;
        let target = path(dir, target);
        let scratch = target.with_extension(format!("{}.tmp", std::process::id()));
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&scratch)
            .and_then(|mut file| {
                file.write_all(MAGIC)?;
                file.write_all(&nonce)?;
                file.write_all(&sealed)?;
                file.sync_all()
            })
            .and_then(|()| std::fs::rename(&scratch, &target));
        if written.is_err() {
            let _ = std::fs::remove_file(&scratch);
            return Err(CredentialError::Unavailable);
        }
        Ok(())
    }

    pub fn delete(dir: &Path, target: &str) -> Result<(), CredentialError> {
        match std::fs::remove_file(path(dir, target)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(CredentialError::Unavailable),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::file;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn the_sealed_file_round_trips_is_private_and_holds_no_plain_token() {
        let dir = std::env::temp_dir().join(format!("gravecord-cred-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let target = "gravecord-test/session";
        assert_eq!(file::read(&dir, target).unwrap(), None);
        file::write(&dir, target, b"TEST.TOKEN.VALUE").unwrap();
        assert_eq!(
            file::read(&dir, target).unwrap().as_deref(),
            Some(&b"TEST.TOKEN.VALUE"[..])
        );
        let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
        assert_eq!(entries.len(), 1);
        let meta = entries[0].metadata().unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        let raw = std::fs::read(entries[0].path()).unwrap();
        assert!(!raw.windows(5).any(|part| part == b"TOKEN"));
        // Another entry does not read this one, and a damaged file is refused, not returned.
        assert_eq!(file::read(&dir, "gravecord-test/other").unwrap(), None);
        let mut damaged = raw.clone();
        *damaged.last_mut().unwrap() ^= 1;
        std::fs::write(entries[0].path(), damaged).unwrap();
        assert!(file::read(&dir, target).is_err());
        file::delete(&dir, target).unwrap();
        file::delete(&dir, target).unwrap();
        assert_eq!(file::read(&dir, target).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
