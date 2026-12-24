//! Finds out through which proxies the system wants an address to be reached (DESIGN.md section 7).
//! This module only knows the rules. Whoever starts the application passes in how to ask the system.
//!
//! What cannot be understood is [`Route::Unknown`] and never [`Route::Direct`], because the user may
//! have a proxy so that others do not see where they are.

pub mod pac;

use std::{env, fmt, future::Future, pin::Pin, sync::Arc};

use hyper_util::client::proxy::matcher::Matcher;
pub use url::Url;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Http,
    /// Itself reached with TLS.
    Https,
    Socks4,
    Socks5,
    /// The system does not say which version.
    Socks,
}

/// A proxy.
#[derive(Clone, PartialEq, Eq)]
pub struct Server {
    kind: Kind,
    /// As in an address, so with brackets if it is one of IPv6.
    host: String,
    port: u16,
    login: Option<(String, String)>,
}

impl fmt::Debug for Server {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Without the password.
        write!(f, "{:?} {}:{}", self.kind, self.host, self.port)
    }
}

impl Server {
    /// Reads `[scheme://][user:password@]host[:port]`.
    fn parse(text: &str, usual: Kind) -> Option<Self> {
        let (kind, rest) = match text.split_once("://") {
            None => (usual, text),
            Some((scheme, rest)) => {
                let kind = match scheme.to_ascii_lowercase().as_str() {
                    "http" => Kind::Http,
                    "https" => Kind::Https,
                    "socks4" | "socks4a" => Kind::Socks4,
                    "socks5" | "socks5h" => Kind::Socks5,
                    "socks" => Kind::Socks,
                    _ => return None,
                };
                (kind, rest)
            }
        };
        // With a scheme of its own, a usual port is not left out.
        let address = Url::parse(&format!("proxy://{rest}")).ok()?;
        let host = address.host_str().filter(|host| !host.is_empty())?;
        if !matches!(address.path(), "" | "/") {
            return None;
        }
        let decode = |text: &str| {
            // The same encoding as in forms, except for these.
            let text = text.replace('+', "%2B").replace('&', "%26");
            let (text, _) = url::form_urlencoded::parse(text.as_bytes()).next()?;
            Some(text.into_owned())
        };
        let login = (!address.username().is_empty()).then(|| {
            let password = address.password().and_then(decode).unwrap_or_default();
            (decode(address.username()).unwrap_or_default(), password)
        });
        Some(Self {
            kind,
            host: host.to_owned(),
            port: address.port().unwrap_or(match kind {
                Kind::Http => 80,
                Kind::Https => 443,
                Kind::Socks4 | Kind::Socks5 | Kind::Socks => 1080,
            }),
            login,
        })
    }

    pub(crate) fn host(&self) -> &str {
        &self.host
    }

    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    /// The ways to try it. With all of them, the proxy looks up the names of servers.
    pub(crate) fn clients(&self) -> Vec<reqwest::Result<reqwest::Proxy>> {
        let schemes: &[&str] = match self.kind {
            Kind::Http => &["http"],
            Kind::Https => &["https"],
            Kind::Socks4 => &["socks4a"],
            Kind::Socks5 => &["socks5h"],
            Kind::Socks => &["socks5h", "socks4a"],
        };
        let proxy = |scheme: &&str| {
            let mut address = format!("{scheme}://{}:{}", self.host, self.port);
            if let Some((user, password)) = &self.login {
                if !scheme.starts_with("socks") {
                    let proxy = reqwest::Proxy::all(address)?;
                    return Ok(proxy.basic_auth(user, password));
                }
                if let Ok(mut url) = Url::parse(&address) {
                    let _ = url.set_username(user);
                    let _ = url.set_password(Some(password));
                    address = url.into();
                }
            }
            reqwest::Proxy::all(address)
        };
        schemes.iter().map(proxy).collect()
    }
}

/// How to reach an address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    Direct,
    /// In this order. There is at least one.
    Through(Vec<Server>),
    /// There is a proxy, but it cannot be found out or used.
    Unknown,
}

impl Route {
    /// Decides what an answer with several ways means. A way without a proxy only counts if it comes
    /// first: as an alternative to a proxy that does not work, it would give away what that hides.
    fn choose(ways: impl IntoIterator<Item = Way>) -> Self {
        let ways: Vec<_> = ways.into_iter().collect();
        let is_understood = !ways.contains(&Way::Unknown);
        let mut servers = Vec::new();
        for way in ways {
            match way {
                Way::Direct if servers.is_empty() && is_understood => return Self::Direct,
                Way::Direct | Way::Unknown => {}
                Way::Through(server) => servers.push(server),
            }
        }
        if servers.is_empty() {
            Self::Unknown
        } else {
            Self::Through(servers)
        }
    }

