//! The log files (DESIGN.md section 7) and their export. This works before the data is opened, and
//! if that fails.

use std::{
    env,
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};

use mail_engine::{Error, gate::StartProblem};
use mail_log::Logger;
use serde::Deserialize;
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use tracing::error;

use crate::{Answer, blocking, gate};

/// Where the logs are.
pub struct Directory(PathBuf);

impl Directory {
    pub fn of(data_dir: &Path) -> Self {
        Self(data_dir.join("logs"))
    }
}

/// Starts to write logs. The application also works without them, for example if the disk is full.
pub fn start(data_dir: &Path) {
    if let Ok(logger) = Logger::start(&Directory::of(data_dir).0) {
        logger.install();
    }
}

/// What somebody who is to help needs to know, and the reader of the file as well.
fn about(app: &AppHandle) -> String {
    let package = app.package_info();
    let build = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let web_view = tauri::webview_version().unwrap_or_else(|_| "unknown".to_owned());
    let state = match app.try_state::<StartProblem>() {
        Some(problem) => format!("cannot be opened ({})", problem.code),
        None if gate::is_locked(app) => "locked".to_owned(),
        None => "open".to_owned(),
    };
    let mut text = String::new();
    let mut line = |name, value: &dyn std::fmt::Display| {
        // Writing to a string cannot fail.
        let _ = writeln!(text, "{name}: {value}");
    };
    line("Application", &package.name);
    line("Version", &format_args!("{} ({build})", package.version));
    line("System", &os_info::get());
    line("Processor", &env::consts::ARCH);
    line("Web view", &web_view);
    line("Data", &state);
    text + "\nThe other files are the logs. Times are in UTC. Accounts, folders and messages only \
            appear as numbers that have no meaning outside of this computer.\n"
}

/// Asks where to save the logs. Returns whether they were saved.
#[tauri::command]
pub async fn action_export_logs(
    window: WebviewWindow,
    directory: State<'_, Directory>,
) -> Answer<bool> {
    let directory = directory.0.clone();
    let work = move || {
        let dialog = window.dialog().file().set_parent(&window);
        let dialog = dialog.add_filter("ZIP", &["zip"]);
        let chosen = dialog
            .set_file_name(mail_log::export_name())
            .blocking_save_file();
        let Some(path) = chosen.and_then(|path| path.into_path().ok()) else {
            return Ok(false);
        };
        let about = about(window.app_handle());
        let archive = mail_log::export(&directory, &about).map_err(Error::File)?;
        fs::write(path, archive).map_err(Error::File)?;
        Ok(true)
    };
    Ok(blocking(work).await?)
}

/// The names that JavaScript itself has for errors.
const ERROR_NAMES: [&str; 8] = [
    "AggregateError",
    "DOMException",
    "Error",
    "EvalError",
    "RangeError",
    "ReferenceError",
    "SyntaxError",
    "TypeError",
];
const MOST_PLACES: usize = 5;

/// An error in a page. Its message is not here, because it can quote what the page shows.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageError {
    name: String,
    /// If it is the error of a command.
    code: Option<String>,
    /// Where in the scripts it happened, such as `main-1a2b.js:1:234`.
    places: Vec<String>,
    /// Whether the page could not be shown anymore.
    is_fatal: bool,
}

impl PageError {
    /// Pages show content that others wrote, so what they send is not trusted.
    fn describe(&self) -> (&'static str, &str, String) {
        let known = ERROR_NAMES.into_iter().find(|name| *name == self.name);
        let is_code = |code: &&str| {
            code.len() <= 40 && code.chars().all(|c| c.is_ascii_lowercase() || c == '_')
        };
        let code = self.code.as_deref().filter(is_code).unwrap_or("none");
        let places = self.places.iter().filter(|place| is_place(place));
        let places: Vec<_> = places.take(MOST_PLACES).map(String::as_str).collect();
        (known.unwrap_or("other"), code, places.join(", "))
    }
}

/// Whether this is a script with a line and a column.
fn is_place(place: &str) -> bool {
    let mut parts = place.rsplitn(3, ':');
    let is_number = |part: Option<&str>| part.is_some_and(|part| part.parse::<u32>().is_ok());
    let has_position = is_number(parts.next()) && is_number(parts.next());
    let is_script = |name: &str| {
        name.len() <= 30
            && name.strip_suffix(".js").is_some_and(|name| {
                let is_expected = |c: char| c.is_ascii_alphanumeric() || "_-.".contains(c);
                !name.is_empty() && name.chars().all(is_expected)
            })
    };
    has_position && parts.next().is_some_and(is_script)
}

/// Writes an error of a page into the log.
#[tauri::command]
pub fn action_report_page_error(window: WebviewWindow, error: PageError) {
    let (name, code, places) = error.describe();
    let window = if crate::compose_window::is_composition(&window) {
        "compose"
    } else {
        "main"
    };
    error!(
        window,
        name,
        code,
        places,
        fatal = error.is_fatal,
        "an error in a page"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_cannot_write_what_they_want_into_the_log() {
        let error = |name: &str, code: Option<&str>, places: &[&str]| PageError {
            name: name.to_owned(),
            code: code.map(str::to_owned),
            places: places.iter().map(|&place| place.to_owned()).collect(),
            is_fatal: true,
        };
        let place = "main-Dx_3.js:1:234";
        let usual = error("TypeError", Some("store_failed"), &[place, place]);
        let both = format!("{place}, {place}");
        assert_eq!(usual.describe(), ("TypeError", "store_failed", both));
        let private = error(
            "Invoice",
            Some("a@example.com"),
            &[
                "Invoice",
                "a b.js:1:2",
                "x.js:1",
                "x.js:1:y",
                ".js:1:2",
                "x.js:1:2:3",
            ],
        );
        assert_eq!(private.describe(), ("other", "none", String::new()));
        assert_eq!(error("", None, &[place; 20]).describe().2.len(), 98);
        assert!(mail_log::is_plain(
            &error("", None, &[place; 20]).describe().2
        ));
    }
}
