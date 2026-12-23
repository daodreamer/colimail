//! New versions of the application (DESIGN.md section 12). It looks for them by itself, but the user
//! decides when to download and install them. Installing ends the application, so it goes the same
//! way as quitting (`quit.rs`): nothing that was written or has to be sent is lost.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime},
};

use mail_engine::{
    api::Api,
    edition::Edition,
    updates::{UpdateState, UpdateStep},
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, Runtime, State};
use tauri_plugin_updater::{Error, Update, UpdaterExt};
use tokio::time::{Instant, sleep};
use tracing::{error, info, warn};

use crate::{message_view, notifications, quit, startup};

/// Tells the main window that the state has changed.
const EVENT: &str = "update";
/// Remembers what the next start has to know.
const FILE: &str = "update.json";

/// The start of the application has enough to do.
const FIRST_CHECK: Duration = Duration::from_secs(30);
const INTERVAL: Duration = Duration::from_hours(24);
/// How soon to try again if it did not work.
const RETRY: Duration = Duration::from_hours(1);
/// How often to look whether it is time. The computer can sleep meanwhile, and the user can change
/// the setting.
const PAUSE: Duration = Duration::from_mins(5);

/// How long the server can take to answer.
const PATIENCE: Duration = Duration::from_secs(30);
/// Pages need not know every byte.
const PROGRESS: Duration = Duration::from_millis(200);

/// What has to survive the end of the process.
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Notes {
    /// Installing this version has begun.
    installing: Option<String>,
    /// Why that did not work, if the application itself has noticed it.
    code: Option<String>,
    /// The user was told about this version while there was no window.
    notified: Option<String>,
}

impl Notes {
    fn read(file: &Path) -> Self {
        let text = fs::read_to_string(file).ok();
        text.and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Without it, the user only gets less information.
    fn write(&self, file: &Path) {
        let text = serde_json::to_string(self).expect("plain values serialize");
        if fs::write(file, text).is_err() {
            warn!("cannot remember the state of the update");
        }
    }
}

/// What has come of an installation that the last process had started.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    None,
    Installed,
    Failed { version: String, code: String },
}

fn outcome(notes: &mut Notes, running: &str) -> Outcome {
    let Some(version) = notes.installing.take() else {
        return Outcome::None;
    };
    let code = notes.code.take();
    if version == running {
        return Outcome::Installed;
    }
    // The installer does not say why, for example if the user has not allowed it.
    let code = code.unwrap_or_else(|| "update_not_installed".to_owned());
    Outcome::Failed { version, code }
}

#[derive(Default)]
struct Inner {
    state: UpdateState,
    /// What the server has offered.
    update: Option<Update>,
    /// The verified installer.
    file: Option<Vec<u8>>,
}

pub struct Updates {
    inner: Mutex<Inner>,
    file: PathBuf,
}

impl Updates {
    fn guard(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn state(&self) -> UpdateState {
        self.guard().state.clone()
    }
}

/// Call this before the first window is opened. Returns whether the application was just updated.
pub fn prepare(app: &AppHandle, data_dir: &Path) -> bool {
    let file = data_dir.join(FILE);
    let mut state = UpdateState::Unsupported;
    let mut was_updated = false;
    if Edition::of_identifier(&app.config().identifier) == Edition::Release {
        state = UpdateState::Unknown;
        let mut notes = Notes::read(&file);
        match outcome(&mut notes, &app.package_info().version.to_string()) {
            Outcome::None => {}
            Outcome::Installed => {
                info!("the update was installed");
                was_updated = true;
                notes.write(&file);
            }
            Outcome::Failed { version, code } => {
                warn!(code, "the update was not installed");
                notes.write(&file);
                state = UpdateState::Failed {
                    step: UpdateStep::Install,
                    code,
                    version: Some(version),
                };
            }
        }
    }
    app.manage(Updates {
        inner: Mutex::new(Inner {
            state,
            ..Inner::default()
        }),
        file,
    });
    was_updated
}

/// Messages of the updater can quote addresses and paths, so only this goes into the log.
fn code(error: &Error) -> &'static str {
    match error {
        Error::Reqwest(_) | Error::Network(_) => "update_unreachable",
        Error::Minisign(_)
        | Error::Base64(_)
        | Error::SignatureUtf8(_)
        | Error::SignedVersionMismatch { .. }
        | Error::MissingSignedVersion => "update_untrusted",
        Error::AuthenticationFailed
        | Error::DebInstallFailed
        | Error::PackageInstallFailed
        | Error::Io(_)
        | Error::TempDirNotFound
        | Error::TempDirNotOnSameMountPoint
        | Error::PreviousAppNotRestored(_) => "update_not_installed",
        // The server has something else than expected, for example nothing for this system.
        _ => "update_unavailable",
    }
}

