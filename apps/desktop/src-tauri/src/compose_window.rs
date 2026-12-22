//! The windows in which messages are written, one for each (DESIGN.md section 8). They do not
//! depend on the main window, which can be closed meanwhile.

use mail_engine::{
    View,
    api::{Api, ApiError},
    compose::ComposeStart,
};
use tauri::{
    AppHandle, Emitter, Manager, Runtime, State, UriSchemeContext, UriSchemeResponder, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder, WindowEvent,
    http::{Request, Response, header},
    ipc::{InvokeBody, Request as Invocation},
    webview::NewWindowResponse,
};

use crate::{Answer, message_view};

/// Serves the pictures in unfinished messages. The CSP in `tauri.conf.json` and `api.ts` use the
/// same name. It is not a part of the message protocol, because the CSP of the application must not
/// allow pictures from there: that one also fetches pictures from other servers.
pub const PROTOCOL: &str = "draft";
/// Asks the user whether to give up the message, before its window closes.
const CLOSE_EVENT: &str = "compose-close";
const LABEL: &str = "compose-";

fn composition(window: &WebviewWindow) -> Answer<u32> {
    let id = window.label().strip_prefix(LABEL);
    id.and_then(|id| id.parse().ok())
        .ok_or_else(|| ApiError::from(mail_engine::Error::MessageNotFound))
}

/// Opens a window for a new message. Must be async, or it would deadlock on Windows.
#[tauri::command]
pub async fn action_compose(
    app: AppHandle,
    api: State<'_, Api>,
    account_id: Option<i64>,
) -> Answer<()> {
    let id = api.open_composition(account_id);
    open_window(&app, api.inner().clone(), id).map_err(|_| {
        api.close_composition(id);
        ApiError::from(mail_engine::Error::Window)
    })
}

fn open_window(app: &AppHandle, api: Api, id: u32) -> tauri::Result<()> {
    let page = WebviewUrl::App("compose.html".into());
    let window = WebviewWindowBuilder::new(app, format!("{LABEL}{id}"), page)
        .title("Colimail")
        .inner_size(780.0, 680.0)
        .min_inner_size(480.0, 400.0)
        // The page knows the subject and the language.
        .on_document_title_changed(|window, title| {
            let _ = window.set_title(&title);
        })
        // The page takes dropped pictures itself.
        .disable_drag_drop_handler()
        // Reloading the page would lose the message.
        .browser_accelerator_keys(false)
        .on_navigation(message_view::may_navigate)
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .build()?;
    let label = window.label().to_owned();
    let handle = app.clone();
    window.on_window_event(move |event| match event {
        WindowEvent::CloseRequested { api: close, .. } if api.is_unfinished(id) => {
            close.prevent_close();
            let _ = handle.emit_to(label.as_str(), CLOSE_EVENT, ());
        }
        WindowEvent::Destroyed => api.close_composition(id),
        _ => {}
    });
    Ok(())
}

#[tauri::command]
pub fn query_composition(window: WebviewWindow, api: State<'_, Api>) -> Answer<ComposeStart> {
    Ok(api.query_composition(composition(&window)?)?)
}

/// While `value` is true, closing the window asks first.
#[tauri::command]
pub fn action_set_unfinished(
    window: WebviewWindow,
    api: State<'_, Api>,
    value: bool,
) -> Answer<()> {
    Ok(api.set_unfinished(composition(&window)?, value)?)
}

/// Closes the window without asking, and the message is gone.
#[tauri::command]
pub async fn action_discard_composition(window: WebviewWindow) -> Answer<()> {
    composition(&window)?;
    window
        .destroy()
        .map_err(|_| ApiError::from(mail_engine::Error::Window))
}

/// Takes a picture as the raw body, without turning it into text. Returns its ID.
#[tauri::command]
pub async fn action_add_picture(
    window: WebviewWindow,
    api: State<'_, Api>,
    request: Invocation<'_>,
) -> Answer<String> {
    let data = match request.body() {
        InvokeBody::Raw(data) => data.clone(),
        InvokeBody::Json(_) => Vec::new(),
    };
    Ok(api.add_picture(composition(&window)?, data)?)
}

/// Shows the main window, and opens it again if it was closed.
#[tauri::command]
pub async fn action_show_mailbox(app: AppHandle) -> Answer<()> {
    message_view::show_window(&app).map_err(|_| ApiError::from(mail_engine::Error::Window))
}

/// Answers the requests of the protocol for pictures.
pub fn serve<R: Runtime>(
    context: UriSchemeContext<'_, R>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let api = context.app_handle().state::<Api>();
    responder.respond(respond(api.composed_picture(request.uri().path())));
}

fn respond(view: View) -> Response<Vec<u8>> {
    Response::builder()
        .status(view.status)
        .header(header::CONTENT_TYPE, view.content_type)
        // For the case that something opens one as a page.
        .header(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; frame-ancestors 'none'; sandbox",
        )
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CACHE_CONTROL, "no-store")
        .body(view.body)
        .expect("all headers are valid")
}
