//! Desktop shell: windows, tray, notifications, updates and command forwarding. Business logic
//! belongs in `crates/`.

// Do not open a console window next to the application in Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autostart;
mod chrome;
mod compose_window;
mod context_menu;
#[cfg(windows)]
mod copied_links;
mod files;
mod fonts;
mod gate;
mod instance;
mod language;
mod logs;
mod mail_links;
#[cfg(windows)]
mod message_keys;
mod message_matches;
mod message_view;
mod notifications;
mod options;
mod printing;
mod proxies;
mod quit;
mod saving;
mod startup;
mod templates;
mod tray;
mod unread;
mod updates;
mod user_session;
mod version_one;
mod web_data;

use std::{
    io::{ErrorKind, Write},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use mail_engine::{
    Connector, Error, Intervals, KeyringSecretStore, OAuthClients, SmtpConnector, Sync, Vault, Web,
    api::{
        AccountView, Api, ApiError, Deleted, Emptying, FailureView, FolderChoice, FolderDeletion,
        FolderDestinations, FolderView, Found, Mailbox, Mark, MessageRow, MessageSlice, Opened,
        Person, ReadAll, Role, Targets, UndoneView,
    },
    edition::Edition,
    gate::Gate,
    outbox::OutboxEntry,
    preferences::Preferences,
    safe_link,
    setup::{AccountSettings, AccountSetup, OAuthProvider, PasswordChange, PasswordInput},
    sorting::{PromotionReasonView, PromotionsView, SortingView},
    undo::Undoable,
};
use tauri::{AppHandle, Manager, RunEvent, Runtime, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use tracing::{error, info, warn};

use crate::{
    files::{Attached, OpenedFiles},
    instance::{Claim, Running, Wish},
    language::CurrentLanguage,
    options::{Errand, Options},
};

/// The registrations with Google and Microsoft that `build.rs` was given, or an empty object.
const OAUTH_CLIENTS: &str = include_str!(concat!(env!("OUT_DIR"), "/oauth2_credentials.json"));
/// The name of the event that carries [`mail_engine::api::Event`].
const EVENT: &str = "mail";

/// How long writing the last lines of the log can take.
const LAST_LINES: Duration = Duration::from_secs(2);

type Answer<T> = Result<T, ApiError>;

/// Returns the version of the running application.
#[tauri::command]
fn query_app_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

#[tauri::command]
async fn query_accounts(api: State<'_, Api>) -> Answer<Vec<AccountView>> {
    Ok(api.query_accounts().await?)
}

#[tauri::command]
async fn query_folders(api: State<'_, Api>, account_id: i64) -> Answer<Vec<FolderView>> {
    Ok(api.query_folders(account_id).await?)
}

#[tauri::command]
async fn query_messages(
    api: State<'_, Api>,
    mailbox: Mailbox,
    conversations: bool,
    offset: u32,
    limit: u32,
) -> Answer<MessageSlice> {
    let slice = api.query_messages(mailbox, conversations, offset, limit);
    Ok(slice.await?)
}

#[tauri::command]
async fn query_message_ids(
    api: State<'_, Api>,
    mailbox: Mailbox,
    conversations: bool,
    offset: u32,
    limit: u32,
) -> Answer<Vec<i64>> {
    let ids = api.query_message_ids(mailbox, conversations, offset, limit);
    Ok(ids.await?)
}

#[tauri::command]
async fn query_missing(
    api: State<'_, Api>,
    mailbox: Option<Mailbox>,
    conversations: bool,
    ids: Vec<i64>,
) -> Answer<Vec<i64>> {
    Ok(api.query_missing(mailbox, conversations, ids).await?)
}

#[tauri::command]
async fn query_position(
    api: State<'_, Api>,
    mailbox: Mailbox,
    conversations: bool,
    message_id: i64,
) -> Answer<Option<u32>> {
    let position = api.query_position(mailbox, conversations, message_id);
    Ok(position.await?)
}

#[tauri::command]
async fn query_preferences(api: State<'_, Api>) -> Answer<Preferences> {
    Ok(api.query_preferences().await?)
}

#[tauri::command]
async fn action_change_preferences(api: State<'_, Api>, preferences: Preferences) -> Answer<()> {
    Ok(api.action_change_preferences(preferences).await?)
}

#[tauri::command]
async fn query_trusted_senders(api: State<'_, Api>) -> Answer<Vec<String>> {
    Ok(api.query_trusted_senders().await?)
}

#[tauri::command]
async fn action_trust_sender(api: State<'_, Api>, address: String) -> Answer<()> {
    Ok(api.action_trust_sender(address).await?)
}

#[tauri::command]
async fn action_distrust_sender(api: State<'_, Api>, address: String) -> Answer<()> {
    Ok(api.action_distrust_sender(address).await?)
}

#[tauri::command]
async fn query_conversation(api: State<'_, Api>, message_id: i64) -> Answer<Vec<MessageRow>> {
    Ok(api.query_conversation(message_id).await?)
}

#[tauri::command]
async fn query_addresses(
    api: State<'_, Api>,
    text: String,
    account_id: i64,
    excluded: Vec<String>,
) -> Answer<Vec<Person>> {
    Ok(api.query_addresses(text, account_id, excluded).await?)
}

#[tauri::command]
async fn action_hide_address(api: State<'_, Api>, address: String) -> Answer<()> {
    Ok(api.action_hide_address(address).await?)
}

#[tauri::command]
async fn query_search(
    api: State<'_, Api>,
    query: String,
    account_id: Option<i64>,
) -> Answer<Found> {
    Ok(api.query_search(query, account_id).await?)
}

#[tauri::command]
async fn query_rows(api: State<'_, Api>, ids: Vec<i64>, query: String) -> Answer<Vec<MessageRow>> {
    Ok(api.query_rows(ids, query).await?)
}

#[tauri::command]
async fn query_message(api: State<'_, Api>, message_id: i64) -> Answer<Opened> {
    Ok(api.query_message(message_id).await?)
}

/// Does not wait for the server. An event reports the end.
#[tauri::command]
async fn action_unsubscribe(api: State<'_, Api>, message_id: i64) -> Answer<()> {
    Ok(api.action_unsubscribe(message_id).await?)
}

/// Does not wait for the server.
#[tauri::command]
async fn action_mark(api: State<'_, Api>, targets: Targets, mark: Mark, value: bool) -> Answer<()> {
    Ok(api.action_mark(targets, mark, value).await?)
}

#[tauri::command]
async fn query_read_all(api: State<'_, Api>, mailbox: Mailbox) -> Answer<ReadAll> {
    Ok(api.query_read_all(mailbox).await?)
}

/// Does not wait for the server.
#[tauri::command]
async fn action_read_all(api: State<'_, Api>, id: i64) -> Answer<()> {
    Ok(api.action_read_all(id).await?)
}

#[tauri::command]
async fn query_empty(api: State<'_, Api>, folder: i64) -> Answer<Emptying> {
    Ok(api.query_empty(folder).await?)
}

#[tauri::command]
async fn action_empty(api: State<'_, Api>, id: i64) -> Answer<()> {
    Ok(api.action_empty(id).await?)
}

/// Does not wait for the server.
#[tauri::command]
async fn action_move(api: State<'_, Api>, targets: Targets, folder_id: i64) -> Answer<()> {
    Ok(api.action_move(targets, folder_id).await?)
}

/// Does not wait for the server.
#[tauri::command]
async fn action_archive(api: State<'_, Api>, targets: Targets) -> Answer<()> {
    Ok(api.action_archive(targets).await?)
}

/// Does not wait for the server.
#[tauri::command]
async fn action_junk(api: State<'_, Api>, targets: Targets, is_junk: bool) -> Answer<()> {
    Ok(api.action_junk(targets, is_junk).await?)
}

/// Does not wait for the server.
#[tauri::command]
async fn action_delete(api: State<'_, Api>, targets: Targets, for_good: bool) -> Answer<Deleted> {
    Ok(api.action_delete(targets, for_good).await?)
}

#[tauri::command]
async fn query_promotions(api: State<'_, Api>) -> Answer<PromotionsView> {
    Ok(api.query_promotions().await?)
}

#[tauri::command]
async fn query_promotion_reason(
    api: State<'_, Api>,
    id: i64,
) -> Answer<Option<PromotionReasonView>> {
    Ok(api.query_promotion_reason(id).await?)
}

#[tauri::command]
async fn action_shown(
    api: State<'_, Api>,
    id: i64,
    milliseconds: u32,
    is_next: bool,
    was_unread: bool,
) -> Answer<()> {
    Ok(api
        .action_shown(id, milliseconds, is_next, was_unread)
        .await?)
}

/// Does not wait for the server.
#[tauri::command]
async fn action_sort(
    api: State<'_, Api>,
    targets: Targets,
    is_promotion: bool,
) -> Answer<SortingView> {
    Ok(api.action_sort(targets, is_promotion).await?)
}

/// Does not wait for the server.
#[tauri::command]
async fn query_undo(api: State<'_, Api>) -> Answer<Option<Undoable>> {
    Ok(api.query_undo().await)
}

/// Does not wait for the server.
#[tauri::command]
async fn action_undo(api: State<'_, Api>, id: Option<i64>) -> Answer<Option<UndoneView>> {
    Ok(api.action_undo(id).await?)
}

/// Does not wait for the server.
#[tauri::command]
async fn action_create_folder(
    api: State<'_, Api>,
    account_id: i64,
    parent_id: Option<i64>,
    name: String,
) -> Answer<i64> {
    Ok(api
        .action_create_folder(account_id, parent_id, &name)
        .await?)
}

/// Does not wait for the server.
#[tauri::command]
async fn action_rename_folder(api: State<'_, Api>, folder_id: i64, name: String) -> Answer<()> {
    Ok(api.action_rename_folder(folder_id, &name).await?)
}

#[tauri::command]
async fn query_folder_destinations(
    api: State<'_, Api>,
    folder_id: i64,
) -> Answer<FolderDestinations> {
    Ok(api.query_folder_destinations(folder_id).await?)
}

/// Does not wait for the server.
#[tauri::command]
async fn action_move_folder(
    api: State<'_, Api>,
    folder_id: i64,
    parent_id: Option<i64>,
) -> Answer<()> {
    Ok(api.action_move_folder(folder_id, parent_id).await?)
}

#[tauri::command]
async fn query_folder_deletion(api: State<'_, Api>, folder_id: i64) -> Answer<FolderDeletion> {
    Ok(api.query_folder_deletion(folder_id).await?)
}

/// Does not wait for the server.
#[tauri::command]
async fn action_delete_folder(api: State<'_, Api>, folder_id: i64, for_good: bool) -> Answer<()> {
    Ok(api.action_delete_folder(folder_id, for_good).await?)
}

#[tauri::command]
async fn query_folder_choices(api: State<'_, Api>, account_id: i64) -> Answer<Vec<FolderChoice>> {
    Ok(api.query_folder_choices(account_id).await?)
}

/// Does not wait for the server.
#[tauri::command]
async fn action_choose_folder(
    api: State<'_, Api>,
    account_id: i64,
    role: Role,
    folder_id: Option<i64>,
) -> Answer<()> {
    Ok(api
        .action_choose_folder(account_id, role, folder_id)
        .await?)
}

#[tauri::command]
async fn query_failures(api: State<'_, Api>) -> Answer<Vec<FailureView>> {
    Ok(api.query_failures().await?)
}

#[tauri::command]
async fn action_retry_failure(api: State<'_, Api>, id: i64) -> Answer<()> {
    Ok(api.action_retry_failure(id).await?)
}

#[tauri::command]
async fn action_dismiss_failure(api: State<'_, Api>, id: i64) -> Answer<()> {
    Ok(api.action_dismiss_failure(id).await?)
}

#[tauri::command]
fn query_account_setup(api: State<'_, Api>, email: String) -> Answer<AccountSetup> {
    Ok(api.query_account_setup(&email)?)
}

/// Waits for the servers of the account.
#[tauri::command]
async fn action_add_password_account(api: State<'_, Api>, input: PasswordInput) -> Answer<i64> {
    Ok(api.action_add_password_account(input).await?)
}

/// Opens the browser and waits until the user has logged in there.
#[tauri::command]
async fn action_add_oauth_account(
    window: WebviewWindow,
    api: State<'_, Api>,
    provider: OAuthProvider,
    email: Option<String>,
) -> Answer<i64> {
    let added = api.action_add_oauth_account(provider, email.as_deref(), open_browser);
    Ok(return_to(&window, added.await)?)
}

#[tauri::command]
async fn query_account_settings(api: State<'_, Api>, account_id: i64) -> Answer<AccountSettings> {
    Ok(api.query_account_settings(account_id).await?)
}

/// Waits for the servers of the account.
#[tauri::command]
async fn action_change_password_account(
    api: State<'_, Api>,
    account_id: i64,
    input: PasswordChange,
) -> Answer<()> {
    Ok(api
        .action_change_password_account(account_id, input)
        .await?)
}

/// Opens the browser and waits until the user has logged in there.
#[tauri::command]
async fn action_reauthorize(
    window: WebviewWindow,
    api: State<'_, Api>,
    account_id: i64,
) -> Answer<()> {
    let result = api.action_reauthorize(account_id, open_browser).await;
    Ok(return_to(&window, result)?)
}

#[tauri::command]
async fn action_remove_account(app: AppHandle, api: State<'_, Api>, account_id: i64) -> Answer<()> {
    api.action_remove_account(account_id).await?;
    let work = move || {
        app.state::<OpenedFiles>().remove(account_id);
        Ok(())
    };
    Ok(blocking(work).await?)
}

#[tauri::command]
async fn action_rename_account(
    api: State<'_, Api>,
    account_id: i64,
    name: Option<String>,
) -> Answer<()> {
    Ok(api.action_rename_account(account_id, name).await?)
}

async fn open_browser(address: String) -> mail_engine::Result<()> {
    blocking(move || open::that_detached(address).map_err(Error::Browser)).await
}

/// Shows the window again after a login in the browser.
fn return_to<T>(window: &WebviewWindow, result: mail_engine::Result<T>) -> mail_engine::Result<T> {
    if !matches!(result, Err(Error::Cancelled)) {
        come_back(window);
    }
    result
}

fn come_back<R: Runtime>(window: &WebviewWindow<R>) {
    let _ = window.unminimize();
    let _ = window.set_focus();
}

#[tauri::command]
fn action_cancel_attempt(api: State<'_, Api>) {
    api.action_cancel_attempt();
}

#[tauri::command]
fn action_sync_now(api: State<'_, Api>, account_id: i64) {
    api.action_sync_now(account_id);
}

/// Opens a copy of an attachment with the program that the system uses for it.
#[tauri::command]
async fn action_open_attachment(
    app: AppHandle,
    api: State<'_, Api>,
    attachment_id: i64,
) -> Answer<()> {
    Ok(open_file(app, api.attachment(attachment_id).await?.into()).await?)
}

async fn open_file(app: AppHandle, file: Attached) -> mail_engine::Result<()> {
    let work = move || {
        let path = app.state::<OpenedFiles>().copy(&file)?;
        open::that_detached(path).map_err(Error::File)
    };
    blocking(work).await
}

/// Asks where to save an attachment. Returns whether it was saved.
#[tauri::command]
async fn action_save_attachment(
    window: WebviewWindow,
    api: State<'_, Api>,
    attachment_id: i64,
) -> Answer<bool> {
    Ok(save_file(window, api.attachment(attachment_id).await?.into()).await?)
}

/// Returns whether the user has chosen a place.
async fn save_file(window: WebviewWindow, file: Attached) -> mail_engine::Result<bool> {
    let work = move || {
        let dialog = window.dialog().file().set_parent(&window);
        let chosen = dialog.set_file_name(file.name()).blocking_save_file();
        let Some(path) = chosen.and_then(|path| path.into_path().ok()) else {
            return Ok(false);
        };
        file.save(&path)?;
        Ok(true)
    };
    blocking(work).await
}

/// Opens a link in the browser, after the user saw where it goes.
#[tauri::command]
async fn action_open_link(address: String) -> Answer<()> {
    let link = safe_link(&address).ok_or(Error::UnsafeLink)?;
    let work = move || open::that_detached(link.as_str()).map_err(Error::File);
    Ok(blocking(work).await?)
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> mail_engine::Result<T> + Send + 'static,
) -> mail_engine::Result<T> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|_| Error::Panicked)?
}

