//! The icon that is there while the application has no window (DESIGN.md section 8).

use mail_engine::api::Api;
use tauri::{
    AppHandle, Manager, Wry,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent},
};
use tracing::error;

use crate::{compose_window, gate, language, message_view, quit, startup, unread};

const ID: &str = "main";
const OPEN: &str = "open";
const COMPOSE: &str = "compose";
const QUIT: &str = "quit";

fn menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let language = language::current(app);
    let item = |id, text| MenuItem::with_id(app, id, text, true, None::<&str>);
    let open = item(OPEN, language.open())?;
    let quit = item(QUIT, language.quit())?;
    if gate::is_locked(app) {
        return Menu::with_items(app, &[&open, &quit]);
    }
    let compose = item(COMPOSE, language.compose())?;
    Menu::with_items(app, &[&open, &compose, &quit])
}

pub fn tooltip(app: &AppHandle) -> String {
    let name = &app.package_info().name;
    if startup::has_failed(app) {
        language::current(app).failed(name)
    } else if gate::is_locked(app) {
        language::current(app).locked(name)
    } else {
        match unread::count(app) {
            0 => name.clone(),
            count => format!("{name} - {}", language::current(app).unread(count)),
        }
    }
}

/// Shows the icon. Must be called on the main thread.
pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let tray = TrayIconBuilder::with_id(ID)
        .menu(&menu(app)?)
        // Elsewhere, the menu comes with the right button, and the left one opens the window.
        .show_menu_on_left_click(cfg!(target_os = "macos"))
        .tooltip(tooltip(app))
        .on_menu_event(|app, event| match event.id().as_ref() {
            OPEN => open(app),
            COMPOSE => compose(app),
            QUIT => quit::request(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
                && !cfg!(target_os = "macos")
            {
                open(tray.app_handle());
            }
        })
        .icon(unread::tray_icon(app));
    let tray = tray.build(app)?;
    unread::watch_tray(app, &tray);
    Ok(())
}

/// Shows the menu in the current language, and only with what is possible now.
pub fn update(app: &AppHandle) {
    if let Some(tray) = app.tray_by_id(ID)
        && let Ok(menu) = menu(app)
    {
        let _ = tray.set_menu(Some(menu));
    }
    unread::show(app);
}

pub fn icon(app: &AppHandle) -> Option<TrayIcon> {
    app.tray_by_id(ID)
}

/// Opens the main window without waiting for it.
pub fn open(app: &AppHandle) {
    let app = app.clone();
    // Windows would block forever if an event handler did this itself.
    tauri::async_runtime::spawn(async move {
        if message_view::show_window(&app).await.is_err() {
            error!("cannot open the main window");
        }
    });
}

fn compose(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(api) = app.try_state::<Api>() else {
            // The user has to unlock it first.
            let _ = message_view::show_window(&app).await;
            return;
        };
        let api = api.inner().clone();
        // Without an account, there is nobody to write as.
        let has_account =
            matches!(api.query_accounts().await, Ok(accounts) if !accounts.is_empty());
        let composed = has_account && compose_window::compose(&app, &api, None).await.is_ok();
        if !composed {
            let _ = message_view::show_window(&app).await;
        }
    });
}

/// Whether the user can see the icon. If not, the application must not go on without a window,
/// because nobody could open or end it.
pub async fn is_usable(app: &AppHandle) -> bool {
    app.tray_by_id(ID).is_some() && has_host().await
}

#[cfg(not(target_os = "linux"))]
async fn has_host() -> bool {
    true
}

/// Not every desktop shows such icons. GNOME needs an extension for them. Those that do say so.
#[cfg(target_os = "linux")]
async fn has_host() -> bool {
    use std::time::Duration;

    let ask = async {
        let bus = zbus::Connection::session().await?;
        let watcher = zbus::Proxy::new(
            &bus,
            "org.kde.StatusNotifierWatcher",
            "/StatusNotifierWatcher",
            "org.kde.StatusNotifierWatcher",
        )
        .await?;
        watcher
            .get_property::<bool>("IsStatusNotifierHostRegistered")
            .await
    };
    matches!(
        tokio::time::timeout(Duration::from_secs(2), ask).await,
        Ok(Ok(true))
    )
}
