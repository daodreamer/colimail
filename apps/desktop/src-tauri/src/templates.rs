//! Texts that the user puts into messages. They are changed in the main window.

use std::sync::atomic::{AtomicBool, Ordering};

use mail_engine::{Error, api::Api, templates::TemplateView};
use tauri::{AppHandle, Emitter, State};

use crate::{Answer, message_view};

#[tauri::command]
pub async fn query_templates(api: State<'_, Api>) -> Answer<Vec<TemplateView>> {
    Ok(api.query_templates().await?)
}

#[tauri::command]
pub async fn action_add_template(api: State<'_, Api>, name: String, html: String) -> Answer<i64> {
    Ok(api.action_add_template(&name, html).await?)
}

#[tauri::command]
pub async fn action_change_template(api: State<'_, Api>, template: TemplateView) -> Answer<()> {
    Ok(api.action_change_template(template).await?)
}

#[tauri::command]
pub async fn action_delete_template(api: State<'_, Api>, id: i64) -> Answer<()> {
    Ok(api.action_delete_template(id).await?)
}

/// Tells the main window that [`action_take_templates_request`] has something.
const EVENT: &str = "manage-templates";

/// Whether the user wants to see the templates.
#[derive(Default)]
pub struct TemplatesRequest(AtomicBool);

/// Shows the main window, where the templates are.
#[tauri::command]
pub async fn action_manage_templates(
    app: AppHandle,
    request: State<'_, TemplatesRequest>,
) -> Answer<()> {
    request.0.store(true, Ordering::Relaxed);
    if message_view::show_window(&app).await.is_err() {
        request.0.store(false, Ordering::Relaxed);
        return Err(Error::Window.into());
    }
    // A window that has just been opened asks by itself.
    let _ = app.emit(EVENT, ());
    Ok(())
}

/// The main window gets it only once.
#[tauri::command]
pub fn action_take_templates_request(request: State<'_, TemplatesRequest>) -> bool {
    request.0.swap(false, Ordering::Relaxed)
}
