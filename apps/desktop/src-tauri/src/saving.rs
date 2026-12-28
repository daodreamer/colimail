//! Saves all attachments of a message into a directory that the user chooses (DESIGN.md section 7).
//! Nothing that is there is ever replaced, and nobody gets to see half a file: each one is written
//! under a name of its own and gets the real one when it is complete, but only if that is free then.
//!
//! This goes on without the window. Pages know what to save by its ID, and get to know how far it is
//! and what did not work, but not where it goes.

use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
    sync::{
        Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use mail_engine::{
    Error, Result,
    api::Api,
    filename_key, numbered_filename, safe_filename,
    saves::{SaveResult, SaveView, UnsavedFile},
};
use tauri::{AppHandle, Emitter, Manager, State as Managed, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use tempfile::NamedTempFile;
use tracing::{info, warn};

use crate::{
    Answer, blocking,
    files::{Attached, mark, mark_of},
};

/// Tells the pages that [`query_saves`] has something else.
const EVENT: &str = "saving";
/// How much is written before looking whether the application ends.
const CHUNK: usize = 1 << 20;
/// How long the end of the application waits for a file that is just being written. This is only used
/// up if the disk does not answer.
const LAST_MOMENT: Duration = Duration::from_secs(3);

/// An attachment that is to be saved.
#[derive(Clone)]
struct Wanted {
    id: i64,
    name: Option<String>,
}

struct Job {
    id: i64,
    message_id: i64,
    folder: PathBuf,
    is_running: bool,
    /// What this run is about, in the order in which it is saved.
    files: Vec<Wanted>,
    done: usize,
    /// What has not worked in this run.
    failing: Vec<(Wanted, &'static str)>,
    /// What had not worked when the last run was over. This is what pages show.
    failed: Vec<(Wanted, &'static str)>,
}

#[derive(Default)]
struct State {
    last_id: i64,
    /// Whether the user is asked for a directory.
    is_choosing: bool,
    /// How many threads are writing files.
    writing: usize,
    /// How many runs have ended with files that were not saved.
    failures: usize,
    jobs: Vec<Job>,
}

pub struct Saves {
    /// Says where files are being written, for the case that the process is killed.
    notes: PathBuf,
    state: Mutex<State>,
    /// Notified when a thread has stopped writing.
    stopped: Condvar,
    is_over: AtomicBool,
}

/// Undoes something in the state, even after a panic.
struct Guard<'a> {
    saves: &'a Saves,
    undo: fn(&mut State),
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        (self.undo)(&mut self.saves.state());
        self.saves.stopped.notify_all();
    }
}

impl Saves {
    /// Deletes what a process that was killed has left in the directories of the user.
    pub fn new(data_dir: &Path) -> Self {
        let notes = data_dir.join("saving");
        let left: Vec<_> = fs::read_dir(&notes)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .collect();
        if !left.is_empty() {
            // The directory can be on another computer that does not answer.
            thread::spawn(move || left.iter().for_each(|note| clean_up(note)));
        }
        Self {
            notes,
            state: Mutex::default(),
            stopped: Condvar::new(),
            is_over: AtomicBool::new(false),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is_running(&self) -> bool {
        self.state().jobs.iter().any(|job| job.is_running)
    }

    /// Changes when something could not be saved.
    pub fn failures(&self) -> usize {
        self.state().failures
    }

    /// Stops writing, without leaving a part of a file. Nothing is saved anymore.
    pub fn finish(&self) {
        self.is_over.store(true, Ordering::Relaxed);
        let wait = self
            .stopped
            .wait_timeout_while(self.state(), LAST_MOMENT, |state| state.writing > 0);
        if wait.is_ok_and(|(_, timeout)| timeout.timed_out()) {
            warn!("a file is still being written");
        }
    }

    fn view(&self) -> Vec<SaveView> {
        let view = |job: &Job| SaveView {
            id: job.id,
            message_id: job.message_id,
            is_running: job.is_running,
            done: job.done,
            total: job.files.len(),
            failed: job
                .failed
                .iter()
                .map(|(file, code)| UnsavedFile {
                    name: file.name.clone(),
                    code: (*code).to_owned(),
                })
                .collect(),
        };
        self.state().jobs.iter().map(view).collect()
    }

    /// Hold the result while the user is asked for a directory. `None` if that would be the second
    /// question, or if the message is being saved.
    fn choose(&self, message_id: i64) -> Option<Guard<'_>> {
        let mut state = self.state();
        let is_busy = |job: &Job| job.is_running && job.message_id == message_id;
        if state.is_choosing || state.jobs.iter().any(is_busy) {
            return None;
        }
        state.is_choosing = true;
        Some(Guard {
            saves: self,
            undo: |state| state.is_choosing = false,
        })
    }

    /// Starts a run, which has to be ended with [`Self::end`]. It replaces what did not work before
    /// with this message. `None` if there is one already.
    fn begin(&self, message_id: i64, files: Vec<Wanted>, folder: PathBuf) -> Option<i64> {
        let mut state = self.state();
        let is_same = |job: &Job| job.message_id == message_id;
        if state.jobs.iter().any(|job| is_same(job) && job.is_running) {
            return None;
        }
        state.jobs.retain(|job| !is_same(job));
        state.last_id += 1;
        let id = state.last_id;
        state.jobs.push(Job {
            id,
            message_id,
            folder,
            is_running: true,
            files,
            done: 0,
            failing: Vec::new(),
            failed: Vec::new(),
        });
        Some(id)
    }

    /// Starts another run with what has not worked, in another directory if there is one here.
    /// Returns whether there is something to do.
    fn begin_again(&self, id: i64, folder: Option<PathBuf>) -> bool {
        let mut state = self.state();
        let Some(job) = state.jobs.iter_mut().find(|job| job.id == id) else {
            return false;
        };
        if job.is_running {
            return false;
        }
        job.is_running = true;
        job.files = job.failed.iter().map(|(file, _)| file.clone()).collect();
        job.done = 0;
        if let Some(folder) = folder {
            job.folder = folder;
        }
        true
    }

    fn with_job<T>(&self, id: i64, work: impl FnOnce(&mut Job) -> T) -> Option<T> {
        self.state()
            .jobs
            .iter_mut()
            .find(|job| job.id == id)
            .map(work)
    }

    /// One more file is finished.
    fn step(&self, id: i64, problem: Option<&'static str>) {
        self.with_job(id, |job| {
            let file = job.files.get(job.done).cloned();
            if let (Some(file), Some(code)) = (file, problem) {
                job.failing.push((file, code));
            }
            job.done += 1;
        });
    }

    /// Everything that is not finished has the same problem.
    fn fail(&self, id: i64, error: &Error) {
        self.with_job(id, |job| {
            let rest = job.files.iter().skip(job.done).cloned();
            job.failing.extend(rest.map(|file| (file, error.code())));
            job.done = job.files.len();
        });
    }

    fn end(&self, id: i64) -> SaveResult {
        let mut state = self.state();
        let Some(index) = state.jobs.iter().position(|job| job.id == id) else {
            return SaveResult {
                saved: 0,
                failed: 0,
            };
        };
        let job = &mut state.jobs[index];
        job.is_running = false;
        job.failed = std::mem::take(&mut job.failing);
        let failed = job.failed.len();
        let saved = job.done - failed;
        let code = job.failed.first().map(|(_, code)| *code);
        info!(
            message = job.message_id,
            saved, failed, code, "attachments saved"
        );
        if failed == 0 {
            state.jobs.remove(index);
        } else {
            state.failures += 1;
        }
        SaveResult { saved, failed }
    }

    /// Forgets what did not work.
    fn dismiss(&self, id: i64) {
        let mut state = self.state();
        state.jobs.retain(|job| job.id != id || job.is_running);
    }

    /// Writes the files of a run, whose order must be the one of the run.
    fn write(&self, id: i64, files: &[Attached], tell: impl Fn()) {
        self.write_with(id, files, tell, |file, data| self.fill(file, data));
    }

    fn write_with(
        &self,
        id: i64,
        files: &[Attached],
        tell: impl Fn(),
        fill: impl Fn(&mut File, &[u8]) -> io::Result<()>,
    ) {
        let Some(path) = self.with_job(id, |job| job.folder.clone()) else {
            return;
        };
        self.state().writing += 1;
        let _writing = Guard {
            saves: self,
            undo: |state| state.writing -= 1,
        };
        // The other order would let the application end while this begins.
        if self.is_over.load(Ordering::Relaxed) {
            return;
        }
        let key = random_key();
        let note = self.note(&key, &path);
        let mut folder = Folder::new(path, temporary_name(&key));
        for file in files {
            let result = folder.put(file.name(), |target| fill(target, file.data()));
            match result {
                Ok(()) => self.step(id, None),
                Err(_) if self.is_over.load(Ordering::Relaxed) => break,
                Err(error @ (Error::DirectoryMissing | Error::DirectoryProtected)) => {
                    // The same would happen to all others, and each could take a while.
                    self.fail(id, &error);
                    break;
                }
                Err(error) => self.step(id, Some(error.code())),
            }
            tell();
        }
        if let Some(note) = note {
            let _ = fs::remove_file(note);
        }
    }

    fn fill(&self, file: &mut File, data: &[u8]) -> io::Result<()> {
        for chunk in data.chunks(CHUNK) {
            if self.is_over.load(Ordering::Relaxed) {
                return Err(ErrorKind::Interrupted.into());
            }
            file.write_all(chunk)?;
        }
        Ok(())
    }

    /// Remembers on the disk where files are written, as long as this goes on. Saving also works if
    /// that does not.
    fn note(&self, key: &str, folder: &Path) -> Option<PathBuf> {
        let note = self.notes.join(key);
        fs::create_dir_all(&self.notes).ok()?;
        fs::write(&note, folder.to_str()?).ok()?;
        Some(note)
    }
}

/// Only names of this form are ever deleted.
fn temporary_name(key: &str) -> String {
    format!(".colimail-{key}.tmp")
}

fn random_key() -> String {
    let number = getrandom::u64().unwrap_or_default();
    format!("{number:016x}")
}

fn clean_up(note: &Path) {
    let key = note.file_name().and_then(|name| name.to_str());
    let is_key = |key: &&str| key.len() == 16 && key.bytes().all(|b| b.is_ascii_hexdigit());
    let (Some(key), Ok(folder)) = (key.filter(is_key), fs::read_to_string(note)) else {
        return;
    };
    let file = Path::new(&folder).join(temporary_name(key));
    let _ = fs::remove_file(mark_of(&file));
    let is_gone = match fs::remove_file(file) {
        Ok(()) => true,
        // Unless the disk is not here now.
        Err(error) => error.kind() == ErrorKind::NotFound && Path::new(&folder).is_dir(),
    };
    if is_gone {
        let _ = fs::remove_file(note);
    }
}

/// Where the user wants the files.
struct Folder {
    path: PathBuf,
    /// Whether the path has no links in it, so that there must be none later either.
    is_real: bool,
    /// Only one file is written at a time.
    temporary: String,
    /// The [`filename_key`] of everything that is there.
    taken: HashSet<String>,
}

impl Folder {
    fn new(path: PathBuf, temporary: String) -> Self {
        let names = fs::read_dir(&path).into_iter().flatten().flatten();
        let taken = names
            .filter_map(|entry| Some(filename_key(entry.file_name().to_str()?)))
            .collect();
        Self {
            is_real: is_real(&path),
            path,
            temporary,
            taken,
        }
    }

    /// Saves a file under its name, or with a number if that is taken. If this fails, nothing is left.
    fn put(&mut self, name: &str, fill: impl FnOnce(&mut File) -> io::Result<()>) -> Result<()> {
        let file = self.create().map_err(|error| match error.kind() {
            ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
                Error::DirectoryProtected
            }
            _ => self.explain(error),
        })?;
        let result = self.complete(file, name, fill);
        // The mark can be a file of its own, such as in directories of WSL. It has the name of the
        // temporary one, which is gone now.
        if fs::remove_file(mark_of(&self.path.join(&self.temporary))).is_ok()
            && let Ok(path) = &result
        {
            let _ = mark(path);
        }
        result.map(drop).map_err(|error| self.explain(error))
    }

    fn create(&self) -> io::Result<NamedTempFile> {
        self.check()?;
        let mut builder = tempfile::Builder::new();
        builder.prefix(&self.temporary).rand_bytes(0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // As for all other files. The system takes away what the user does not want.
            builder.permissions(fs::Permissions::from_mode(0o666));
        }
        builder.tempfile_in(&self.path)
    }

    fn complete(
        &mut self,
        mut file: NamedTempFile,
        name: &str,
        fill: impl FnOnce(&mut File) -> io::Result<()>,
    ) -> io::Result<PathBuf> {
        // The name was made safe when the message was parsed. An older version may have done that.
        let name = safe_filename(name);
        let name = name.as_deref().unwrap_or(Attached::UNNAMED);
        fill(file.as_file_mut())?;
        // Some disks only say now that they are full.
        match file.as_file().sync_all() {
            Err(error)
                if !matches!(
                    error.kind(),
                    ErrorKind::Unsupported | ErrorKind::InvalidInput
                ) =>
            {
                return Err(error);
            }
            _ => {}
        }
        match mark(file.path()) {
            // The file would seem to come from this computer.
            Err(error) if error.kind() == ErrorKind::StorageFull => return Err(error),
            // Some file systems cannot store the mark. The file is what the user asked for.
            _ => {}
        }
        for number in 1.. {
            let name = match number {
                1 => name.to_owned(),
                _ => numbered_filename(name, number),
            };
            if !self.taken.insert(filename_key(&name)) {
                continue;
            }
            self.check()?;
            let path = self.path.join(&name);
            match place(file, &path) {
                Ok(()) => return Ok(path),
                // Another program was faster.
                Err((back, error)) if error.kind() == ErrorKind::AlreadyExists => file = back,
                Err((_, error)) => {
                    self.taken.remove(&filename_key(&name));
                    return Err(error);
                }
            }
        }
        Err(ErrorKind::AlreadyExists.into())
    }

    /// Somebody could have put a link to another place there.
    fn check(&self) -> io::Result<()> {
        if self.is_real && !is_real(&self.path) {
            return Err(ErrorKind::NotFound.into());
        }
        Ok(())
    }

    fn explain(&self, error: io::Error) -> Error {
        if self.check().is_err() || !self.path.is_dir() {
            return Error::DirectoryMissing;
        }
        Error::File(error)
    }
}

fn is_real(path: &Path) -> bool {
    fs::canonicalize(path).is_ok_and(|real| real == path)
}

type Unplaced = (NamedTempFile, io::Error);

/// Gives a complete file its name, unless there is something with this name. The system decides that at
/// the same moment, so that nothing of another program can be lost.
#[cfg(windows)]
fn place(mut file: NamedTempFile, target: &Path) -> std::result::Result<(), Unplaced> {
    const PAUSE: Duration = Duration::from_millis(50);
    /// `ERROR_ACCESS_DENIED` and `ERROR_SHARING_VIOLATION`.
    const IN_USE: [i32; 2] = [5, 32];
    let mut tries = 20;
    loop {
        match file.persist_noclobber(target) {
            Ok(_) => return Ok(()),
            Err(error) => {
                let code = error.error.raw_os_error();
                tries -= 1;
                if tries == 0 || !code.is_some_and(|code| IN_USE.contains(&code)) {
                    return Err((error.file, error.error));
                }
                // Usually, a virus scanner looks at the new file.
                file = error.file;
                thread::sleep(PAUSE);
            }
        }
    }
}

#[cfg(not(windows))]
fn place(file: NamedTempFile, target: &Path) -> std::result::Result<(), Unplaced> {
    let error = match file.persist_noclobber(target) {
        Ok(_) => return Ok(()),
        Err(error) => error,
    };
    if matches!(
        error.error.kind(),
        ErrorKind::AlreadyExists | ErrorKind::NotFound
    ) {
        return Err((error.file, error.error));
    }
    // Some file systems, such as those of memory cards, can do neither of the two ways to rename a file
    // without replacing another. There, an empty file of our own holds the name.
    if let Err(problem) = File::create_new(target) {
        return Err((error.file, problem));
    }
    error.file.persist(target).map(drop).map_err(|error| {
        let _ = fs::remove_file(target);
        (error.file, error.error)
    })
}

fn tell(app: &AppHandle) {
    // Only fails if the window is gone, and then nobody needs it.
    let _ = app.emit(EVENT, ());
}

/// `None` if the user does not want to, or is asked already.
async fn choose_folder(window: WebviewWindow, message_id: i64) -> Result<Option<PathBuf>> {
    let work = move || {
        let saves = window.state::<Saves>();
        let Some(_choice) = saves.choose(message_id) else {
            return Ok(None);
        };
        let dialog = window.dialog().file().set_parent(&window);
        let chosen = dialog.blocking_pick_folder();
        let path = chosen.and_then(|path| path.into_path().ok());
        // This is where the user wants the files, wherever a link leads later. On Windows, it also
        // allows long paths.
        Ok(path.map(|path| fs::canonicalize(&path).unwrap_or(path)))
    };
    blocking(work).await
}

/// Goes on if nobody waits for it, for example because the window was closed.
async fn run(app: AppHandle, api: Api, id: i64) -> Result<SaveResult> {
    let work = async move {
        tell(&app);
        let saves = app.state::<Saves>();
        let wanted = saves.with_job(id, |job| {
            let ids = job.files.iter().map(|file| file.id).collect();
            (job.message_id, ids)
        });
        let (message_id, ids) = wanted.unwrap_or_default();
        let written = match api.attachments(message_id, ids).await {
            Ok(files) => {
                let app = app.clone();
                let write = move || {
                    let files: Vec<_> = files.into_iter().map(Attached::from).collect();
                    app.state::<Saves>().write(id, &files, || tell(&app));
                    Ok(())
                };
                blocking(write).await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = written {
            saves.fail(id, &error);
        }
        let result = saves.end(id);
        tell(&app);
        result
    };
    tauri::async_runtime::spawn(work)
        .await
        .map_err(|_| Error::Panicked)
}

#[tauri::command]
pub fn query_saves(saves: Managed<'_, Saves>) -> Vec<SaveView> {
    saves.view()
}

/// Asks for a directory and saves attachments of a message there. Returns when that is over, or `None`
/// if nothing was started.
#[tauri::command]
pub async fn action_save_attachments(
    window: WebviewWindow,
    api: Managed<'_, Api>,
    message_id: i64,
    attachment_ids: Vec<i64>,
) -> Answer<Option<SaveResult>> {
    let files = api.attachment_list(message_id, attachment_ids).await?;
    let files: Vec<_> = files
        .into_iter()
        .map(|file| Wanted {
            id: file.id,
            name: file.filename,
        })
        .collect();
    let app = window.app_handle().clone();
    let Some(folder) = choose_folder(window, message_id).await? else {
        return Ok(None);
    };
    let Some(id) = app.state::<Saves>().begin(message_id, files, folder) else {
        return Ok(None);
    };
    Ok(Some(run(app, api.inner().clone(), id).await?))
}

/// Tries again what was not saved, in the same directory or in another one that the user chooses.
#[tauri::command]
pub async fn action_save_again(
    window: WebviewWindow,
    api: Managed<'_, Api>,
    id: i64,
    elsewhere: bool,
) -> Answer<Option<SaveResult>> {
    let app = window.app_handle().clone();
    let saves = app.state::<Saves>();
    let mut folder = None;
    if elsewhere {
        let Some(message_id) = saves.with_job(id, |job| job.message_id) else {
            return Ok(None);
        };
        folder = choose_folder(window, message_id).await?;
        if folder.is_none() {
            return Ok(None);
        }
    }
    if !saves.begin_again(id, folder) {
        return Ok(None);
    }
    Ok(Some(run(app.clone(), api.inner().clone(), id).await?))
}

#[tauri::command]
pub fn action_dismiss_save(app: AppHandle, saves: Managed<'_, Saves>, id: i64) {
    saves.dismiss(id);
    tell(&app);
}

#[cfg(test)]
#[path = "saving_tests.rs"]
mod tests;
