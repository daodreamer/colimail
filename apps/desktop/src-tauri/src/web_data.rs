//! What the browser in the windows keeps on the disk (DESIGN.md section 7). It is not encrypted, so
//! nothing that the user writes or reads may get there. The pages themselves only store settings of
//! the interface. This is about what the browser does on its own.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc,
};

use tauri::{AppHandle, Manager, WebviewWindow, WebviewWindowBuilder, Wry};

/// Where WebView2 has the text that was typed into fields, and what it remembers of the pages that
/// were open, with their titles. Earlier versions had subjects in both. The pages of this application
/// need nothing of it. Some have a file for their transactions.
const HISTORY: [&str; 15] = [
    "Web Data",
    "History",
    "Top Sites",
    "Favicons",
    "Shortcuts",
    "Network Action Predictor",
    "Visited Links",
    // Directories
    "Sessions",
    "Sessions_Encrypted",
    "EdgeSessions",
    // These belong to the ones above.
    "Web Data-journal",
    "History-journal",
    "Top Sites-journal",
    "Favicons-journal",
    "Network Action Predictor-journal",
];
const PROFILE: &str = "EBWebView/Default";
/// Where it writes the memory of a process that has crashed.
const CRASHES: [&str; 2] = [
    "EBWebView/Crashpad/reports",
    "EBWebView/Crashpad/attachments",
];

/// The directory of the browser, or `None` where the browser keeps nothing of this.
fn directory(app: &AppHandle) -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    // WebView2 prefers it as well. The tests use it.
    let chosen = std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").filter(|dir| !dir.is_empty());
    chosen
        .map(PathBuf::from)
        .or_else(|| app.path().app_local_data_dir().ok())
}

/// Opens a window. Every window must be opened with this. Must not be called in an event handler,
/// which would deadlock on Windows.
pub fn open_window(
    app: &AppHandle,
    prepare: impl FnOnce(&AppHandle) -> tauri::Result<WebviewWindowBuilder<'_, Wry, AppHandle>>
    + Send
    + 'static,
) -> tauri::Result<WebviewWindow> {
    // The browser may have crashed while there was still another window.
    forget_crashes(app);
    let (sender, receiver) = mpsc::channel();
    let handle = app.clone();
    // The environment belongs to this thread.
    app.run_on_main_thread(move || {
        let window = prepare(&handle).and_then(|builder| secure(&handle, builder)?.build());
        #[cfg(target_os = "macos")]
        colimail_macos::keep_buttons();
        // Only fails if nobody waits anymore.
        let _ = sender.send(window);
    })?;
    receiver.recv().map_err(std::io::Error::other)?
}

fn secure<'a>(
    app: &AppHandle,
    builder: WebviewWindowBuilder<'a, Wry, AppHandle>,
) -> tauri::Result<WebviewWindowBuilder<'a, Wry, AppHandle>> {
    // Otherwise the browser remembers subjects, addresses and names of folders, and offers them.
    let builder = builder.general_autofill_enabled(false);
    #[cfg(windows)]
    let builder = {
        let dir = directory(app).ok_or(tauri::Error::UnknownPath)?;
        let environment = colimail_webview2::create(&dir).map_err(|error| {
            // Without it, there is no window that could say what is wrong.
            tracing::error!(%error, "cannot start WebView2");
            std::io::Error::other(error)
        })?;
        builder.with_environment(environment)
    };
    #[cfg(not(windows))]
    let _ = app;
    Ok(builder)
}

/// Deletes what the browser remembers of earlier times. Call this before the first window is opened:
/// afterwards the browser has the files.
pub fn forget_history(app: &AppHandle) {
    if let Some(dir) = directory(app) {
        remove(&dir.join(PROFILE), &HISTORY);
    }
}

/// Deletes the memory of crashed processes, which can contain a message. Nobody looks at it: the
/// user cannot see that it is there, and it is never sent.
pub fn forget_crashes(app: &AppHandle) {
    if let Some(dir) = directory(app) {
        remove(&dir, &CRASHES);
    }
}

/// Deletes files and everything in directories. What is in use has to wait until the next time.
fn remove(dir: &Path, names: &[&str]) {
    for path in names.iter().map(|name| dir.join(name)) {
        match fs::read_dir(&path) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let _ =
                        fs::remove_file(entry.path()).or_else(|_| fs::remove_dir_all(entry.path()));
                }
            }
            Err(_) => drop(fs::remove_file(&path)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_text_and_crashes_are_deleted_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let put = |name: &str| {
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "x").unwrap();
            path
        };
        let gone = [
            put("EBWebView/Default/Web Data"),
            put("EBWebView/Default/Web Data-journal"),
            put("EBWebView/Default/History"),
            put("EBWebView/Default/History-journal"),
            put("EBWebView/Default/Top Sites"),
            put("EBWebView/Default/Sessions/Tabs_1"),
            put("EBWebView/Crashpad/reports/1.dmp"),
            put("EBWebView/Crashpad/attachments/1/log"),
        ];
        // The settings of the interface, and what Crashpad needs.
        let kept = [
            put("EBWebView/Default/Local Storage/leveldb/1.log"),
            put("EBWebView/Crashpad/settings.dat"),
        ];
        for _ in 0..2 {
            remove(&dir.path().join(PROFILE), &HISTORY);
            remove(dir.path(), &CRASHES);
        }
        assert!(gone.iter().all(|path| !path.exists()));
        assert!(kept.iter().all(|path| path.exists()));
        assert!(dir.path().join("EBWebView/Crashpad/reports").exists());
        remove(&dir.path().join("missing"), &CRASHES);
    }

    /// Whoever adds a window must not forget what [`secure`] does.
    #[test]
    fn every_window_is_opened_here() {
        let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut users = Vec::new();
        for entry in fs::read_dir(sources).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|extension| extension == "rs") {
                let text = fs::read_to_string(&path).unwrap();
                let creates = |line: &str| {
                    line.contains("WebviewWindowBuilder::new(")
                        || line.contains("WebviewWindowBuilder::from_config(")
                };
                if text
                    .lines()
                    .any(|line| creates(line) && !line.contains("line.contains"))
                {
                    let name = path.file_name().unwrap().to_string_lossy().into_owned();
                    assert!(text.contains("web_data::open_window("), "{name}");
                    // The title of a window must not come from its page.
                    assert!(!text.contains("on_document_title_changed"), "{name}");
                    users.push(name);
                }
            }
        }
        users.sort();
        assert_eq!(
            users,
            ["compose_window.rs", "message_view.rs", "printing.rs"]
        );
        // Windows in the configuration would be opened by Tauri.
        let config = include_str!("../tauri.conf.json");
        assert!(config.contains("\"create\": false"));
    }
}
