//! Encrypted files for content that is too large for the database.

use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};

use crate::{Error, Result};

const DIRECTORY: &str = "blobs";
const NAME_BYTES: usize = 16;
/// The first byte of every file, in case the format ever changes.
const VERSION: u8 = 1;
const NONCE_BYTES: usize = 24;
const HEADER_BYTES: usize = 1 + NONCE_BYTES;

/// The directory with the encrypted files. Clones share it.
///
/// Files never change. Each has a random name, its key, which the database refers to. All methods
/// block on the disk, so async code must run them on a blocking thread.
#[derive(Clone)]
pub struct Blobs(Arc<Inner>);

struct Inner {
    directory: PathBuf,
    cipher: XChaCha20Poly1305,
}

impl Blobs {
    pub(crate) fn open(data_dir: &Path, key: &[u8; 32]) -> Result<Self> {
        let directory = data_dir.join(DIRECTORY);
        fs::create_dir_all(&directory)?;
        Ok(Self(Arc::new(Inner {
            directory,
            cipher: XChaCha20Poly1305::new(key.into()),
        })))
    }

    /// Deletes all files.
    pub(crate) fn delete_all(data_dir: &Path) -> io::Result<()> {
        match fs::remove_dir_all(data_dir.join(DIRECTORY)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// Saves `content` and returns its key. Write the file first and then refer to it in the
    /// database, so that a crash in between only leaves a file that [`Self::sweep`] removes.
    pub fn write(&self, content: &[u8]) -> Result<String> {
        let mut random = [0; NAME_BYTES + NONCE_BYTES];
        getrandom::fill(&mut random)?;
        let (name, nonce) = random.split_at(NAME_BYTES);
        let key: String = name.iter().map(|byte| format!("{byte:02x}")).collect();
        let nonce = XNonce::try_from(nonce).expect("the length is right");
        // The name is authenticated, so that nobody can swap two files.
        let payload = Payload {
            msg: content,
            aad: key.as_bytes(),
        };
        let encrypted = self.0.cipher.encrypt(&nonce, payload);
        let encrypted = encrypted.map_err(|_| io::Error::other("the content is too large"))?;

        let path = self.path(&key)?;
        let directory = path.parent().expect("a file is in a directory");
        fs::create_dir_all(directory)?;
        // Written elsewhere first, so that a crash cannot leave half a file under this name.
        let temporary = path.with_extension("new");
        let mut file = File::create(&temporary)?;
        file.write_all(&[VERSION])?;
        file.write_all(&nonce)?;
        file.write_all(&encrypted)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, &path)?;
        Ok(key)
    }

    /// Fails with [`Error::BlobUnreadable`] if the file is gone or damaged.
    pub fn read(&self, key: &str) -> Result<Vec<u8>> {
        let file = match fs::read(self.path(key)?) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(Error::BlobUnreadable);
            }
            Err(error) => return Err(error.into()),
        };
        if file.len() < HEADER_BYTES || file[0] != VERSION {
            return Err(Error::BlobUnreadable);
        }
        let (header, encrypted) = file.split_at(HEADER_BYTES);
        let nonce = XNonce::try_from(&header[1..]).expect("the length is right");
        let payload = Payload {
            msg: encrypted,
            aad: key.as_bytes(),
        };
        let content = self.0.cipher.decrypt(&nonce, payload);
        content.map_err(|_| Error::BlobUnreadable)
    }

    /// Deletes a file. It is fine if it does not exist.
    pub fn remove(&self, key: &str) -> Result<()> {
        ignore_missing(fs::remove_file(self.path(key)?))
    }

    /// Deletes the files that are older than `age` and that `is_used` does not know. `age` protects
    /// files that were just written, and that nothing refers to yet. Returns how many there were.
    pub fn sweep(&self, age: Duration, is_used: impl Fn(&str) -> bool) -> Result<usize> {
        let now = SystemTime::now();
        let mut removed = 0;
        for directory in fs::read_dir(&self.0.directory)? {
            let directory = directory?;
            if !directory.file_type()?.is_dir() {
                continue;
            }
            for file in fs::read_dir(directory.path())? {
                let path = file?.path();
                let name = path.file_name().and_then(|name| name.to_str());
                // Also covers what an interrupted write has left behind.
                if name.is_some_and(&is_used) {
                    continue;
                }
                let modified = match fs::metadata(&path).and_then(|data| data.modified()) {
                    Ok(modified) => modified,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(error.into()),
                };
                if now.duration_since(modified).unwrap_or_default() >= age {
                    ignore_missing(fs::remove_file(&path))?;
                    removed += 1;
                }
            }
        }
        Ok(removed)
    }

    fn path(&self, key: &str) -> Result<PathBuf> {
        let is_valid = key.len() == 2 * NAME_BYTES && key.bytes().all(|b| b.is_ascii_hexdigit());
        if !is_valid {
            return Err(Error::BlobUnreadable);
        }
        // Some tools are slow in directories with very many files.
        Ok(self.0.directory.join(&key[..2]).join(key))
    }
}

