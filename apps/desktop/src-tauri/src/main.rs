//! Desktop shell: windows, tray, notifications, updates and command forwarding. Business logic
//! belongs in `crates/`.

// Do not open a console window next to the application in Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// Returns the version of the running application.
#[tauri::command]
fn query_app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![query_app_version])
        .run(tauri::generate_context!())
        .expect("failed to run the Tauri application");
}