    fn through(server: Option<Server>) -> Self {
        server.map_or(Self::Unknown, |server| Self::Through(vec![server]))
    }

    /// Reads addresses like `socks5://127.0.0.1:1080` and `direct://`, as GLib returns them.
    pub fn from_addresses<'a>(addresses: impl IntoIterator<Item = &'a str>) -> Self {
        Self::choose(addresses.into_iter().map(|address| {
            if address.starts_with("direct:") {
                Way::Direct
            } else {
                Server::parse(address, Kind::Http).into()
            }
        }))
    }
}

/// One of the ways that a system offers.
#[derive(PartialEq, Eq)]
enum Way {
    Direct,
    Through(Server),
    Unknown,
}

impl From<Option<Server>> for Way {
    fn from(server: Option<Server>) -> Self {
        server.map_or(Self::Unknown, Self::Through)
    }
}

pub type Routing<'a> = Pin<Box<dyn Future<Output = Route> + Send + 'a>>;

/// Knows the settings of the system.
pub trait SystemProxies: Send + Sync {
    /// The address has no path: scripts of a network could log it, and it can name the recipient.
    /// The user can change the settings at any time.
    fn route(&self, address: Url) -> Routing<'_>;
}

/// For systems without such settings, and for tests.
pub struct NoProxies;

impl SystemProxies for NoProxies {
    fn route(&self, _: Url) -> Routing<'_> {
        Box::pin(async { Route::Direct })
    }
}

/// The variables that many programs know. They come before the settings of the system.
#[derive(Clone, Default)]
struct Variables {
    http: String,
    https: String,
    all: String,
    no: String,
}

impl Variables {
    fn read() -> Self {
        // A server that runs programs for web pages takes `HTTP_PROXY` from whoever asks for one.
        if env::var_os("REQUEST_METHOD").is_some() {
            return Self::default();
        }
        let read = |name: &str| {
            env::var(name)
                .or_else(|_| env::var(name.to_ascii_lowercase()))
                .unwrap_or_default()
        };
        Self {
            http: read("HTTP_PROXY"),
            https: read("HTTPS_PROXY"),
            all: read("ALL_PROXY"),
            no: read("NO_PROXY"),
        }
    }

    /// `None` if they do not say anything about it.
    fn route(&self, address: &Url) -> Option<Route> {
        let own = match address.scheme() {
            "https" => &self.https,
            _ => &self.http,
        };
        let proxy = [own, &self.all].into_iter().find(|text| !text.is_empty())?;
        // Only for the exceptions, whose rules are those of `curl`.
        let exceptions = Matcher::builder().all("http://proxy").no(&self.no).build();
        let is_exception = address
            .as_str()
            .parse()
            .is_ok_and(|address| exceptions.intercept(&address).is_none());
        Some(if is_exception {
            Route::Direct
        } else {
            Route::through(Server::parse(proxy, Kind::Http))
        })
    }
}

/// The variables, and then the system.
pub(crate) struct Proxies {
    variables: Variables,
    system: Arc<dyn SystemProxies>,
}

impl Proxies {
    pub fn new(system: Arc<dyn SystemProxies>) -> Self {
        Self {
            variables: Variables::read(),
            system,
        }
    }

    #[cfg(test)]
    pub fn without_variables(system: Arc<dyn SystemProxies>) -> Self {
        Self {
            variables: Variables::default(),
            system,
        }
    }

    pub async fn route(&self, url: &Url) -> Route {
        let mut address = url.clone();
        address.set_path("/");
        address.set_query(None);
        address.set_fragment(None);
        let _ = address.set_username("");
        let _ = address.set_password(None);
        match self.variables.route(&address) {
            Some(route) => route,
            None => self.system.route(address).await,
        }
    }
}

/// Proxies that the user has entered in Windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Manual {
    /// One for everything, or a list like `http=a:80;https=b:80;socks=c:1080`.
    pub servers: String,
    /// What is reached without them, like `*.example.com;192.168.*;<local>`.
    pub exceptions: String,
}

fn listed(text: &str) -> impl Iterator<Item = &str> {
    let parts = text.split(|c: char| c == ';' || c.is_whitespace());
    parts.filter(|part| !part.is_empty())
}

