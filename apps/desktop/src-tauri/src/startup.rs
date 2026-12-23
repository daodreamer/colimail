//! What happens if the data cannot be opened: the main window says why, and nothing else works. The
//! data stays as it is, because the user may be able to repair it.

use std::{ffi::OsString, path::Path, process::Command};

use mail_engine::{Error, gate::StartProblem};
use tauri::{AppHandle, Manager};
use tracing::error;

use crate::{Answer, instance::Running, options::Options};

/// How to start the application again.
pub struct Restart(Vec<OsString>);

impl Restart {
    pub fn new(options: &Options) -> Self {
        Self(options.for_restart())
    }
}

/// Remembers the problem for the window, the tray and the notification.
pub fn fail(app: &AppHandle, problem: &Error, data_dir: &Path) {
    error!(error = %problem, code = problem.code(), "cannot open the data");
    app.manage(StartProblem {
        code: problem.code().to_owned(),
        data_dir: data_dir.display().to_string(),
    });
}

pub fn has_failed(app: &AppHandle) -> bool {
    app.try_state::<StartProblem>().is_some()
}

/// The main window asks this before anything else.
#[tauri::command]
pub fn query_start_problem(app: AppHandle) -> Option<StartProblem> {
    let problem = app.try_state::<StartProblem>()?;
    Some(problem.inner().clone())
}

/// Tries again with a new process, so that nothing is left of the failed attempt.
#[tauri::command]
pub async fn action_restart(app: AppHandle) -> Answer<()> {
    Ok(restart(&app)?)
}

/// Ends the application and starts it again with the same data.
pub fn restart(app: &AppHandle) -> mail_engine::Result<()> {
    if let Some(running) = app.try_state::<Running>() {
        // Otherwise the new one would ask this one for its window.
        running.leave();
    }
    tauri::process::current_binary(&app.env())
        .and_then(|program| {
            Command::new(program)
                .args(&app.state::<Restart>().0)
                .spawn()
        })
        .map_err(Error::File)?;
    app.exit(0);
    Ok(())
}
