//! Attachments outside of the encrypted data directory: saved where the user wants, or opened with
//! another program from a temporary copy.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};

use mail_engine::{AttachmentFile, DraftFile, Error, Result, is_viewable};

/// An attachment of a message that was received or is being written.
pub struct Attached {
    account_id: i64,
    /// Unique in the account, and possible as the name of a directory.
    key: String,
    /// It was made safe when the message was parsed, or when the user added the file.
    name: Option<String>,
    data: Vec<u8>,
}

impl From<AttachmentFile> for Attached {
    fn from(file: AttachmentFile) -> Self {
        Self {
            account_id: file.account_id,
            key: file.attachment.id.to_string(),
            name: file.attachment.filename,
            data: file.data,
        }
    }
}

impl From<DraftFile> for Attached {
    fn from(file: DraftFile) -> Self {
        Self {
            account_id: file.account_id,
            key: format!("draft-{}", file.id),
            name: file.name,
            data: file.data,
        }
    }
}

impl Attached {
    /// The name of a file that has none.
    pub const UNNAMED: &str = "attachment";

    pub fn name(&self) -> &str {
        self.name.as_deref().unwrap_or(Self::UNNAMED)
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    #[cfg(test)]
    pub fn test(name: &str, data: &[u8]) -> Self {
        Self {
            account_id: 1,
            key: "1".to_owned(),
            name: Some(name.to_owned()),
            data: data.to_vec(),
        }
    }

    /// Writes it where the user wants.
    pub fn save(&self, path: &Path) -> Result<()> {
        write(path, &self.data).map_err(Error::File)
    }
}

/// Copies that other programs have open, in a directory for each account. Nobody can tell when those
/// programs are done, so the copies are deleted with the account and when the application ends. What
/// is in use then, or was left by a process that was killed, is deleted at the next start.
pub struct OpenedFiles {
    directory: PathBuf,
    /// Whether the application ends. Held while there is something to do with the files.
    is_over: Mutex<bool>,
}

impl OpenedFiles {
    pub fn new(data_dir: &Path) -> Self {
        let directory = data_dir.join("opened");
        remove_all(&directory);
        Self {
            directory,
            is_over: Mutex::default(),
        }
    }

    fn guard(&self) -> MutexGuard<'_, bool> {
        self.is_over.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Deletes the copies of an account.
    pub fn remove(&self, account_id: i64) {
        let _guard = self.guard();
        remove_all(&self.directory.join(account_id.to_string()));
    }

    /// Deletes all copies. There will be no others.
    pub fn finish(&self) {
        *self.guard() = true;
        remove_all(&self.directory);
    }

    /// Writes a read-only copy, so that nobody edits a file that is about to be deleted.
    pub fn copy(&self, file: &Attached) -> Result<PathBuf> {
        let name = file.name();
        if !is_viewable(name) {
            return Err(Error::FileNotViewable);
        }
        let is_over = self.guard();
        if *is_over {
            return Err(Error::File(io::ErrorKind::Interrupted.into()));
        }
        let account = self.directory.join(file.account_id.to_string());
        let directory = account.join(&file.key);
        let path = directory.join(name);
        if !path.exists() {
            fs::create_dir_all(&directory).map_err(Error::File)?;
            write(&path, &file.data).map_err(Error::File)?;
            let mut permissions = fs::metadata(&path).map_err(Error::File)?.permissions();
            permissions.set_readonly(true);
            fs::set_permissions(&path, permissions).map_err(Error::File)?;
        }
        Ok(path)
    }
}

/// Deletes as much as possible. A program that still uses a file can keep it until a later start,
/// but not the files next to it, as with `fs::remove_dir_all`.
fn remove_all(path: &Path) {
    for entry in fs::read_dir(path).into_iter().flatten().flatten() {
        // Links are files here, and only the link is deleted.
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            remove_all(&entry.path());
        } else {
            let _ = fs::remove_file(entry.path());
        }
    }
    let _ = fs::remove_dir(path);
}