/// Whether the clock of this computer has 24 hours, or `None` if the page has to know better.
#[tauri::command]
fn query_clock() -> Option<bool> {
    #[cfg(windows)]
    return colimail_webview2::clock::has_24_hours();
    #[cfg(not(windows))]
    None
}

#[tauri::command]
async fn query_outbox(api: State<'_, Api>) -> Answer<Vec<OutboxEntry>> {
    Ok(api.query_outbox().await?)
}

/// Does not wait for the server.
#[tauri::command]
async fn action_retry_sending(api: State<'_, Api>, id: i64) -> Answer<()> {
    Ok(api.action_retry_sending(id).await?)
}

/// Sends a message at another time, in Unix seconds.
#[tauri::command]
async fn action_schedule(api: State<'_, Api>, id: i64, send_at: i64) -> Answer<()> {
    Ok(api.action_schedule(id, send_at).await?)
}

/// Does not wait for the server.
#[tauri::command]
async fn action_send_now(api: State<'_, Api>, id: i64) -> Answer<()> {
    Ok(api.action_send_now(id).await?)
}

/// Does not wait for the server.
#[tauri::command]
async fn action_confirm_sent(api: State<'_, Api>, id: i64) -> Answer<()> {
    Ok(api.action_confirm_sent(id).await?)
}

