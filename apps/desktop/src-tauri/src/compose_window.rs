//! The windows in which messages are written, one for each (DESIGN.md section 8). They do not
//! depend on the main window, which can be closed meanwhile.

use std::{
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use mail_engine::{
    Error, IncomingFile, View,
    answer::AnswerKind,
    api::{Api, ApiError},
    compose::{ComposeStart, DraftAttachment, DraftState, SignatureView, StrayDraft},
    drafts::DraftContent,
};
use tauri::{
    AppHandle, Emitter, Manager, Runtime, State, UriSchemeContext, UriSchemeResponder, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder, WindowEvent,
    http::{Request, Response, header},
    ipc::{InvokeBody, Request as Invocation},
    webview::NewWindowResponse,
};
use tauri_plugin_dialog::DialogExt;

use crate::{Answer, blocking, chrome, message_view, open_file, save_file, web_data};
#[cfg(windows)]
use crate::{context_menu, copied_links};

/// Serves the pictures in unfinished messages. The CSP in `tauri.conf.json` and `api.ts` use the
/// same name. It is not a part of the message protocol, because the CSP of the application must not
/// allow pictures from there: that one also fetches pictures from other servers.
pub const PROTOCOL: &str = "draft";
/// Asks the page to save what is not saved yet, and to close its window then.
const CLOSE_EVENT: &str = "compose-close";
const LABEL: &str = "compose-";
/// If the page has not answered for so long, trying to close the window again closes it. What was
/// saved until then is kept.
const CLOSE_PATIENCE: Duration = Duration::from_secs(3);

fn composition(window: &WebviewWindow) -> Answer<u32> {
    let id = window.label().strip_prefix(LABEL);
    id.and_then(|id| id.parse().ok())
        .ok_or_else(|| ApiError::from(Error::MessageNotFound))
}

/// Opens a window for a new message. Must be async, or it would deadlock on Windows.
#[tauri::command]
pub async fn action_compose(
    app: AppHandle,
    api: State<'_, Api>,
    account_id: Option<i64>,
) -> Answer<()> {
    compose(&app, api.inner(), account_id).await
}

#[tauri::command]
pub async fn query_signatures(api: State<'_, Api>) -> Answer<Vec<SignatureView>> {
    Ok(api.query_signatures().await?)
}

#[tauri::command]
pub async fn action_set_signature(api: State<'_, Api>, signature: SignatureView) -> Answer<()> {
    Ok(api.action_set_signature(signature).await?)
}

/// Opens a window for the message that a link of the kind `mailto:` asks for.
#[tauri::command]
pub async fn action_compose_link(
    app: AppHandle,
    api: State<'_, Api>,
    address: String,
    account_id: Option<i64>,
) -> Answer<()> {
    compose_link(&app, api.inner(), &address, account_id).await
}

pub async fn compose_link(
    app: &AppHandle,
    api: &Api,
    link: &str,
    account_id: Option<i64>,
) -> Answer<()> {
    let id = api.open_link(link, account_id).await?;
    show(app, api, id).await
}

pub async fn compose(app: &AppHandle, api: &Api, account_id: Option<i64>) -> Answer<()> {
    let id = api.open_composition(account_id);
    show(app, api, id).await
}

pub fn is_composition(window: &WebviewWindow) -> bool {
    window.label().starts_with(LABEL)
}

/// Opens a window that answers or forwards a message.
#[tauri::command]
pub async fn action_answer(
    app: AppHandle,
    api: State<'_, Api>,
    message_id: i64,
    kind: AnswerKind,
) -> Answer<()> {
    let id = api.open_answer(message_id, kind).await?;
    show(&app, api.inner(), id).await
}

/// Continues the draft in a message, in the window that shows it already or in a new one.
#[tauri::command]
pub async fn action_edit_draft(app: AppHandle, api: State<'_, Api>, message_id: i64) -> Answer<()> {
    edit(&app, api.inner(), message_id).await
}

/// Takes a message out of the outbox and continues to write it.
#[tauri::command]
pub async fn action_edit_unsent(app: AppHandle, api: State<'_, Api>, id: i64) -> Answer<()> {
    let message_id = api.take_back(id).await?;
    edit(&app, api.inner(), message_id).await
}

async fn edit(app: &AppHandle, api: &Api, message_id: i64) -> Answer<()> {
    let (id, is_new) = api.open_draft(message_id).await?;
    if is_new {
        return show(app, api, id).await;
    }
    let window = app.get_webview_window(&format!("{LABEL}{id}"));
    let window = window.ok_or(Error::Window)?;
    let _ = window.unminimize();
    window
        .set_focus()
        .map_err(|_| ApiError::from(Error::Window))
}

async fn show(app: &AppHandle, api: &Api, id: u32) -> Answer<()> {
    if open_window(app, api.clone(), id).is_err() {
        api.close_composition(id).await?;
        return Err(Error::Window.into());
    }
    Ok(())
}

fn open_window(app: &AppHandle, api: Api, id: u32) -> tauri::Result<()> {
    let window = web_data::open_window(app, move |app| {
        let page = WebviewUrl::App("compose.html".into());
        let label = format!("{LABEL}{id}");
        #[cfg(not(target_os = "macos"))]
        let window = WebviewWindowBuilder::new(app, label, page);
        #[cfg(target_os = "macos")]
        let window = {
            let config = tauri::utils::config::WindowConfig {
                label,
                url: page,
                ..Default::default()
            };
            WebviewWindowBuilder::from_config(app, &chrome::place_buttons(&config))?
        };
        let window = chrome::blend(window)
            .title("Colimail")
            .inner_size(780.0, 680.0)
            .min_inner_size(480.0, 480.0)
            // The page takes dropped files itself. Otherwise text could not be dragged on Windows.
            .disable_drag_drop_handler();
        // The window itself would take what is dropped where the page cannot, and forget about it.
        #[cfg(windows)]
        let window = window.drag_and_drop(false);
        let window = window
            // Reloading the page would lose the message.
            .browser_accelerator_keys(false)
            .on_navigation(message_view::may_navigate)
            .on_new_window(|_, _| NewWindowResponse::Deny);
        #[cfg(windows)]
        let window = context_menu::forget_with_page(window);
        Ok(window)
    })?;
    #[cfg(windows)]
    {
        context_menu::take_over(&window)?;
        copied_links::watch(&window)?;
    }
    let label = window.label().to_owned();
    let handle = app.clone();
    let first_request = Mutex::new(None::<Instant>);
    window.on_window_event(move |event| match event {
        WindowEvent::CloseRequested { api: close, .. } => {
            let mut first = first_request.lock().unwrap_or_else(PoisonError::into_inner);
            let is_stuck = first.is_some_and(|time| time.elapsed() > CLOSE_PATIENCE);
            if !is_stuck && handle.emit_to(label.as_str(), CLOSE_EVENT, ()).is_ok() {
                first.get_or_insert_with(Instant::now);
                close.prevent_close();
            }
        }
        // Usually that has happened already.
        WindowEvent::Destroyed => {
            let api = api.clone();
            tauri::async_runtime::spawn(async move { api.close_composition(id).await });
        }
        _ => {}
    });
    Ok(())
}

#[tauri::command]
pub async fn query_composition(window: WebviewWindow, api: State<'_, Api>) -> Answer<ComposeStart> {
    Ok(api.query_composition(composition(&window)?).await?)
}

/// The message that the window quotes, to be put into the text.
#[tauri::command]
pub async fn query_quote(window: WebviewWindow, api: State<'_, Api>) -> Answer<String> {
    Ok(api.query_quote(composition(&window)?).await?)
}

/// Only returns after everything is on the disk. Does not wait for the server.
#[tauri::command]
pub async fn action_save_draft(
    window: WebviewWindow,
    api: State<'_, Api>,
    content: DraftContent,
) -> Answer<DraftState> {
    Ok(api.save_draft(composition(&window)?, content).await?)
}

#[tauri::command]
pub async fn query_draft_state(window: WebviewWindow, api: State<'_, Api>) -> Answer<DraftState> {
    Ok(api.draft_state(composition(&window)?).await?)
}

/// Sets the title of the window, for which the page knows the subject and the language. It is not the
/// title of the page, because the browser keeps those on the disk.
#[tauri::command]
pub async fn action_name_window(window: WebviewWindow, title: String) -> Answer<()> {
    composition(&window)?;
    window
        .set_title(&title)
        .map_err(|_| ApiError::from(Error::Window))
}

/// Closes the window and keeps the draft as it was saved last.
#[tauri::command]
pub async fn action_close_composition(window: WebviewWindow, api: State<'_, Api>) -> Answer<()> {
    api.close_composition(composition(&window)?).await?;
    destroy(&window)
}

/// Closes the window and deletes the draft, without asking.
#[tauri::command]
pub async fn action_discard_composition(window: WebviewWindow, api: State<'_, Api>) -> Answer<()> {
    api.discard_composition(composition(&window)?).await?;
    destroy(&window)
}

/// Puts the message into the outbox and closes the window. Does not wait for the server.
#[tauri::command]
pub async fn action_send_composition(
    window: WebviewWindow,
    api: State<'_, Api>,
    content: DraftContent,
) -> Answer<()> {
    api.send_composition(composition(&window)?, content).await?;
    destroy(&window)
}

/// Drafts that no folder shows.
#[tauri::command]
pub async fn query_stray_drafts(api: State<'_, Api>) -> Answer<Vec<StrayDraft>> {
    Ok(api.query_stray_drafts().await?)
}

fn destroy(window: &WebviewWindow) -> Answer<()> {
    window.destroy().map_err(|_| ApiError::from(Error::Window))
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
    Ok(api.add_picture(composition(&window)?, data).await?)
}

/// Asks which files to attach. The page only gets their names and an ID for each, so it can neither
/// read others nor learn where these are.
#[tauri::command]
pub async fn action_pick_files(
    window: WebviewWindow,
    api: State<'_, Api>,
) -> Answer<Vec<IncomingFile>> {
    let id = composition(&window)?;
    let ask = move || {
        let dialog = window.dialog().file().set_parent(&window);
        Ok(dialog.blocking_pick_files().unwrap_or_default())
    };
    let chosen = blocking(ask).await?.into_iter();
    let paths = chosen.filter_map(|path| path.into_path().ok()).collect();
    Ok(api.offer_files(id, paths).await?)
}

/// Starts to take a file that was dropped or pasted into the page. Returns its ID.
#[tauri::command]
pub async fn action_start_file(
    window: WebviewWindow,
    api: State<'_, Api>,
    name: String,
    size: u64,
) -> Answer<String> {
    Ok(api.start_file(composition(&window)?, &name, size)?)
}

/// Takes a part of a file as the raw body. The headers say which file, and where the part starts.
#[tauri::command]
pub async fn action_add_file_part(
    window: WebviewWindow,
    api: State<'_, Api>,
    request: Invocation<'_>,
) -> Answer<()> {
    let header = |name| request.headers().get(name)?.to_str().ok();
    let offset = header("offset").and_then(|offset| offset.parse().ok());
    let (Some(file_id), Some(offset), InvokeBody::Raw(part)) =
        (header("file-id"), offset, request.body())
    else {
        return Err(Error::FileUnreadable.into());
    };
    Ok(api.add_file_part(composition(&window)?, file_id, offset, part)?)
}

/// Makes a file a part of the message. Only returns after it is on the disk.
#[tauri::command]
pub async fn action_finish_file(
    window: WebviewWindow,
    api: State<'_, Api>,
    file_id: String,
) -> Answer<DraftAttachment> {
    Ok(api.finish_file(composition(&window)?, &file_id).await?)
}

#[tauri::command]
pub async fn action_cancel_file(
    window: WebviewWindow,
    api: State<'_, Api>,
    file_id: String,
) -> Answer<()> {
    api.cancel_file(composition(&window)?, &file_id);
    Ok(())
}

/// Opens a copy of an attachment of the message with another program.
#[tauri::command]
pub async fn action_open_draft_file(
    app: AppHandle,
    window: WebviewWindow,
    api: State<'_, Api>,
    file_id: String,
) -> Answer<()> {
    let file = api.draft_file(composition(&window)?, file_id).await?;
    Ok(open_file(app, file.into()).await?)
}

/// Asks where to save an attachment of the message. Returns whether it was saved.
#[tauri::command]
pub async fn action_save_draft_file(
    window: WebviewWindow,
    api: State<'_, Api>,
    file_id: String,
) -> Answer<bool> {
    let file = api.draft_file(composition(&window)?, file_id).await?;
    Ok(save_file(window, file.into()).await?)
}

/// Shows the main window, and opens it again if it was closed.
#[tauri::command]
pub async fn action_show_mailbox(app: AppHandle) -> Answer<()> {
    let shown = message_view::show_window(&app).await;
    shown.map_err(|_| ApiError::from(Error::Window))
}

/// Tells the main window that [`action_take_signature_request`] has something.
const SIGNATURE_EVENT: &str = "edit-signature";

/// The account whose signature the user wants to write.
#[derive(Default)]
pub struct SignatureRequest(Mutex<Option<i64>>);

impl SignatureRequest {
    fn set(&self, account_id: Option<i64>) -> Option<i64> {
        let mut request = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::replace(&mut request, account_id)
    }
}

/// Shows the main window, where the signature of an account can be written.
#[tauri::command]
pub async fn action_edit_signature(
    app: AppHandle,
    request: State<'_, SignatureRequest>,
    account_id: i64,
) -> Answer<()> {
    request.set(Some(account_id));
    if message_view::show_window(&app).await.is_err() {
        request.set(None);
        return Err(Error::Window.into());
    }
    // A window that has just been opened asks by itself.
    let _ = app.emit(SIGNATURE_EVENT, ());
    Ok(())
}

/// The main window gets it only once.
#[tauri::command]
pub fn action_take_signature_request(request: State<'_, SignatureRequest>) -> Option<i64> {
    request.set(None)
}

/// Answers the requests of the protocol for pictures.
pub fn serve<R: Runtime>(
    context: UriSchemeContext<'_, R>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let Some(api) = context.app_handle().try_state::<Api>() else {
        return responder.respond(respond(View::missing()));
    };
    let api = api.inner().clone();
    tauri::async_runtime::spawn(async move {
        responder.respond(respond(api.composed_picture(request.uri().path()).await));
    });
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
