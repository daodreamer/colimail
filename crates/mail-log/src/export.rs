//! One file with all logs, for somebody who is to help.

use std::{
    fs::File,
    io::{self, Cursor, Read, Write},
    path::Path,
    time::Duration,
};

use chrono::{Datelike, Timelike, Utc};
use zip::{CompressionMethod, DateTime, ZipWriter, write::SimpleFileOptions};

use crate::files::{self, Limits};

/// How long the last lines can take to be written.
const PATIENCE: Duration = Duration::from_secs(2);
const ABOUT: &str = "about.txt";

fn now() -> Option<DateTime> {
    let now = Utc::now();
    let part = |value: u32| u8::try_from(value).ok();
    DateTime::from_date_and_time(
        u16::try_from(now.year()).ok()?,
        part(now.month())?,
        part(now.day())?,
        part(now.hour())?,
        part(now.minute())?,
        part(now.second())?,
    )
    .ok()
}

/// How to call an exported file.
pub fn export_name() -> String {
    format!("colimail-logs-{}.zip", Utc::now().date_naive())
}

/// Returns a ZIP file with `about` and the log files of the directory. Nothing else there gets into
/// it. The directory does not have to exist.
pub fn export(directory: &Path, about: &str) -> io::Result<Vec<u8>> {
    crate::flush(PATIENCE);
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(now().unwrap_or_default());
    let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
    archive.start_file(ABOUT, options)?;
    archive.write_all(about.as_bytes())?;
    for path in files::paths(directory)? {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let file = match File::open(&path) {
            Ok(file) => file,
            // It was the oldest one, and there is a new one now.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let mut text = Vec::new();
        file.take(2 * Limits::default().file)
            .read_to_end(&mut text)?;
        archive.start_file(name, options)?;
        archive.write_all(&text)?;
    }
    Ok(archive.finish()?.into_inner())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use zip::ZipArchive;

    use super::*;

    fn unpack(data: Vec<u8>) -> Vec<(String, String)> {
        let mut archive = ZipArchive::new(Cursor::new(data)).unwrap();
        (0..archive.len())
            .map(|index| {
                let mut file = archive.by_index(index).unwrap();
                let mut text = String::new();
                file.read_to_string(&mut text).unwrap();
                (file.name().unwrap().into_owned(), text)
            })
            .collect()
    }

    #[test]
    fn only_logs_are_exported() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        let about = ("about.txt".to_owned(), "about".to_owned());
        let only_about = export(&logs, "about").unwrap();
        assert_eq!(unpack(only_about), std::slice::from_ref(&about));

        fs::create_dir(&logs).unwrap();
        for file in [
            "mail.db",
            "master-key",
            "logs/other.log",
            "logs/colimail-x.log",
        ] {
            fs::write(dir.path().join(file), "private").unwrap();
        }
        fs::create_dir(logs.join("colimail-000009.log")).unwrap();
        for number in [2, 10, 1] {
            let name = format!("colimail-{number:06}.log");
            fs::write(logs.join(name), format!("line {number}\n")).unwrap();
        }
        let log = |number| {
            (
                format!("colimail-{number:06}.log"),
                format!("line {number}\n"),
            )
        };
        let files = unpack(export(&logs, "about").unwrap());
        assert_eq!(files, [about, log(1), log(2), log(10)]);
    }
}