#[tauri::command]
async fn action_dismiss_copy(api: State<'_, Api>, id: i64) -> Answer<()> {
    Ok(api.action_dismiss_copy(id).await?)
}

/// The default data directory. The same as `app_data_dir` of Tauri, which only exists once the
/// application runs.
fn data_dir(identifier: &str, options: &Options) -> Option<PathBuf> {
    let usual = || Some(dirs::data_dir()?.join(identifier));
    options.data_dir.clone().or_else(usual)
}

async fn open_gate(data_dir: PathBuf, edition: Edition) -> mail_engine::Result<Gate> {
    let dir = data_dir.clone();
    let service = edition.keyring_service();
    let secrets = blocking(move || Ok(KeyringSecretStore::open(service, &dir)?)).await?;
    Gate::new(data_dir, Arc::new(secrets)).await
}

async fn open(vault: Arc<Vault>) -> mail_engine::Result<Api> {
    let clients = match std::env::var_os("COLIMAIL_OAUTH_CREDENTIALS") {
        Some(path) => OAuthClients::load(&PathBuf::from(path))?,
        None => OAuthClients::parse(OAUTH_CLIENTS)?,
    };
    let (store, accounts) = mail_engine::gate::open(vault, clients).await?;
    // Before any window for writing can be opened.
    mail_engine::compose::recover(&store).await?;
    // For test servers, as `mail-cli --trust` does.
    let (connector, smtp) = match std::env::var_os("COLIMAIL_TRUST") {
        Some(path) => {
            let authority = std::fs::read_to_string(PathBuf::from(path))
                .map_err(|error| mail_engine::Error::Store(error.into()))?;
            (
                Connector::trusting(&authority)?,
                SmtpConnector::trusting(&authority)?,
            )
        }
        None => (Connector::new()?, SmtpConnector::new()),
    };
    let sync = Sync::new(Arc::clone(&store), accounts.clone(), connector);
    Ok(Api::start(
        sync,
        accounts,
        store,
        smtp,
        Web::new(proxies::of_system()),
        Intervals::default(),
    ))
}

