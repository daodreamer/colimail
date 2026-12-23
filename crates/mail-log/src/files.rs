//! The files on the disk. Each has a number, and a new one is started when the last one is full, so
//! nothing has to be renamed while another program reads it.

use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

const PREFIX: &str = "colimail-";
const SUFFIX: &str = ".log";

#[derive(Clone, Copy)]
pub struct Limits {
    /// In bytes, for one file.
    pub file: u64,
    /// For all of them together.
    pub total: u64,
    /// Files that were last written longer ago are deleted.
    pub age: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            file: 1 << 20,
            total: 8 << 20,
            age: Duration::from_hours(30 * 24),
        }
    }
}

struct Existing {
    number: u64,
    path: PathBuf,
    size: u64,
    changed: SystemTime,
}

pub struct Files {
    directory: PathBuf,
    limits: Limits,
    number: u64,
    /// `None` if there is no room for another one.
    current: Option<File>,
    size: u64,
}

fn number(name: &str) -> Option<u64> {
    let digits = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    let is_number = digits.len() >= 6 && digits.bytes().all(|byte| byte.is_ascii_digit());
    is_number.then(|| digits.parse().ok())?
}

/// The oldest one first. Other files in the directory are not touched.
fn existing(directory: &Path) -> io::Result<Vec<Existing>> {
    let mut all = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let Some(number) = entry.file_name().to_str().and_then(number) else {
            continue;
        };
        // What the directory says about the size of an open file can be old on Windows.
        let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if metadata.is_file() {
            all.push(Existing {
                number,
                path: entry.path(),
                size: metadata.len(),
                changed: metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            });
        }
    }
    all.sort_by_key(|file| file.number);
    Ok(all)
}

