//! Adds files to a message that is being written (DESIGN.md section 8).
//!
//! The page of a window must not be able to read files that the user has not chosen. So it never
//! names a path: those only come from a dialog that this application has opened, and the page gets
//! an ID for each. Files that are dropped or pasted into the page, which only the user can do, come
//! as bytes, in parts so that the page does not need all of them at once.
//!
//! A file becomes a part of the draft in one transaction at the end. Before that, nothing of it is
//! in the database, and whatever stops the work only leaves an encrypted file that is swept later.

use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

use mail_render::safe_filename;
use mail_store::drafts::{self as stored, File, FileKind};
use serde::Serialize;
use ts_rs::TS;

use crate::{
    Error, Result,
    api::Api,
    bodies::blocking,
    compose::{DraftAttachment, now, random_id},
};

/// The largest file that can be added. Even providers that take the largest messages do not take
/// more, and a file is in memory as a whole for a moment.
pub const MAX_FILE_BYTES: u64 = 100 * 1024 * 1024;
/// A file is read in parts of this size, to notice whether the user has cancelled that.
const PART: u64 = 1024 * 1024;

/// A file that the user has chosen and that is not a part of the message yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
pub struct IncomingFile {
    /// For [`Api::finish_file`] and [`Api::cancel_file`]. `None` if it cannot be added.
    pub id: Option<String>,
    pub name: String,
    pub size: u64,
    /// Why it cannot be added.
    pub code: Option<String>,
}

pub(crate) struct Incoming {
    name: Option<String>,
    size: u64,
    source: Source,
}

enum Source {
    Path(PathBuf),
    Parts(Vec<u8>),
    /// It is on its way into the draft.
    Taken,
}

/// An attachment of a message that is being written.
pub struct DraftFile {
    pub account_id: i64,
    pub id: String,
    pub name: Option<String>,
    pub data: Vec<u8>,
}

/// The type for others, by the name only, as most programs do it. What a message contains is not
/// said, because servers may look into messages and change them.
fn mime_type(name: Option<&str>) -> String {
    let guess = name.map(mime_guess::from_path);
    let guess = guess
        .and_then(|guess| guess.first_raw())
        .unwrap_or_default();
    let is_plain = !guess.is_empty() && !guess.starts_with("message/");
    if is_plain {
        guess
    } else {
        "application/octet-stream"
    }
    .to_owned()
}

fn check(path: &Path) -> Result<u64> {
    let data = fs::metadata(path).map_err(|_| Error::FileUnreadable)?;
    if data.is_dir() {
        return Err(Error::FileIsFolder);
    }
    if !data.is_file() {
        // Reading a device or a pipe may never end.
        return Err(Error::FileUnreadable);
    }
    if data.len() > MAX_FILE_BYTES {
        return Err(Error::FileTooLarge);
    }
    Ok(data.len())
}

/// Reads a file, whatever size it has now. This blocks.
fn read(path: &Path, is_wanted: impl Fn() -> bool) -> Result<Vec<u8>> {
    // It can be another one since the user has chosen it.
    let size = check(path)?;
    let unreadable = |_| Error::FileUnreadable;
    let mut file = fs::File::open(path).map_err(unreadable)?;
    let mut data = Vec::with_capacity(usize::try_from(size).unwrap_or_default());
    loop {
        if !is_wanted() {
            return Err(Error::Cancelled);
        }
        let read = file.by_ref().take(PART).read_to_end(&mut data);
        if read.map_err(unreadable)? == 0 {
            return Ok(data);
        }
        if data.len() as u64 > MAX_FILE_BYTES {
            return Err(Error::FileTooLarge);
        }
    }
}