/// Opens the main window, unless the application was started into the tray.
fn open_first_window(app: &AppHandle, options: &Options) {
    /// How long the desktop can take after the login until it shows icons.
    const DESKTOP: Duration = Duration::from_secs(20);
    if let Some(link) = &options.mail {
        // Whoever has clicked it wants to write, and not to read.
        return mail_links::open(app, link.clone());
    }
    let app = app.clone();
    let patience = if options.background {
        DESKTOP
    } else {
        Duration::ZERO
    };
    tauri::async_runtime::spawn(async move {
        let start = Instant::now();
        while start.elapsed() < patience {
            if tray::is_usable(&app).await {
                if gate::is_locked(&app) {
                    notifications::show_closed(&app);
                }
                return;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        if message_view::show_window(&app).await.is_err() {
            // There would be nothing to see.
            error!("cannot open the first window");
            app.exit(1);
        }
    });
}

/// Opens the data, or remembers why that does not work. Nothing is deleted then.
fn set_up(app: &tauri::App, options: &mut Options) -> Result<(), Box<dyn std::error::Error>> {
    let identifier = &app.config().identifier;
    let data_dir = data_dir(identifier, options).ok_or(tauri::Error::UnknownPath)?;
    let edition = Edition::of_identifier(identifier);
    app.manage(CurrentLanguage::read(&data_dir));
    app.manage(logs::Directory::of(&data_dir));
    app.manage(quit::Quitting::default());
    app.manage(message_view::Opening::default());
    app.manage(printing::Pages::default());
    app.manage(compose_window::SignatureRequest::default());
    app.manage(templates::TemplatesRequest::default());
    app.manage(mail_links::Waiting::default());
    app.manage(unread::Unread::default());
    // Before anything else touches the data.
    let wish = match &options.mail {
        Some(link) => Wish::Mail(link.clone()),
        None if options.background => Wish::Nothing,
        None => Wish::Show,
    };
    let instance = match instance::claim(&data_dir, &wish) {
        Ok(Claim::First(instance)) => instance,
        Ok(Claim::Running) => std::process::exit(0),
        Err(error) => {
            // The logs belong to the other process, or cannot be written either.
            let error = match error.kind() {
                ErrorKind::TimedOut => Error::OtherInstance,
                _ => Error::DataDir(error),
            };
            startup::fail(app.handle(), &error, &data_dir);
            updates::prepare(app.handle(), &data_dir);
            return Ok(());
        }
    };
    logs::start(&data_dir);
    info!(
        version = %app.package_info().version,
        background = options.background,
        "the application starts"
    );
    #[cfg(target_os = "macos")]
    quit::catch_system(app.handle());
    if updates::prepare(app.handle(), &data_dir) {
        // The user has just worked with the application, however that was started.
        options.background = false;
    }
    app.manage(OpenedFiles::new(&data_dir));
    app.manage(saving::Saves::new(&data_dir));
    web_data::forget_history(app.handle());
    app.manage(version_one::Old::new(edition, options));
    notifications::prepare(app.handle(), &data_dir);
    let handle = app.handle().clone();
    let dir = data_dir.clone();
    // The engine starts tasks, so it needs the runtime of Tauri, which keeps running.
    let gate = tauri::async_runtime::block_on(async move {
        let gate = open_gate(dir, edition).await?;
        // Otherwise the user has to enter the password first.
        if let Some(vault) = gate.vault() {
            gate::start(handle, vault).await?;
        }
        mail_engine::Result::Ok(gate)
    });
    match gate {
        Ok(gate) => {
            info!(locked = gate.vault().is_none(), "the data was found");
            app.manage(gate);
        }
        Err(error) => startup::fail(app.handle(), &error, &data_dir),
    }
    // Without it, closing the last window ends the application.
    if tray::create(app.handle()).is_err() {
        warn!("there is no icon in the tray");
    }
    let handle = app.handle().clone();
    let grant = move |wish| match wish {
        Wish::Show => tray::open(&handle),
        Wish::Mail(link) => mail_links::open(&handle, link),
        Wish::Nothing => {}
        Wish::Quit => quit::request(&handle),
    };
    app.manage(instance.listen(grant)?);
    Ok(())
}

/// Ends everything that uses the data. Only the first call does something.
fn finish(app: &AppHandle) {
    static IS_DONE: AtomicBool = AtomicBool::new(false);
    if IS_DONE.swap(true, Ordering::Relaxed) {
        return;
    }
    if let Some(running) = app.try_state::<Running>() {
        running.leave();
    }
    notifications::clear(app);
    unread::forget(app);
    #[cfg(windows)]
    colimail_webview2::menu::forget_menus();
    // Before the database, because there may be little time if the computer shuts down.
    if let Some(files) = app.try_state::<OpenedFiles>() {
        files.finish();
    }
    if let Some(saves) = app.try_state::<saving::Saves>() {
        saves.finish();
    }
    web_data::forget_crashes(app);
    quit::finish(app);
    info!("the application ends");
    mail_log::flush(LAST_LINES);
}

fn print_version(config: &tauri::Config) {
    #[cfg(windows)]
    colimail_webview2::console::attach_to_parent();
    let name = config.product_name.as_deref().unwrap_or_default();
    // Not `println!`, which panics if there is nowhere to write to.
    let _ = writeln!(
        std::io::stdout(),
        "{name} {}\nCopyright © 2025-2026 {} and Colimail contributors\nWebsite: {}\n\
         Source code: {}\nLicense: {}",
        env!("CARGO_PKG_VERSION"),
        env!("CARGO_PKG_AUTHORS"),
        env!("CARGO_PKG_HOMEPAGE"),
        env!("CARGO_PKG_REPOSITORY"),
        env!("CARGO_PKG_LICENSE"),
    );
}

/// What installers ask for. Returns whether it has worked. Nothing of the application is started.
fn run(errand: Errand, config: &tauri::Config, options: &Options) -> bool {
    /// Time to answer the question whether to quit although messages were not sent yet.
    const PATIENCE: Duration = Duration::from_mins(2);
    let Some(data_dir) = data_dir(&config.identifier, options) else {
        return false;
    };
    let has_quit = instance::quit(&data_dir, PATIENCE);
    if errand == Errand::Uninstall {
        let name = config.product_name.as_deref().unwrap_or_default();
        let _ = autostart::remove(name);
        notifications::forget(&config.identifier);
    }
    has_quit
}

fn main() {
    // What a server sent can make a parser panic, and the usual message quotes it.
    mail_log::replace_panic_hook();
    let context = tauri::generate_context!();
    let mut options = Options::read();
    if options.errand == Some(Errand::Version) {
        print_version(context.config());
        return;
    }
    if let Some(errand) = options.errand {
        let has_worked = run(errand, context.config(), &options);
        std::process::exit(if has_worked { 0 } else { 1 });
    }
    let mut builder = tauri::Builder::default();
    if Edition::of_identifier(&context.config().identifier) == Edition::Release {
        // Development builds have no configuration for it.
        builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    }
    builder
        .plugin(tauri_plugin_dialog::init())
        .register_asynchronous_uri_scheme_protocol(message_view::PROTOCOL, message_view::serve)
        .register_asynchronous_uri_scheme_protocol(compose_window::PROTOCOL, compose_window::serve)
        .setup(move |app| {
            set_up(app, &mut options)?;
            app.manage(startup::Restart::new(&options));
            // Last, because it asks for data at once.
            open_first_window(app.handle(), &options);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            query_app_version,
            chrome::action_window,
            chrome::query_window,
            context_menu::query_menu,
            context_menu::action_answer_menu,
            startup::query_start_problem,
            startup::action_restart,
            updates::query_update,
            updates::action_check_update,
            updates::action_download_update,
            updates::action_install_update,
            version_one::query_old_drafts,
            version_one::action_decide_old_drafts,
            logs::action_export_logs,
            logs::action_report_page_error,
            user_session::query_user_session,
            user_session::action_request_code,
            user_session::action_sign_in_with_code,
            user_session::action_sign_in_with_google,
            user_session::action_cancel_sign_in,
            user_session::action_sign_out,
            user_session::action_delete_user,
            gate::query_protection,
            gate::action_unlock,
            gate::action_start_over,
            gate::action_set_master_password,
            gate::action_change_master_password,
            gate::action_remove_master_password,
            query_accounts,
            query_folders,
            query_messages,
            query_message_ids,
            query_addresses,
            action_hide_address,
            query_search,
            query_rows,
            message_matches::query_text_matches,
            message_matches::action_mark_matches,
            query_conversation,
            query_missing,
            query_position,
            query_preferences,
            action_change_preferences,
            fonts::query_fonts,
            query_trusted_senders,
            action_trust_sender,
            action_distrust_sender,
            autostart::query_autostart,
            autostart::action_set_autostart,
            language::action_use_language,
            notifications::action_take_target,
            notifications::action_play_sound,
            query_message,
            action_unsubscribe,
            action_mark,
            query_read_all,
            action_read_all,
            query_empty,
            action_empty,
            action_move,
            action_archive,
            action_junk,
            query_promotions,
            query_promotion_reason,
            action_shown,
            action_sort,
            query_undo,
            action_undo,
            action_delete,
            action_create_folder,
            action_rename_folder,
            query_folder_destinations,
            action_move_folder,
            query_folder_deletion,
            action_delete_folder,
            query_folder_choices,
            action_choose_folder,
            query_failures,
            action_retry_failure,
            action_dismiss_failure,
            query_account_setup,
            action_add_password_account,
            action_add_oauth_account,
            query_account_settings,
            action_change_password_account,
            action_reauthorize,
            action_remove_account,
            action_rename_account,
            action_cancel_attempt,
            action_sync_now,
            action_open_attachment,
            action_save_attachment,
            saving::query_saves,
            saving::action_save_attachments,
            saving::action_save_again,
            saving::action_dismiss_save,
            action_open_link,
            printing::action_print,
            compose_window::action_compose,
            compose_window::action_compose_link,
            compose_window::query_signatures,
            compose_window::action_set_signature,
            compose_window::action_edit_signature,
            compose_window::action_take_signature_request,
            templates::query_templates,
            templates::action_add_template,
            templates::action_change_template,
            templates::action_delete_template,
            templates::action_manage_templates,
            templates::action_take_templates_request,
            compose_window::action_answer,
            compose_window::query_composition,
            compose_window::query_quote,
            compose_window::action_edit_draft,
            compose_window::action_save_draft,
            compose_window::query_draft_state,
            compose_window::action_name_window,
            compose_window::action_close_composition,
            compose_window::query_stray_drafts,
            compose_window::action_discard_composition,
            compose_window::action_add_picture,
            compose_window::action_pick_files,
            compose_window::action_start_file,
            compose_window::action_add_file_part,
            compose_window::action_finish_file,
            compose_window::action_cancel_file,
            compose_window::action_open_draft_file,
            compose_window::action_save_draft_file,
            compose_window::action_show_mailbox,
            compose_window::action_send_composition,
            compose_window::action_schedule_composition,
            compose_window::action_edit_unsent,
            query_clock,
            query_outbox,
            action_schedule,
            action_send_now,
            action_retry_sending,
            action_confirm_sent,
            action_dismiss_copy,
            quit::action_request_quit,
            quit::query_quitting,
            quit::action_stay,
            quit::action_quit,
        ])
        .build(context)
        .expect("failed to start the Tauri application")
        .run(|app, event| {
            match event {
                // With a code, it is what the application itself has decided.
                RunEvent::ExitRequested {
                    code: None, api, ..
                } => {
                    api.prevent_exit();
                    quit::last_window_closed(app);
                }
                // This also comes when the user logs out of Windows.
                RunEvent::Exit => finish(app),
                #[cfg(target_os = "macos")]
                RunEvent::Reopen { .. } => tray::open(app),
                _ => {}
            }
        });
}
