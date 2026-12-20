//! Desktop shell: windows, tray, notifications, updates and command forwarding. Business logic
//! belongs in `crates/`.

// Do not open a console window next to the application in Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{path::PathBuf, sync::Arc};

use mail_engine::{
    Accounts, Connector, Intervals, KeyringSecretStore, OAuthClients, Store, Sync,
    api::{AccountView, Api, ApiError, Cursor, FolderView, MessagePage, MessageSlice, Opened},
};
use tauri::{Emitter, Manager, State};

/// Separates the secrets of development builds from those of v1 (DESIGN.md section 9).
const KEYRING_SERVICE: &str = "com.colimail.v2dev";
/// The name of the event that carries [`mail_engine::api::Event`].
const EVENT: &str = "mail";
const PAGE: u32 = 100;

type Answer<T> = Result<T, ApiError>;

/// Returns the version of the running application.
#[tauri::command]
fn query_app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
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
    folder_id: i64,
    offset: u32,
    limit: u32,
) -> Answer<MessageSlice> {
    Ok(api.query_messages(folder_id, offset, limit).await?)
}

#[tauri::command]
async fn query_message_ids(
    api: State<'_, Api>,
    folder_id: i64,
    offset: u32,
    limit: u32,
) -> Answer<Vec<i64>> {
    Ok(api.query_message_ids(folder_id, offset, limit).await?)
}

#[tauri::command]
async fn query_search(
    api: State<'_, Api>,
    query: String,
    account_id: Option<i64>,
    after: Option<Cursor>,
) -> Answer<MessagePage> {
    Ok(api.query_search(query, account_id, after, PAGE).await?)
}

#[tauri::command]
async fn query_message(api: State<'_, Api>, message_id: i64) -> Answer<Opened> {
    Ok(api.query_message(message_id).await?)
}

#[tauri::command]
fn action_sync_now(api: State<'_, Api>, account_id: i64) {
    api.action_sync_now(account_id);
}

/// The data of development builds stays apart from v1. `COLIMAIL_DATA_DIR` chooses another
/// directory, for example the one of `mail-cli`.
fn data_dir(app: &tauri::App) -> tauri::Result<PathBuf> {
    match std::env::var_os("COLIMAIL_DATA_DIR") {
        Some(dir) => Ok(PathBuf::from(dir)),
        None => app.path().app_data_dir(),
    }
}

async fn open(data_dir: PathBuf) -> mail_engine::Result<Api> {
    let (store, secrets) = tauri::async_runtime::spawn_blocking(move || {
        let secrets = KeyringSecretStore::open(KEYRING_SERVICE, &data_dir)?;
        let store = Store::open(&data_dir, &secrets)?;
        mail_engine::Result::Ok((Arc::new(store), Arc::new(secrets)))
    })
    .await
    .map_err(|_| mail_engine::Error::Panicked)??;
    let clients = match std::env::var_os("COLIMAIL_OAUTH_CREDENTIALS") {
        Some(path) => OAuthClients::load(&PathBuf::from(path))?,
        None => OAuthClients::default(),
    };
    let accounts = Accounts::new(Arc::clone(&store), secrets, clients);
    // For test servers, as `mail-cli --trust` does.
    let connector = match std::env::var_os("COLIMAIL_TRUST") {
        Some(path) => {
            let authority = std::fs::read_to_string(PathBuf::from(path))
                .map_err(|error| mail_engine::Error::Store(error.into()))?;
            Connector::trusting(&authority)?
        }
        None => Connector::new()?,
    };
    let sync = Sync::new(Arc::clone(&store), accounts.clone(), connector);
    Ok(Api::start(sync, accounts, store, Intervals::default()))
}

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let data_dir = data_dir(app)?;
            let handle = app.handle().clone();
            // The engine starts tasks, so it needs the runtime of Tauri, which keeps running.
            let api = tauri::async_runtime::block_on(async move {
                let api = open(data_dir).await?;
                api.events(move |event| {
                    // Only fails if the window is gone, and then nobody needs it.
                    let _ = handle.emit(EVENT, event);
                });
                mail_engine::Result::Ok(api)
            })?;
            app.manage(api);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            query_app_version,
            query_accounts,
            query_folders,
            query_messages,
            query_message_ids,
            query_search,
            query_message,
            action_sync_now,
        ])
        .run(tauri::generate_context!())
        .expect("failed to run the Tauri application");
}
