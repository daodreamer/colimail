//! Scripts that decide which address goes through which proxy ("PAC"), and finding them in the
//! network ("WPAD"). The system runs them, in a process of its own that can do nothing else. Here is
//! what it takes to get the whole answer: Windows leaves out what it does not know itself, among it
//! every `SOCKS5`, without saying so.
//!
//! So the script is downloaded here, and the system gets it from this computer with a few lines at
//! the end that hide the answer in the name of a proxy. Nothing of the script gets to the log or the
//! disk: it describes the network that the user is in.

use std::{
    collections::HashMap,
    io,
    net::Ipv4Addr,
    sync::Arc,
    time::{Duration, Instant},
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Mutex,
    task::spawn_blocking,
    time::timeout,
};
use url::Url;

use super::{Kind, Manual, Route, Routing, Server, SystemProxies, Way};

/// How long something is believed that was found out. The computer may be in another network then.
const LIFETIME: Duration = Duration::from_mins(1);
/// The same for failures, after which the user may do something about it.
const FAILURE_LIFETIME: Duration = Duration::from_secs(10);
/// Looking for a script in the network. The system usually knows at once.
const DETECTION: Duration = Duration::from_secs(10);
const DOWNLOAD: Duration = Duration::from_secs(5);
/// Running it, which can include looking up names.
const RUN: Duration = Duration::from_secs(5);
/// For a program on this computer that connects and then says nothing.
const REQUEST: Duration = Duration::from_secs(1);
const MAX_BYTES: usize = 1 << 20;
const MAX_ANSWERS: usize = 1000;

/// What the user has chosen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub detects: bool,
    pub script: Option<String>,
    pub manual: Manual,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Detected {
    /// The network has no script, as most of them.
    Nothing,
    Script(String),
    Failed,
}

/// What only the system can do. All of it may block.
pub trait ScriptSystem: Send + Sync + 'static {
    fn settings(&self) -> Option<Settings>;
    fn detect(&self) -> Detected;
    /// Runs the script at `script` for an address, and returns the name of the first proxy in its
    /// answer, or `None` if that has failed. It has to end after about this time.
    fn run(&self, script: &str, address: &str, patience: Duration) -> Option<String>;
}

struct Known<T> {
    since: Instant,
    lifetime: Duration,
    value: T,
}

impl<T> Known<T> {
    fn new(value: T, is_success: bool) -> Self {
        Self {
            since: Instant::now(),
            lifetime: if is_success {
                LIFETIME
            } else {
                FAILURE_LIFETIME
            },
            value,
        }
    }

    fn get(&self) -> Option<&T> {
        (self.since.elapsed() < self.lifetime).then_some(&self.value)
    }
}

#[derive(Default)]
struct State {
    detected: Option<Known<Detected>>,
    /// The script that was found in the network and could be used. If it is gone later, that is a
    /// failure, and not a network without a script.
    detected_before: Option<String>,
    /// Where it is from, and the script or `None` if it could not be downloaded.
    script: Option<(String, Known<Option<Arc<str>>>)>,
    /// By address, for the script above.
    answers: HashMap<Url, Known<Route>>,
}

/// Asks for one address after the other, because the first answer is what takes time.
pub struct ScriptedProxies<S> {
    system: Arc<S>,
    state: Mutex<State>,
}

impl<S: ScriptSystem> ScriptedProxies<S> {
    pub fn new(system: S) -> Self {
        Self {
            system: Arc::new(system),
            state: Mutex::default(),
        }
    }

    async fn find(&self, address: Url) -> Route {
        let system = Arc::clone(&self.system);
        let settings = spawn_blocking(move || system.settings()).await;
        let Ok(Some(settings)) = settings else {
            return Route::Unknown;
        };
        if settings.detects {
            let mut state = self.state.lock().await;
            match self.detect(&mut state).await {
                Detected::Nothing => state.detected_before = None,
                Detected::Failed => return Route::Unknown,
                Detected::Script(source) => {
                    if let Some(script) = load(&mut state, &source).await {
                        let route = self.answer(&mut state, script, address).await;
                        state.detected_before = Some(source);
                        return route;
                    }
                    if state.detected_before.as_ref() == Some(&source) {
                        return Route::Unknown;
                    }
                    // Some networks answer for every name. The user has not chosen this script, and
                    // browsers go on without it as well.
                }
            }
        }
        if let Some(source) = settings.script {
            let mut state = self.state.lock().await;
            return match load(&mut state, &source).await {
                Some(script) => self.answer(&mut state, script, address).await,
                None => Route::Unknown,
            };
        }
        settings.manual.route(&address)
    }

    async fn detect(&self, state: &mut State) -> Detected {
        if let Some(detected) = state.detected.as_ref().and_then(Known::get) {
            return detected.clone();
        }
        let system = Arc::clone(&self.system);
        let detection = timeout(DETECTION, spawn_blocking(move || system.detect())).await;
        let detected = match detection {
            Ok(Ok(Detected::Failed)) if state.detected_before.is_none() => Detected::Nothing,
            Ok(Ok(detected)) => detected,
            // There may be one.
            _ => Detected::Failed,
        };
        let is_success = detected != Detected::Failed;
        state.detected = Some(Known::new(detected.clone(), is_success));
        detected
    }

    async fn answer(&self, state: &mut State, script: Arc<str>, address: Url) -> Route {
        if let Some(route) = state.answers.get(&address).and_then(Known::get) {
            return route.clone();
        }
        let answer = self.run(&script, &address).await;
        let route = answer.map_or(Route::Unknown, |answer| read_answer(&answer));
        if state.answers.len() >= MAX_ANSWERS {
            state.answers.clear();
        }
        let known = Known::new(route.clone(), route != Route::Unknown);
        state.answers.insert(address, known);
        route
    }