/// Writes a file and marks it as coming from the internet, so that the system and Office are
/// careful with it.
fn write(path: &Path, data: &[u8]) -> io::Result<()> {
    fs::write(path, data)?;
    // Some file systems cannot store the mark. The file is what the user asked for.
    let _ = mark(path);
    Ok(())
}

/// Where Windows keeps the mark of a file: in a part of it that is addressed like this.
pub fn mark_of(path: &Path) -> PathBuf {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    stream.into()
}

#[cfg(windows)]
pub fn mark(path: &Path) -> io::Result<()> {
    fs::write(mark_of(path), "[ZoneTransfer]\r\nZoneId=3\r\n")
}

#[cfg(target_os = "macos")]
pub fn mark(path: &Path) -> io::Result<()> {
    std::process::Command::new("/usr/bin/xattr")
        .args(["-w", "com.apple.quarantine", "0081;00000000;Colimail;"])
        .arg(path)
        .status()
        .map(drop)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn mark(_: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(filename: &str) -> Attached {
        of_account(1, 7, filename)
    }

    fn of_account(account_id: i64, id: i64, filename: &str) -> Attached {
        Attached {
            account_id,
            key: id.to_string(),
            name: Some(filename.to_owned()),
            data: b"abc".to_vec(),
        }
    }

    #[test]
    fn copies_are_marked_and_deleted_at_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let opened = OpenedFiles::new(dir.path());
        let path = opened.copy(&file("报告.pdf")).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"abc");
        assert!(fs::metadata(&path).unwrap().permissions().readonly());
        if cfg!(windows) {
            let mark = fs::read_to_string(format!("{}:Zone.Identifier", path.display()));
            assert!(mark.unwrap().contains("ZoneId=3"));
        }
        // Opening it again uses the same copy.
        assert_eq!(opened.copy(&file("报告.pdf")).unwrap(), path);

        OpenedFiles::new(dir.path());
        assert!(!path.exists());
    }

    #[test]
    fn copies_of_an_account_are_deleted_except_those_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let opened = OpenedFiles::new(dir.path());
        let copy = |account, id| opened.copy(&of_account(account, id, "a.pdf")).unwrap();
        let paths = [copy(1, 1), copy(1, 2), copy(1, 3)];
        let other = copy(2, 4);
        // Nothing keeps other systems from deleting a file that is open.
        #[cfg(windows)]
        let in_use = {
            use std::os::windows::fs::OpenOptionsExt;
            let mut options = fs::File::options();
            options.read(true).share_mode(1).open(&paths[1]).unwrap()
        };
        opened.remove(1);
        let left = paths.each_ref().map(|path| path.exists());
        assert_eq!(left, [false, cfg!(windows), false]);
        assert!(other.exists());

        #[cfg(windows)]
        drop(in_use);
        OpenedFiles::new(dir.path());
        assert!(!dir.path().join("opened").exists());
        // An account without copies.
        opened.remove(9);
    }

    #[test]
    fn copies_are_deleted_when_the_application_ends_except_those_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let opened = OpenedFiles::new(dir.path());
        let copy = |id| opened.copy(&of_account(id, id, "a.pdf")).unwrap();
        let paths = [copy(1), copy(2), copy(3)];
        #[cfg(windows)]
        let in_use = {
            use std::os::windows::fs::OpenOptionsExt;
            let mut options = fs::File::options();
            options.read(true).share_mode(1).open(&paths[1]).unwrap()
        };
        opened.finish();
        let left = paths.each_ref().map(|path| path.exists());
        assert_eq!(left, [false, cfg!(windows), false]);

        // The user may just have clicked on another one.
        opened.copy(&file("late.pdf")).unwrap_err();
        #[cfg(windows)]
        drop(in_use);
        opened.finish();
        assert!(!dir.path().join("opened").exists());
    }

    #[test]
    fn programs_are_not_opened() {
        let dir = tempfile::tempdir().unwrap();
        let opened = OpenedFiles::new(dir.path());
        let error = opened.copy(&file("invoice.pdf.exe")).unwrap_err();
        assert_eq!(error.code(), "file_not_viewable");
        assert!(!dir.path().join("opened").exists());
    }
}