impl Api {
    /// Offers files that the user has chosen in a dialog to the page of a window. Only pass paths
    /// here that come from there. Nothing is read yet.
    pub async fn offer_files(&self, id: u32, paths: Vec<PathBuf>) -> Result<Vec<IncomingFile>> {
        let look = blocking(move || {
            let look = |path: PathBuf| (check(&path), path);
            Ok(paths.into_iter().map(look).collect::<Vec<_>>())
        });
        let mut files = Vec::new();
        for (size, path) in look.await? {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned());
            let name = name.as_deref().and_then(safe_filename);
            let mut file = IncomingFile {
                id: None,
                name: name.clone().unwrap_or_default(),
                size: 0,
                code: None,
            };
            match size {
                Ok(size) => {
                    let source = Source::Path(path);
                    let incoming = Incoming { name, size, source };
                    file.id = Some(self.compositions().expect_file(id, incoming)?);
                    file.size = size;
                }
                Err(error) => file.code = Some(error.code().to_owned()),
            }
            files.push(file);
        }
        Ok(files)
    }

    /// Starts to take a file from the page of a window, and returns its ID. Its content follows
    /// with [`Api::add_file_part`].
    pub fn start_file(&self, id: u32, name: &str, size: u64) -> Result<String> {
        if size > MAX_FILE_BYTES {
            return Err(Error::FileTooLarge);
        }
        let incoming = Incoming {
            name: safe_filename(name),
            size,
            source: Source::Parts(Vec::new()),
        };
        self.compositions().expect_file(id, incoming)
    }

    /// Takes the part of a file that starts at `offset`. They must come in their order.
    pub fn add_file_part(&self, id: u32, file_id: &str, offset: u64, part: &[u8]) -> Result<()> {
        self.compositions().with_file(id, file_id, |file| {
            let Source::Parts(data) = &mut file.source else {
                return Err(Error::FileUnreadable);
            };
            let start = data.len() as u64;
            if offset != start || start + part.len() as u64 > file.size {
                return Err(Error::FileUnreadable);
            }
            if data.is_empty() {
                // Growing step by step would copy it again and again.
                let size = usize::try_from(file.size).unwrap_or_default();
                data.try_reserve_exact(size)
                    .map_err(|_| Error::FileTooLarge)?;
            }
            data.extend_from_slice(part);
            Ok(())
        })?
    }

    /// Makes a file a part of the message. After an error, it has to be offered again.
    pub async fn finish_file(&self, id: u32, file_id: &str) -> Result<DraftAttachment> {
        let result = self.attach(id, file_id).await;
        self.compositions().forget_file(id, file_id);
        result
    }

    /// Stops adding a file. If it was added already, nothing happens.
    pub fn cancel_file(&self, id: u32, file_id: &str) {
        self.compositions().forget_file(id, file_id);
    }

    async fn attach(&self, id: u32, file_id: &str) -> Result<DraftAttachment> {
        let take = self.compositions().with_file(id, file_id, |file| {
            let source = std::mem::replace(&mut file.source, Source::Taken);
            (file.name.clone(), file.size, source)
        });
        let (name, size, source) = take?;
        let (api, wanted) = (self.clone(), file_id.to_owned());
        let is_wanted = move || api.compositions().with_file(id, &wanted, |_| ()).is_ok();
        let blobs = self.store().blobs().clone();
        let keep = blocking(move || {
            let data = match source {
                Source::Path(path) => read(&path, is_wanted)?,
                Source::Parts(data) if data.len() as u64 == size => data,
                Source::Parts(_) | Source::Taken => return Err(Error::FileUnreadable),
            };
            Ok((blobs.write(&data)?, data.len()))
        });
        let (blob_key, size) = keep.await?;
        let file = File {
            id: random_id(),
            kind: FileKind::Attachment,
            blob_key: blob_key.clone(),
            mime_type: mime_type(name.as_deref()),
            filename: name,
            size: i64::try_from(size).unwrap_or(i64::MAX),
        };
        let result = self.record(id, file_id, file).await;
        if result.is_err() {
            let blobs = self.store().blobs().clone();
            // Otherwise it is swept later.
            let _ = blocking(move || Ok(blobs.remove(&blob_key)?)).await;
        }
        result
    }

    async fn record(&self, id: u32, file_id: &str, file: File) -> Result<DraftAttachment> {
        let turn = self.compositions().turn(id)?;
        let _turn = turn.lock().await;
        self.compositions().with_file(id, file_id, |_| ())?;
        let draft_id = self.ensure_draft(id, None).await?;
        let attachment = DraftAttachment::of(&file);
        let attach = self
            .store()
            .write(move |tx| stored::attach(tx, draft_id, &file, now()));
        if attach.await? {
            Ok(attachment)
        } else {
            Err(Error::MessageNotFound)
        }
    }

    /// Reads an attachment of the message in a window, to open or save it.
    pub async fn draft_file(&self, id: u32, file_id: String) -> Result<DraftFile> {
        let draft_id = self.compositions().draft_id(id)?;
        let draft_id = draft_id.ok_or(Error::MessageNotFound)?;
        let find = self.store().read(move |tx| {
            let mut files = stored::files(tx, draft_id)?.into_iter();
            let file = files.find(|f| f.id == file_id && f.kind == FileKind::Attachment);
            Ok(file.zip(stored::get(tx, draft_id)?))
        });
        let (file, draft) = find.await?.ok_or(Error::MessageNotFound)?;
        let blobs = self.store().blobs().clone();
        let data = blocking(move || Ok(blobs.read(&file.blob_key)?)).await?;
        Ok(DraftFile {
            account_id: draft.content.account_id,
            id: file.id,
            name: file.filename,
            data,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_come_from_names() {
        for (name, expected) in [
            (Some("报告.PDF"), "application/pdf"),
            (Some("a.tar.gz"), "application/gzip"),
            (Some("照片.jpg"), "image/jpeg"),
            (Some("notes.txt"), "text/plain"),
            // These would not be encoded, or not as a file.
            (Some("mail.eml"), "application/octet-stream"),
            (Some("README"), "application/octet-stream"),
            (Some("a.未知"), "application/octet-stream"),
            (None, "application/octet-stream"),
        ] {
            assert_eq!(mime_type(name), expected, "{name:?}");
        }
    }
}
