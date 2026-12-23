//! The directory that holds all local data.

use std::{
    fs::{self, File, TryLockError},
    io::{self, Write},
    path::Path,
};

const LOCK_FILE: &str = "mail.lock";
const PROFILE_FILE: &str = "profile-id";
const PROFILE_LEN: usize = 16;

/// Creates the directory if needed and keeps other processes from setting it up at the same time
/// until the returned file is dropped.
pub(crate) fn lock(data_dir: &Path) -> io::Result<File> {
    fs::create_dir_all(data_dir)?;
    let lock = File::create(data_dir.join(LOCK_FILE))?;
    lock.lock()?;
    Ok(lock)
}

/// Like [`lock`] with a file of its own, but fails if another process has it.
pub(crate) fn claim(data_dir: &Path, name: &str) -> io::Result<File> {
    let file = File::create(data_dir.join(name))?;
    file.try_lock().map_err(|error| match error {
        TryLockError::Error(error) => error,
        TryLockError::WouldBlock => io::ErrorKind::WouldBlock.into(),
    })?;
    Ok(file)
}

/// Returns the random ID of a data directory, creating it if needed.
pub(crate) fn profile_id(data_dir: &Path) -> io::Result<String> {
    let _lock = lock(data_dir)?;
    let path = data_dir.join(PROFILE_FILE);
    match fs::read_to_string(&path) {
        Ok(id) if id.len() == 2 * PROFILE_LEN && id.bytes().all(|b| b.is_ascii_hexdigit()) => {
            return Ok(id);
        }
        // Replacing a damaged ID would silently disconnect the data from its key.
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the profile ID is damaged",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

    let mut bytes = [0; PROFILE_LEN];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    let id: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    // Written elsewhere first, so that a crash cannot leave half an ID behind.
    let temporary = path.with_extension("new");
    let mut file = File::create(&temporary)?;
    file.write_all(id.as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, &path)?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_ids_are_stable_and_distinct() {
        let dir = tempfile::tempdir().unwrap();
        let first = profile_id(&dir.path().join("a")).unwrap();
        assert_eq!(profile_id(&dir.path().join("a")).unwrap(), first);
        assert_ne!(profile_id(&dir.path().join("b")).unwrap(), first);

        fs::rename(dir.path().join("a"), dir.path().join("moved")).unwrap();
        assert_eq!(profile_id(&dir.path().join("moved")).unwrap(), first);
    }

    #[test]
    fn damaged_profile_id_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(PROFILE_FILE), "12").unwrap();
        profile_id(dir.path()).unwrap_err();
        assert_eq!(fs::read(dir.path().join(PROFILE_FILE)).unwrap(), b"12");
    }
}
