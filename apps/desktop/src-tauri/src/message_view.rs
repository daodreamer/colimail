//! Isolates messages from the application (DESIGN.md section 7): they come from a protocol of their
//! own, whose headers forbid everything but styles and pictures, and nothing in them can navigate.

use mail_engine::{
    View,
    api::{Api, LinkView},
};
use tauri::{
    AppHandle, Emitter, Manager, Runtime, UriSchemeContext, UriSchemeResponder, Url, WebviewWindow,
    WebviewWindowBuilder,
    http::{Request, Response, header},
    webview::NewWindowResponse,
};

#[cfg(windows)]
use crate::context_menu;
use crate::{chrome, printing::Pages, web_data};

/// The frontend uses the same name (`api.ts`), and so does the CSP in `tauri.conf.json`.
pub const PROTOCOL: &str = "mail";
/// The event for the key that would print the whole window.
#[cfg(windows)]
const PRINT_EVENT: &str = "print";
/// The event that asks the user whether to open a link.
const LINK_EVENT: &str = "link";

/// Where messages come from, and the application itself. WebView2 only knows web addresses.
pub const ORIGINS: (&str, &str) = if cfg!(windows) {
    ("http://mail.localhost", "http://tauri.localhost")
} else {
    ("mail://localhost", "tauri://localhost")
};

/// A page that is printed is a window of its own. It does not even get what lets links open windows.
fn policy(is_printed: bool) -> String {
    let (messages, application) = ORIGINS;
    let development = if tauri::is_dev() {
        " http://localhost:1430"
    } else {
        ""
    };
    let around = if is_printed {
        "frame-ancestors 'none'; sandbox".to_owned()
    } else {
        format!("frame-ancestors {application}{development}; sandbox allow-popups")
    };
    format!(
        "default-src 'none'; style-src 'unsafe-inline'; img-src data: {messages}; \
         form-action 'none'; base-uri 'none'; {around}"
    )
}

fn respond(view: View, is_printed: bool) -> Response<Vec<u8>> {
    Response::builder()
        .status(view.status)
        .header(header::CONTENT_TYPE, view.content_type)
        .header(header::CONTENT_SECURITY_POLICY, policy(is_printed))
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::REFERRER_POLICY, "no-referrer")
        .header(header::CACHE_CONTROL, "no-store")
        // Browsers look up the names of all links in a page in advance, which would tell the
        // sender that the message was opened.
        .header(header::X_DNS_PREFETCH_CONTROL, "off")
        .body(view.body)
        .expect("all headers are valid")
}

/// Answers the requests of the message protocol.
pub fn serve<R: Runtime>(
    context: UriSchemeContext<'_, R>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let app = context.app_handle();
    let printed = app.try_state::<Pages>();
    let page = printed.and_then(|it| it.page(context.webview_label(), request.uri().path()));
    if let Some(page) = page {
        return responder.respond(respond(page, true));
    }
    let Some(api) = app.try_state::<Api>() else {
        return responder.respond(respond(View::missing(), false));
    };
    let api = api.inner().clone();
    tauri::async_runtime::spawn(async move {
        let address = request.uri();
        let view = api.view(address.path(), address.query()).await;
        responder.respond(respond(view, false));
    });
}

/// The application may only show itself and messages. On Windows this does not see where frames go,
/// but the CSP of the application does.
pub fn may_navigate(url: &Url) -> bool {
    let (messages, application) = ORIGINS;
    let is_at = |origin: &str| {
        url.as_str()
            .strip_prefix(origin)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']))
    };
    is_at(messages)
        || is_at(application)
        || url.as_str() == "about:blank"
        || tauri::is_dev() && is_at("http://localhost:1430")
}

/// Reads the address that the sanitizer put into a link. No others are accepted.
pub fn clicked_link(url: &Url) -> Option<LinkView> {
    let query = url.as_str().strip_prefix(ORIGINS.0)?;
    LinkView::new(query.strip_prefix("/link?")?)
}

