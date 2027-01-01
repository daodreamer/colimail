//! Copies all data with its secrets to another place, for example from a development build to the
//! released application. The original stays as it is.

use std::{
    fs::{self, File, TryLockError},
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

use mail_store::{SecretError, SecretStore, Vault, accounts};

use crate::{
    Error, Result,
    gate::{Gate, login_names},
};

/// In a copy that is not complete.
const UNFINISHED: &str = "unfinished-copy";
/// Whoever uses the data holds one of them.
const LOCKS: [&str; 2] = ["instance.lock", "outbox.lock"];
/// What belongs to a process or can be made again. Everything else is copied, so that no new kind
/// of file is forgotten.
const LEFT_OUT: [&str; 10] = [
    "icon.png",
    "instance.address",
    "instance.lock",
    "logs",
    "mail.db-shm",
    "mail.lock",
    "opened",
    "outbox.lock",
    "saving",
    UNFINISHED,
];

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| Error::Panicked)?
}

/// Copies the data directory `from` to `to`, which must be empty or not exist, and its secrets from
/// one keyring to the other. `open` gets the copy and enters the master password if there is one.
/// If this fails or is interrupted, there is nothing at `to`, and it can be tried again.
pub async fn copy(
    from: PathBuf,
    to: PathBuf,
    old: Arc<dyn SecretStore>,
    new: Arc<dyn SecretStore>,
    open: impl AsyncFnOnce(&Gate) -> Result<()>,
) -> Result<()> {
    let (source, target) = (from.clone(), to.clone());
    // Until the end, so that nobody changes the data meanwhile.
    let (locks, copy) = blocking(move || {
        let locks = claim(&source)?;
        let copy = prepare(&source, &target)?;
        copy_directory(&source, &copy, true).map_err(Error::Transfer)?;
        Ok((locks, copy))
    })
    .await?;

    // Only the database knows the accounts. The copy is opened instead of the original, because
    // that can change it.
    let gate = Gate::new(copy.clone(), Arc::clone(&old)).await?;
    open(&gate).await?;
    let vault = gate.vault().ok_or(mail_store::Error::Locked)?;
    let names = secret_names(vault).await?;
    drop(gate);

    blocking(move || {
        for name in names {
            match old.get(&name) {
                Ok(Some(secret)) => new.set(&name, secret.expose())?,
                // Such as the key while there is a master password. What is incomplete is of no use
                // in the original either.
                Ok(None) | Err(SecretError::Malformed) => new.delete(&name)?,
                Err(error) => return Err(error.into()),
            }
        }
        finish(&copy, &to).map_err(Error::Transfer)?;
        drop(locks);
        Ok(())
    })
    .await
}

fn claim(dir: &Path) -> Result<Vec<File>> {
    let mut locks = Vec::new();
    for name in LOCKS {
        let file = match File::open(dir.join(name)) {
            // It was never used like that.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            file => file.map_err(Error::Transfer)?,
        };
        file.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => Error::OtherInstance,
            TryLockError::Error(error) => Error::Transfer(error),
        })?;
        locks.push(file);
    }
    Ok(locks)
}

/// Creates the directory that gets its real name at the end.
fn prepare(from: &Path, to: &Path) -> Result<PathBuf> {
    let failed = |error| Error::Transfer(error);
    // Otherwise a new profile would be copied.
    if !from.join("mail.db").try_exists().map_err(failed)? {
        return Err(failed(io::ErrorKind::NotFound.into()));
    }
    let to = std::path::absolute(to).map_err(failed)?;
    match fs::read_dir(&to) {
        Ok(mut content) => {
            if content.next().is_some() {
                return Err(Error::TransferTargetInUse);
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(failed(error)),
    }
    let name = to.file_name().ok_or(Error::TransferTargetInUse)?;
    let mut name = name.to_owned();
    name.push(".unfinished");
    let copy = to.with_file_name(name);
    if copy.try_exists().map_err(failed)? {
        // Never delete what somebody else has put there.
        if !copy.join(UNFINISHED).try_exists().map_err(failed)? {
            return Err(Error::TransferTargetInUse);
        }
        fs::remove_dir_all(&copy).map_err(failed)?;
    }
    mail_store::create_data_dir(&copy).map_err(failed)?;
    if fs::canonicalize(&copy)
        .map_err(failed)?
        .starts_with(fs::canonicalize(from).map_err(failed)?)
    {
        let _ = fs::remove_dir(&copy);
        return Err(Error::TransferTargetInUse);
    }
    File::create(copy.join(UNFINISHED)).map_err(failed)?;
    Ok(copy)
}

fn copy_directory(from: &Path, to: &Path, is_top: bool) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        if is_top && LEFT_OUT.iter().any(|&left_out| name == left_out) {
            continue;
        }
        let target = to.join(&name);
        if entry.file_type()?.is_dir() {
            copy_directory(&entry.path(), &target, false)?;
        } else {
            fs::copy(entry.path(), &target)?;
            // The name of the directory must not get to the disk before its content.
            File::options().write(true).open(&target)?.sync_all()?;
        }
    }
    Ok(())
}

async fn secret_names(vault: Arc<Vault>) -> Result<Vec<String>> {
    let store = Arc::new(blocking(move || Ok(vault.open_store()?)).await?);
    let accounts = store.read(accounts::list).await;
    // Even if reading has failed, so that the directory can be deleted.
    blocking(move || {
        store.close();
        Ok(())
    })
    .await?;
    let mut names = vec!["data-key".to_owned()];
    names.extend(login_names(&accounts?));
    Ok(names)
}

fn finish(copy: &Path, to: &Path) -> io::Result<()> {
    match fs::remove_dir(to) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    for left_over in ["mail.lock", "outbox.lock", "mail.db-shm"] {
        let _ = fs::remove_file(copy.join(left_over));
    }
    fs::rename(copy, to)?;
    fs::remove_file(to.join(UNFINISHED))
}