/// The log files in a directory, the oldest one first. There can be none.
pub fn paths(directory: &Path) -> io::Result<Vec<PathBuf>> {
    match existing(directory) {
        Ok(files) => Ok(files.into_iter().map(|file| file.path).collect()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

impl Files {
    /// Continues the last file if it is not full.
    pub fn open(directory: &Path, limits: Limits) -> io::Result<Self> {
        fs::create_dir_all(directory)?;
        let mut files = Self {
            directory: directory.to_owned(),
            limits,
            number: 0,
            current: None,
            size: 0,
        };
        let mut all = files.clean()?;
        match all.pop() {
            Some(last) if last.size < limits.file => {
                let mut file = File::options().read(true).append(true).open(&last.path)?;
                files.size = last.size + complete(&mut file)?;
                files.number = last.number;
                files.current = Some(file);
            }
            last => {
                files.number = last.map_or(0, |last| last.number);
                files.next()?;
            }
        }
        Ok(files)
    }

    /// Deletes what is too old or too much, so that another file fits in. Returns what is left.
    fn clean(&self) -> io::Result<Vec<Existing>> {
        let mut all = existing(&self.directory)?;
        let mut size: u64 = all.iter().map(|file| file.size).sum();
        let now = SystemTime::now();
        all.retain(|file| {
            let is_old = now
                .duration_since(file.changed)
                .is_ok_and(|age| age > self.limits.age);
            let is_too_much = size + self.limits.file > self.limits.total;
            // Another program can keep it from being deleted. The next time may work.
            let is_gone = (is_old || is_too_much) && fs::remove_file(&file.path).is_ok();
            if is_gone {
                size -= file.size;
            }
            !is_gone
        });
        Ok(all)
    }

    /// Starts another file, unless there would be too much then.
    fn next(&mut self) -> io::Result<()> {
        self.current = None;
        let size: u64 = self.clean()?.iter().map(|file| file.size).sum();
        if size + self.limits.file > self.limits.total {
            return Err(io::ErrorKind::QuotaExceeded.into());
        }
        let number = self.number + 1;
        let path = self.directory.join(format!("{PREFIX}{number:06}{SUFFIX}"));
        self.current = Some(File::options().append(true).create_new(true).open(path)?);
        self.number = number;
        self.size = 0;
        Ok(())
    }

    pub fn write(&mut self, line: &str) -> io::Result<()> {
        let length = line.len() as u64;
        if self.current.is_none() || self.size + length > self.limits.file {
            self.next()?;
        }
        let file = self.current.as_mut().ok_or(io::ErrorKind::NotFound)?;
        // Counted also if it fails, because a part may have been written.
        self.size += length;
        file.write_all(line.as_bytes())
    }
}

/// If the last process has ended within a line, the next one must not continue it. Returns how much
/// was added.
fn complete(file: &mut File) -> io::Result<u64> {
    if file.seek(SeekFrom::End(0))? == 0 {
        return Ok(0);
    }
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0];
    file.read_exact(&mut last)?;
    if last == *b"\n" {
        return Ok(0);
    }
    file.write_all(b"\n")?;
    Ok(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits {
        file: 100,
        total: 350,
        age: Duration::from_hours(24),
    };

    fn sizes(directory: &Path) -> Vec<(u64, u64)> {
        let files = existing(directory).unwrap().into_iter();
        files.map(|file| (file.number, file.size)).collect()
    }

    #[test]
    fn the_files_never_get_larger_than_allowed() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("notes.txt"), [0; 1000]).unwrap();
        let mut files = Files::open(dir.path(), LIMITS).unwrap();
        for _ in 0..100 {
            files.write(&format!("{}\n", "x".repeat(39))).unwrap();
            let total: u64 = sizes(dir.path()).iter().map(|(_, size)| size).sum();
            assert!(total <= LIMITS.total, "{total}");
        }
        assert_eq!(sizes(dir.path()), [(47, 80), (48, 80), (49, 80), (50, 80)]);
        assert!(dir.path().join("notes.txt").exists());
    }

    #[test]
    fn a_new_process_continues_the_last_file() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("colimail-000007.log"), "cut o").unwrap();
        let mut files = Files::open(dir.path(), LIMITS).unwrap();
        files.write("next\n").unwrap();
        let text = fs::read_to_string(dir.path().join("colimail-000007.log")).unwrap();
        assert_eq!(text, "cut o\nnext\n");
        drop(files);

        fs::write(dir.path().join("colimail-000007.log"), [b'\n'; 100]).unwrap();
        Files::open(dir.path(), LIMITS).unwrap();
        assert_eq!(sizes(dir.path()), [(7, 100), (8, 0)]);
    }

    #[test]
    fn old_files_are_deleted() {
        let dir = tempfile::tempdir().unwrap();
        for (number, days) in [(1, 3), (2, 2), (3, 0)] {
            let path = dir.path().join(format!("colimail-{number:06}.log"));
            fs::write(&path, "x\n").unwrap();
            let changed = SystemTime::now() - Duration::from_hours(24 * days);
            let file = File::options().write(true).open(path).unwrap();
            file.set_modified(changed).unwrap();
        }
        Files::open(dir.path(), LIMITS).unwrap();
        assert_eq!(sizes(dir.path()), [(3, 2)]);
    }

    /// A directory of that name cannot be replaced by a file, whoever is asking.
    #[test]
    fn writing_goes_on_when_the_problem_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let mut files = Files::open(dir.path(), LIMITS).unwrap();
        let line = "x".repeat(90);
        files.write(&line).unwrap();
        let obstacle = dir.path().join("colimail-000002.log");
        fs::create_dir(&obstacle).unwrap();
        files.write(&line).unwrap_err();
        fs::remove_dir(&obstacle).unwrap();
        files.write(&line).unwrap();
        assert_eq!(sizes(dir.path()), [(1, 90), (2, 90)]);
    }

    #[cfg(windows)]
    #[test]
    fn files_that_cannot_be_deleted_count_as_well() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = tempfile::tempdir().unwrap();
        let mut files = Files::open(dir.path(), LIMITS).unwrap();
        let line = "x".repeat(100);
        let mut kept = Vec::new();
        for number in 1..=3 {
            files.write(&line).unwrap();
            let path = dir.path().join(format!("colimail-{number:06}.log"));
            // Others may read and write it, but not delete it.
            kept.push(File::options().read(true).share_mode(3).open(path).unwrap());
        }
        files.write(&line).unwrap_err();
        assert_eq!(sizes(dir.path()), [(1, 100), (2, 100), (3, 100)]);
        drop(kept);
        files.write(&line).unwrap();
        assert_eq!(sizes(dir.path()), [(2, 100), (3, 100), (4, 100)]);
    }
}