async fn find<R: Runtime>(app: &AppHandle<R>) -> Result<Option<Update>, Error> {
    let updater = app
        .updater_builder()
        .timeout(PATIENCE)
        // The download may take as long as it needs, but not hang.
        .configure_client(|client| client.connect_timeout(PATIENCE).read_timeout(PATIENCE))
        .build()?;
    let mut update = updater.check().await?;
    if let Some(update) = &mut update {
        update.timeout = None;
    }
    Ok(update)
}

/// Returns the installer once its signature was verified. `report` gets the progress in percent.
async fn fetch(update: &Update, mut report: impl FnMut(Option<u8>)) -> Result<Vec<u8>, Error> {
    let mut received: u64 = 0;
    let mut last = Instant::now();
    let count = |length: usize, total: Option<u64>| {
        received += length as u64;
        if last.elapsed() >= PROGRESS {
            last = Instant::now();
            let total = total.filter(|&total| total > 0);
            report(total.map(|total| (received * 100 / total).min(100) as u8));
        }
    };
    update.download(count, || {}).await
}

fn set(app: &AppHandle, state: UpdateState) {
    app.state::<Updates>().guard().state = state;
    // Only fails if there is no window.
    let _ = app.emit(EVENT, ());
}

/// Looks for a new version, unless one is being downloaded or installed. Returns whether the server
/// has answered. What went wrong is only shown if the user has asked.
async fn check(app: &AppHandle, is_asked: bool) -> bool {
    let updates = app.state::<Updates>();
    let before = {
        let mut inner = updates.guard();
        let is_busy = matches!(
            inner.state,
            UpdateState::Unsupported
                | UpdateState::Checking
                | UpdateState::Downloading { .. }
                | UpdateState::Ready { .. }
                | UpdateState::Installing { .. }
        );
        if is_busy {
            return true;
        }
        if is_asked {
            std::mem::replace(&mut inner.state, UpdateState::Checking)
        } else {
            inner.state.clone()
        }
    };
    let _ = app.emit(EVENT, ());
    let result = find(app).await;
    let has_answer = result.is_ok();
    // The user may have started something meanwhile.
    if !is_asked && updates.state() != before {
        return has_answer;
    }
    match result {
        Ok(Some(update)) => {
            let version = update.version.clone();
            info!("there is an update");
            updates.guard().update = Some(update);
            // The user should still see that installing it has failed.
            let is_known = matches!(&before, UpdateState::Failed { step, version: Some(known), .. }
                if step != &UpdateStep::Check && *known == version);
            if is_known && !is_asked {
                set(app, before);
            } else {
                set(app, UpdateState::Available { version });
            }
        }
        Ok(None) => {
            updates.guard().update = None;
            set(app, UpdateState::Current);
        }
        Err(error) => {
            let code = code(&error);
            warn!(code, "cannot look for updates");
            if is_asked {
                let step = UpdateStep::Check;
                let code = code.to_owned();
                let version = None;
                set(
                    app,
                    UpdateState::Failed {
                        step,
                        code,
                        version,
                    },
                );
            }
        }
    }
    has_answer
}