    /// Runs the script. It can be downloaded from this computer meanwhile, by who knows its address.
    async fn run(&self, script: &str, address: &Url) -> Option<String> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.ok()?;
        let mut random = [0; 16];
        let provider = rustls::crypto::aws_lc_rs::default_provider();
        provider.secure_random.fill(&mut random).ok()?;
        let path = format!("/{:032x}.pac", u128::from_be_bytes(random));
        let source = format!("http://{}{path}", listener.local_addr().ok()?);
        let system = Arc::clone(&self.system);
        let address = address.to_string();
        let run = spawn_blocking(move || system.run(&source, &address, RUN));
        let answer = tokio::select! {
            answer = timeout(RUN + REQUEST, run) => answer.ok()?.ok()??,
            () = serve(&listener, &path, script) => return None,
        };
        unwrap(&answer)
    }
}

impl<S: ScriptSystem> SystemProxies for ScriptedProxies<S> {
    fn route(&self, address: Url) -> Routing<'_> {
        Box::pin(self.find(address))
    }
}

async fn serve(listener: &TcpListener, path: &str, script: &str) {
    while let Ok((stream, _)) = listener.accept().await {
        let _ = timeout(REQUEST, respond(stream, path, script)).await;
    }
}

async fn respond(mut stream: TcpStream, path: &str, script: &str) -> io::Result<()> {
    let mut request = Vec::new();
    while !request.windows(4).any(|end| end == b"\r\n\r\n") {
        let mut part = [0; 1024];
        let length = stream.read(&mut part).await?;
        if length == 0 || request.len() > 16 * part.len() {
            return Ok(());
        }
        request.extend_from_slice(&part[..length]);
    }
    let is_ours = request.starts_with(format!("GET {path} ").as_bytes());
    let (status, body) = if is_ours {
        ("200 OK", script)
    } else {
        ("404 Not Found", "")
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/x-ns-proxy-autoconfig\r\n\
         Content-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.shutdown().await
}

/// Returns the script with what is added to it, or `None` if there is none.
async fn load(state: &mut State, source: &str) -> Option<Arc<str>> {
    if let Some((known, script)) = &state.script
        && known == source
        && let Some(script) = script.get()
    {
        return script.clone();
    }
    let script = timeout(DOWNLOAD, download(source)).await.ok().flatten();
    let script: Option<Arc<str>> = script.map(|script| wrap(&script).into());
    let old = state.script.as_ref();
    let is_same = old.is_some_and(|(known, old)| known == source && old.value == script);
    if !is_same {
        state.answers.clear();
    }
    let known = Known::new(script.clone(), script.is_some());
    state.script = Some((source.to_owned(), known));
    script
}

async fn download(source: &str) -> Option<String> {
    // No proxy can be known yet.
    let client = reqwest::Client::builder().no_proxy().build().ok()?;
    let request = client.get(source).send().await.ok()?;
    let mut response = request.error_for_status().ok()?;
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if data.len() + chunk.len() > MAX_BYTES {
            return None;
        }
        data.extend_from_slice(&chunk);
    }
    let script = String::from_utf8_lossy(&data);
    // Networks with a login page show that for every address.
    let is_script = script.contains("FindProxyForURL");
    is_script.then(|| script.trim_start_matches('\u{feff}').to_owned())
}

/// Lets the script answer `PROXY x<its answer as UTF-16 in hexadecimal digits>:1`.
fn wrap(script: &str) -> String {
    format!(
        "{script}\n;(function (all) {{
  var find = all.FindProxyForURL;
  all.FindProxyForURL = function (url, host) {{
    var answer = String(find(url, host)), digits = '', i;
    for (i = 0; i < answer.length; i++)
      digits += ('000' + answer.charCodeAt(i).toString(16)).slice(-4);
    return 'PROXY x' + digits + ':1';
  }};
}})(this);\n"
    )
}

fn unwrap(name: &str) -> Option<String> {
    let digits = name.strip_prefix(['x', 'X'])?;
    let units = digits.as_bytes().chunks(4).map(|unit| {
        let unit = std::str::from_utf8(unit)
            .ok()
            .filter(|unit| unit.len() == 4)?;
        u16::from_str_radix(unit, 16).ok()
    });
    String::from_utf16(&units.collect::<Option<Vec<_>>>()?).ok()
}

/// Reads an answer like `SOCKS5 a.example:1080; PROXY b.example:80; DIRECT`.
fn read_answer(answer: &str) -> Route {
    if answer.trim().is_empty() {
        // All browsers take that for `DIRECT`.
        return Route::Direct;
    }
    let ways = answer
        .split(';')
        .map(str::trim)
        .filter(|way| !way.is_empty());
    Route::choose(ways.map(|way| {
        let (kind, server) = way.split_once(char::is_whitespace).unwrap_or((way, ""));
        let kind = match kind.to_ascii_uppercase().as_str() {
            "DIRECT" => return Way::Direct,
            "PROXY" | "HTTP" => Kind::Http,
            "HTTPS" => Kind::Https,
            "SOCKS" => Kind::Socks,
            "SOCKS4" | "SOCKS4A" => Kind::Socks4,
            "SOCKS5" | "SOCKS5H" => Kind::Socks5,
            _ => return Way::Unknown,
        };
        Server::parse(server.trim(), kind).into()
    }))
}

#[cfg(test)]
#[path = "pac_tests.rs"]
mod tests;
