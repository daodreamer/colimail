//! Starting with the computer. The system keeps the setting, so that it is right even if the user
//! changes it there.

use std::{env, path::PathBuf};

use auto_launch::{AutoLaunch, AutoLaunchBuilder, WindowsEnableMode};
use mail_engine::Error;
use tauri::AppHandle;

use crate::{Answer, Options, blocking};

fn failed(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    Error::Autostart(std::io::Error::other(error))
}

fn entry(name: &str) -> mail_engine::Result<AutoLaunch> {
    // The program inside of an AppImage has another path after every start.
    let program = match env::var_os("APPIMAGE") {
        Some(image) if cfg!(target_os = "linux") => PathBuf::from(image),
        _ => env::current_exe().map_err(Error::Autostart)?,
    };
    let program = program.to_str().ok_or_else(|| {
        let message = "the path of the program is not Unicode";
        Error::Autostart(std::io::Error::other(message))
    })?;
    AutoLaunchBuilder::new()
        .set_app_name(name)
        .set_app_path(program)
        .set_windows_enable_mode(WindowsEnableMode::CurrentUser)
        .set_args(&Options::read().for_autostart()?)
        .build()
        .map_err(failed)
}

#[tauri::command]
pub async fn query_autostart(app: AppHandle) -> Answer<bool> {
    let query = move || {
        entry(&app.package_info().name)?
            .is_enabled()
            .map_err(failed)
    };
    Ok(blocking(query).await?)
}

#[tauri::command]
pub async fn action_set_autostart(app: AppHandle, enabled: bool) -> Answer<()> {
    let change = move || {
        let entry = entry(&app.package_info().name)?;
        let result = if enabled {
            entry.enable()
        } else {
            entry.disable()
        };
        result.map_err(failed)
    };
    Ok(blocking(change).await?)
}

/// Removes the entry, for the uninstaller. `name` is the one of the application.
pub fn remove(name: &str) -> mail_engine::Result<()> {
    entry(name)?.disable().map_err(failed)?;
    // Windows also remembers there whether the user has turned it off.
    #[cfg(windows)]
    crate::notifications::forget_value(
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
        name,
    );
    Ok(())
}
