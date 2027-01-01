//! Asks for the master password before the data is opened. Until then there is no [`Api`], and
//! every command that needs it fails.

use std::sync::Arc;

use mail_engine::{
    Vault,
    api::Api,
    gate::{Gate, Protection},
    secrecy::SecretString,
};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::{
    Answer, EVENT, mail_links, notifications, open, tray, unread, updates, user_session,
    version_one,
};

/// Tells the main window that the data was opened.
const OPENED_EVENT: &str = "opened";

/// Opens the data and starts everything that uses it.
pub async fn start(app: AppHandle, vault: Arc<Vault>) -> mail_engine::Result<()> {
    let api = open(Arc::clone(&vault)).await?;
    let handle = app.clone();
    api.events(move |event| {
        // Only fails if the window is gone, and then nobody needs it.
        let _ = handle.emit(EVENT, event);
    });
    let accounts = api.accounts().clone();
    app.manage(api);
    user_session::start(&app, vault, accounts);
    notifications::start(&app);
    unread::start(&app);
    updates::start(&app);
    version_one::start(&app);
    mail_links::opened(&app);
    Ok(())
}

pub fn is_locked(app: &AppHandle) -> bool {
    app.try_state::<Api>().is_none()
}

#[tauri::command]
pub fn query_protection(gate: State<'_, Gate>) -> Answer<Protection> {
    Ok(gate.protection()?)
}

#[tauri::command]
pub async fn action_unlock(
    app: AppHandle,
    gate: State<'_, Gate>,
    password: SecretString,
) -> Answer<()> {
    let handle = app.clone();
    gate.unlock(password, move |vault| start(handle, vault))
        .await?;
    opened(&app);
    Ok(())
}

/// Deletes all data. Only call this after the user has agreed twice.
#[tauri::command]
pub async fn action_start_over(app: AppHandle, gate: State<'_, Gate>) -> Answer<()> {
    let handle = app.clone();
    gate.start_over(move |vault| start(handle, vault)).await?;
    opened(&app);
    Ok(())
}

fn opened(app: &AppHandle) {
    // The one that says that it is locked.
    notifications::clear(app);
    tray::update(app);
    let _ = app.emit(OPENED_EVENT, ());
}

#[tauri::command]
pub async fn action_set_master_password(
    gate: State<'_, Gate>,
    api: State<'_, Api>,
    password: SecretString,
) -> Answer<()> {
    Ok(gate.set_password(api.accounts(), password).await?)
}

#[tauri::command]
pub async fn action_change_master_password(
    gate: State<'_, Gate>,
    current: SecretString,
    password: SecretString,
) -> Answer<()> {
    Ok(gate.change_password(current, password).await?)
}

#[tauri::command]
pub async fn action_remove_master_password(
    gate: State<'_, Gate>,
    current: SecretString,
) -> Answer<()> {
    Ok(gate.remove_password(current).await?)
}