impl Manual {
    pub fn route(&self, address: &Url) -> Route {
        let mut all = None;
        let mut own = None;
        let mut socks = None;
        for part in listed(&self.servers) {
            match part.split_once('=') {
                None => all = all.or(Some(Server::parse(part, Kind::Http))),
                Some((name, server)) if name.eq_ignore_ascii_case(address.scheme()) => {
                    own = own.or(Some(Server::parse(server, Kind::Http)));
                }
                Some((name, server)) if name.eq_ignore_ascii_case("socks") => {
                    socks = socks.or(Some(Server::parse(server, Kind::Socks)));
                }
                // For other protocols.
                Some(_) => {}
            }
        }
        let Some(server) = own.or(all).or(socks) else {
            return Route::Direct;
        };
        if listed(&self.exceptions).any(|exception| is_exception(exception, address)) {
            return Route::Direct;
        }
        Route::through(server)
    }
}

/// `[scheme://]host[:port]` with `*` for anything. What is not understood is no exception.
fn is_exception(exception: &str, address: &Url) -> bool {
    let Some(host) = address.host_str() else {
        return false;
    };
    if exception.eq_ignore_ascii_case("<local>") {
        return !host.contains(['.', ':']);
    }
    let (scheme, rest) = match exception.split_once("://") {
        Some((scheme, rest)) => (Some(scheme), rest),
        None => (None, exception),
    };
    let port = rest.rsplit_once(':').filter(|(host, port)| {
        // Not the end of an address of IPv6.
        (!host.contains(':') || host.ends_with(']')) && port.bytes().all(|b| b.is_ascii_digit())
    });
    let (pattern, port) = match port {
        Some((host, port)) => (host, port.parse::<u16>().ok()),
        None => (rest, None),
    };
    let pattern = pattern.to_ascii_lowercase();
    // `.example.com` is what others write for `*.example.com`.
    let pattern = if pattern.starts_with('.') {
        format!("*{pattern}")
    } else {
        pattern
    };
    scheme.is_none_or(|scheme| scheme.eq_ignore_ascii_case(address.scheme()))
        && port.is_none_or(|port| address.port_or_known_default() == Some(port))
        && matches_pattern(pattern.as_bytes(), host.to_ascii_lowercase().as_bytes())
}

fn matches_pattern(pattern: &[u8], text: &[u8]) -> bool {
    let mut parts = pattern.split(|&byte| byte == b'*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let Some(last) = parts.next_back() else {
        return rest.is_empty();
    };
    for part in parts.filter(|part| !part.is_empty()) {
        let Some(at) = rest.windows(part.len()).position(|window| window == part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    rest.ends_with(last)
}

/// Reads the output of `scutil --proxy`, with which macOS shows its settings. `None` if it is
/// something else.
///
/// A script cannot be run there, so with one the way is unknown. Automatic detection is ignored:
/// nobody can tell without a script whether there is a proxy, and usually there is none.
pub fn route_on_macos(settings: &str, address: &Url) -> Option<Route> {
    let mut lines = settings.lines().map(str::trim);
    lines.find(|line| *line == "<dictionary> {")?;
    let mut values = Vec::new();
    let mut exceptions = Vec::new();
    // Names of dictionaries and lists around the line. There are some for single networks.
    let mut around: Vec<&str> = Vec::new();
    for line in lines {
        if line == "}" {
            if around.pop().is_none() {
                break;
            }
            continue;
        }
        let Some((name, value)) = line.split_once(" : ") else {
            continue;
        };
        if value.ends_with('{') {
            around.push(name);
        } else if around.is_empty() {
            values.push((name, value));
        } else if around == ["ExceptionsList"] {
            exceptions.push(value);
        }
    }
    let get = |name: &str| values.iter().find(|(known, _)| *known == name);
    let get = |name: &str| get(name).map(|(_, value)| *value);
    let is_on = |name: &str| get(name) == Some("1");
    if is_on("ProxyAutoConfigEnable") {
        return Some(Route::Unknown);
    }
    let own = if address.scheme() == "https" {
        "HTTPS"
    } else {
        "HTTP"
    };
    let used = [(own, Kind::Http), ("SOCKS", Kind::Socks5)];
    let Some((name, kind)) = used
        .into_iter()
        .find(|(name, _)| is_on(&format!("{name}Enable")))
    else {
        return Some(Route::Direct);
    };
    let is_exception = |exception: &&str| is_exception(exception, address);
    let is_simple = is_on("ExcludeSimpleHostnames") && self::is_exception("<local>", address);
    if is_simple || exceptions.iter().any(is_exception) {
        return Some(Route::Direct);
    }
    let server = get(&format!("{name}Proxy")).map(|host| {
        let host = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]")
        } else {
            host.to_owned()
        };
        match get(&format!("{name}Port")) {
            Some(port) => format!("{host}:{port}"),
            None => host,
        }
    });
    Some(Route::through(
        server.and_then(|server| Server::parse(&server, kind)),
    ))
}

#[cfg(test)]
#[path = "proxies/tests.rs"]
mod tests;