/// Keeps looking for new versions while the application runs. Must be called once the data is open,
/// because that has the setting.
pub fn start(app: &AppHandle) {
    if app.state::<Updates>().state() == UpdateState::Unsupported {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        sleep(FIRST_CHECK).await;
        let mut next = SystemTime::UNIX_EPOCH;
        loop {
            let preferences = app.state::<Api>().query_preferences().await;
            let is_wanted = preferences.is_ok_and(|preferences| preferences.check_updates);
            let now = SystemTime::now();
            // The clock may have been set back.
            let is_time = next <= now || next > now + INTERVAL;
            if is_wanted && is_time {
                let wait = if check(&app, false).await {
                    INTERVAL
                } else {
                    RETRY
                };
                next = SystemTime::now() + wait;
                notify(&app);
            }
            sleep(PAUSE).await;
        }
    });
}

/// Without a window, nobody would see it.
fn notify(app: &AppHandle) {
    let updates = app.state::<Updates>();
    let UpdateState::Available { version } = updates.state() else {
        return;
    };
    let mut notes = Notes::read(&updates.file);
    if message_view::window(app).is_some() || notes.notified.as_ref() == Some(&version) {
        return;
    }
    notifications::show_update(app, &version);
    notes.notified = Some(version);
    notes.write(&updates.file);
}

#[tauri::command]
pub fn query_update(updates: State<'_, Updates>) -> UpdateState {
    updates.state()
}

#[tauri::command]
pub async fn action_check_update(app: AppHandle) {
    check(&app, true).await;
}

/// Does nothing if there is nothing to download.
#[tauri::command]
pub async fn action_download_update(app: AppHandle) {
    let may_download = |state: &UpdateState| {
        matches!(
            state,
            UpdateState::Available { .. } | UpdateState::Failed { .. }
        )
    };
    let updates = app.state::<Updates>();
    // After a failed installation, this process has not asked the server yet.
    let is_unknown = {
        let inner = updates.guard();
        inner.update.is_none() && may_download(&inner.state)
    };
    if is_unknown {
        check(&app, true).await;
    }
    let update = {
        let mut inner = updates.guard();
        let Some(update) = inner.update.clone().filter(|_| may_download(&inner.state)) else {
            return;
        };
        inner.state = UpdateState::Downloading {
            version: update.version.clone(),
            progress: None,
        };
        update
    };
    let _ = app.emit(EVENT, ());
    let version = update.version.clone();
    let report = |progress| {
        let version = version.clone();
        set(&app, UpdateState::Downloading { version, progress });
    };
    match fetch(&update, report).await {
        Ok(file) => {
            info!("the update was downloaded");
            updates.guard().file = Some(file);
            set(&app, UpdateState::Ready { version });
        }
        Err(error) => {
            let code = code(&error).to_owned();
            warn!(code, "cannot download the update");
            let step = UpdateStep::Download;
            let version = Some(version);
            set(
                &app,
                UpdateState::Failed {
                    step,
                    code,
                    version,
                },
            );
        }
    }
}

/// Ends the application as if the user had quit, and installs the update then. If the user decides
/// to go on, the update stays ready.
#[tauri::command]
pub fn action_install_update(app: AppHandle, updates: State<'_, Updates>) {
    if matches!(updates.state(), UpdateState::Ready { .. }) {
        quit::request_for_update(&app);
    }
}

/// Installs the update and starts the new version. Everything that the application had to do is
/// done. This does not return: on Windows, the installer starts the new version.
pub fn install(app: &AppHandle) {
    let updates = app.state::<Updates>();
    let (update, file) = {
        let mut inner = updates.guard();
        (inner.update.take(), inner.file.take())
    };
    let (Some(update), Some(file)) = (update, file) else {
        app.exit(0);
        return;
    };
    let version = update.version.clone();
    set(
        app,
        UpdateState::Installing {
            version: version.clone(),
        },
    );
    let mut notes = Notes {
        installing: Some(version),
        ..Notes::read(&updates.file)
    };
    notes.write(&updates.file);
    info!("installing the update");
    // The installer ends this process at once, without the usual events.
    crate::finish(app);
    if let Err(error) = update.install(file) {
        let code = code(&error);
        error!(code, "cannot install the update");
        notes.code = Some(code.to_owned());
        notes.write(&updates.file);
        mail_log::flush(crate::LAST_LINES);
    }
    // The old version if that has failed. It says so then.
    if startup::restart(app).is_err() {
        app.exit(1);
    }
}

#[cfg(test)]
#[path = "updates_tests.rs"]
mod tests;
