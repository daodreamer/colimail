//! Attachments outside of the encrypted data directory: saved where the user wants, or opened with
//! another program from a temporary copy.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use mail_engine::{AttachmentFile, Error, Result, is_viewable};

/// Copies that other programs have open. They are deleted at the next start, because nobody can
/// tell when those programs are done.
pub struct OpenedFiles(PathBuf);

impl OpenedFiles {
    pub fn new(data_dir: &Path) -> Self {
        let directory = data_dir.join("opened");
        // A program that still uses one of them keeps it until the start after this.
        let _ = fs::remove_dir_all(&directory);
        Self(directory)
    }

    /// Writes a read-only copy, so that nobody edits a file that is about to be deleted.
    pub fn copy(&self, file: &AttachmentFile) -> Result<PathBuf> {
        let name = name(file);
        if !is_viewable(&name) {
            return Err(Error::FileNotViewable);
        }
        let directory = self.0.join(file.attachment.id.to_string());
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
        AttachmentFile {
            attachment: Attachment {
                id: 7,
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
    fn programs_are_not_opened() {
        let dir = tempfile::tempdir().unwrap();
        let opened = OpenedFiles::new(dir.path());
        let error = opened.copy(&file("invoice.pdf.exe")).unwrap_err();
        assert_eq!(error.code(), "file_not_viewable");
        assert!(!dir.path().join("opened").exists());
    }
}
