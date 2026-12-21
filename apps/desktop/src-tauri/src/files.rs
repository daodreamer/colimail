//! Attachments outside of the encrypted data directory: saved where the user wants, or opened with
//! another program from a temporary copy.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use mail_engine::{AttachmentFile, Error, Result, is_viewable};

/// Copies that other programs have open, in a directory for each account. They are deleted with the
/// account or at the next start, because nobody can tell when those programs are done.
pub struct OpenedFiles(PathBuf);

impl OpenedFiles {
    pub fn new(data_dir: &Path) -> Self {
        let directory = data_dir.join("opened");
        remove_all(&directory);
        Self(directory)
    }

    /// Deletes the copies of an account.
    pub fn remove(&self, account_id: i64) {
        remove_all(&self.0.join(account_id.to_string()));
    }

    /// Writes a read-only copy, so that nobody edits a file that is about to be deleted.
    pub fn copy(&self, file: &AttachmentFile) -> Result<PathBuf> {
        let name = name(file);
        if !is_viewable(&name) {
            return Err(Error::FileNotViewable);
        }
        let directory = self
            .0
            .join(file.account_id.to_string())
            .join(file.attachment.id.to_string());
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

/// The name was made safe when the message was parsed.
pub fn name(file: &AttachmentFile) -> String {
    let name = file.attachment.filename.clone();
    name.unwrap_or_else(|| "attachment".to_owned())
}

/// Writes a file and marks it as coming from the internet, so that the system and Office are
/// careful with it.
pub fn write(path: &Path, data: &[u8]) -> io::Result<()> {
    fs::write(path, data)?;
    // Some file systems cannot store the mark. The file is what the user asked for.
    let _ = mark(path);
    Ok(())
}

#[cfg(windows)]
fn mark(path: &Path) -> io::Result<()> {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n")
}

#[cfg(target_os = "macos")]
fn mark(path: &Path) -> io::Result<()> {
    std::process::Command::new("/usr/bin/xattr")
        .args(["-w", "com.apple.quarantine", "0081;00000000;Colimail;"])
        .arg(path)
        .status()
        .map(drop)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn mark(_: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use mail_engine::Attachment;

    use super::*;

    fn file(filename: &str) -> AttachmentFile {
        of_account(1, 7, filename)
    }

    fn of_account(account_id: i64, id: i64, filename: &str) -> AttachmentFile {
        AttachmentFile {
            account_id,
            attachment: Attachment {
                id,
                message_id: 1,
                part_path: "2".to_owned(),
                filename: Some(filename.to_owned()),
                mime_type: "application/pdf".to_owned(),
                size: 3,
                content_id: None,
                is_inline: false,
            },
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
    fn programs_are_not_opened() {
        let dir = tempfile::tempdir().unwrap();
        let opened = OpenedFiles::new(dir.path());
        let error = opened.copy(&file("invoice.pdf.exe")).unwrap_err();
        assert_eq!(error.code(), "file_not_viewable");
        assert!(!dir.path().join("opened").exists());
    }
}