/// Opens the main window. Links in messages ask for new windows, which are never opened: the user
/// sees where the link goes first, and the browser opens it.
fn open_window(app: &AppHandle) -> tauri::Result<()> {
    let window = web_data::open_window(app, |app| {
        let config = &app.config().app.windows[0];
        let handle = app.clone();
        let window = chrome::blend(WebviewWindowBuilder::from_config(app, config)?)
            .min_inner_size(760.0, 520.0)
            .on_navigation(may_navigate)
            .on_new_window(move |url, _| {
                if let Some(link) = clicked_link(&url) {
                    let _ = handle.emit(LINK_EVENT, link);
                }
                NewWindowResponse::Deny
            });
        #[cfg(windows)]
        let window = context_menu::forget_with_page(window);
        Ok(window)
    })?;
    #[cfg(windows)]
    {
        context_menu::take_over(&window)?;
        crate::unread::watch_window(app, &window);
        let handle = window.clone();
        window.with_webview(move |webview| {
            let on_key = move || drop(handle.emit_to(handle.label(), PRINT_EVENT, ()));
            if let Err(error) = colimail_webview2::take_over_printing(&webview.controller(), on_key)
            {
                tracing::warn!(%error, "the browser keeps its key for printing");
            }
        })?;
    }
    #[cfg(not(windows))]
    let _ = window;
    Ok(())
}

/// The main window, if it is open.
pub fn window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window(&app.config().app.windows[0].label)
}

/// Only one thing at a time may find out that there is no main window, and open it.
#[derive(Default)]
pub struct Opening(tokio::sync::Mutex<()>);

/// Brings the main window to the front, or opens it. Must not be called in an event handler, which
/// would deadlock on Windows.
pub async fn show_window(app: &AppHandle) -> tauri::Result<()> {
    let opening = app.state::<Opening>();
    let _turn = opening.0.lock().await;
    match window(app) {
        Some(window) => {
            window.unminimize()?;
            window.set_focus()
        }
        None => open_window(app),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_application_and_messages_can_be_shown() {
        let (messages, application) = ORIGINS;
        for good in [format!("{messages}/message/1"), format!("{application}/")] {
            assert!(may_navigate(&good.parse().unwrap()), "{good}");
        }
        for bad in [
            "https://example.com/",
            "http://ipc.localhost/canary",
            "http://tauri.localhost.example.com/",
            "file:///etc/passwd",
            "data:text/html,x",
        ] {
            assert!(!may_navigate(&bad.parse().unwrap()), "{bad}");
        }
    }

    #[test]
    fn only_sanitized_links_are_followed() {
        let link = |address: &str| clicked_link(&address.parse().unwrap());
        let found = link(&format!(
            "{}/link?https%3A%2F%2Fexample%2Ecom%2Fa",
            ORIGINS.0
        ))
        .unwrap();
        assert_eq!(found.target, "example.com");
        assert_eq!(found.address, "https://example.com/a");
        assert!(!found.is_mail);
        let mail = format!(
            "{}/link?mailto%3Aa%40x%2Eexample%3Fsubject%3DA%2520B",
            ORIGINS.0
        );
        let mail = link(&mail).unwrap();
        assert_eq!(mail.address, "mailto:a@x.example?subject=A%20B");
        assert!(mail.is_mail);
        let own = format!("{}/link?http%3A%2F%2Ftauri%2Elocalhost%2F", ORIGINS.0);
        for bad in [
            "https://example.com/",
            "https://x.example/link?mailto:a",
            &own,
        ] {
            assert_eq!(link(bad), None, "{bad}");
        }
    }

    #[test]
    fn pages_get_no_permissions() {
        let view = View {
            status: 200,
            content_type: "text/html",
            body: Vec::new(),
        };
        let policy = |is_printed| {
            let response = respond(view.clone(), is_printed);
            let policy = &response.headers()["content-security-policy"];
            policy.to_str().unwrap().to_owned()
        };
        assert!(policy(true).ends_with("frame-ancestors 'none'; sandbox"));
        let policy = policy(false);
        assert!(policy.contains("default-src 'none'"));
        assert!(policy.ends_with("sandbox allow-popups"), "{policy}");
        assert!(!policy.contains("script") && !policy.contains("same-origin"));
        let response = respond(view, true);
        assert_eq!(response.headers()["x-dns-prefetch-control"], "off");
    }
}