fn ignore_missing(result: io::Result<()>) -> Result<()> {
    match result {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    fn open() -> (TempDir, Blobs) {
        let dir = TempDir::new().unwrap();
        let blobs = Blobs::open(dir.path(), &[7; 32]).unwrap();
        (dir, blobs)
    }

    #[test]
    fn content_survives_and_is_not_readable_on_disk() {
        let (dir, blobs) = open();
        for content in [&b""[..], b"secret text", &vec![b'x'; 3_000_000]] {
            let key = blobs.write(content).unwrap();
            let again = Blobs::open(dir.path(), &[7; 32]).unwrap();
            assert!(again.read(&key).unwrap() == content);
            let file = fs::read(blobs.path(&key).unwrap()).unwrap();
            assert!(!file.windows(11).any(|window| window == b"secret text"));
            assert!(file.len() < content.len() + 100);
        }
        let same = blobs.write(b"same").unwrap();
        assert_ne!(same, blobs.write(b"same").unwrap());
    }

    #[test]
    fn missing_damaged_and_swapped_files_are_reported() {
        let (dir, blobs) = open();
        let first = blobs.write(b"first").unwrap();
        let second = blobs.write(b"second").unwrap();
        let unreadable = |blobs: &Blobs, key: &str| {
            let result = blobs.read(key);
            assert!(matches!(result, Err(Error::BlobUnreadable)), "{key}");
        };
        unreadable(&Blobs::open(dir.path(), &[8; 32]).unwrap(), &first);
        unreadable(&blobs, &"0".repeat(32));
        unreadable(&blobs, "../../mail.db");
        unreadable(&blobs, "");

        let path = blobs.path(&first).unwrap();
        let original = fs::read(&path).unwrap();
        for position in [0, 1, HEADER_BYTES, original.len() - 1] {
            let mut damaged = original.clone();
            damaged[position] ^= 1;
            fs::write(&path, damaged).unwrap();
            unreadable(&blobs, &first);
        }
        fs::write(&path, &original[..10]).unwrap();
        unreadable(&blobs, &first);
        fs::copy(blobs.path(&second).unwrap(), &path).unwrap();
        unreadable(&blobs, &first);

        blobs.remove(&first).unwrap();
        blobs.remove(&first).unwrap();
        unreadable(&blobs, &first);
        assert_eq!(blobs.read(&second).unwrap(), b"second");
    }

    #[test]
    fn sweep_removes_only_old_files_without_a_reference() {
        let (_dir, blobs) = open();
        let used = blobs.write(b"used").unwrap();
        let unused = blobs.write(b"unused").unwrap();
        let interrupted = blobs.path(&used).unwrap().with_extension("new");
        fs::write(&interrupted, b"half").unwrap();

        let hour = Duration::from_secs(3600);
        assert_eq!(blobs.sweep(hour, |key| key == used).unwrap(), 0);
        assert_eq!(blobs.sweep(Duration::ZERO, |key| key == used).unwrap(), 2);
        assert!(blobs.read(&used).is_ok());
        assert!(blobs.read(&unused).is_err());
        assert!(!interrupted.exists());
    }
}
