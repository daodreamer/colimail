use std::{
    io::{Read, Write},
    net::TcpStream as BlockingStream,
    sync::Mutex as BlockingMutex,
};

use super::*;

/// Runs no script, but downloads it as Windows does, and answers what is said in the script after
/// `return`.
struct FakeSystem {
    settings: Settings,
    detected: BlockingMutex<Detected>,
    /// What was asked for, for each run.
    runs: Arc<BlockingMutex<Vec<String>>>,
}

fn download_now(source: &str) -> Option<String> {
    let (address, path) = source.strip_prefix("http://")?.split_once('/')?;
    let mut stream = BlockingStream::connect(address).ok()?;
    write!(stream, "GET /{path} HTTP/1.1\r\nHost: x\r\n\r\n").ok()?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).ok()?;
    let (head, body) = answer.split_once("\r\n\r\n")?;
    head.starts_with("HTTP/1.1 200").then(|| body.to_owned())
}

impl ScriptSystem for FakeSystem {
    fn settings(&self) -> Option<Settings> {
        Some(self.settings.clone())
    }

    fn detect(&self) -> Detected {
        self.detected.lock().unwrap().clone()
    }

    fn run(&self, script: &str, address: &str, _: Duration) -> Option<String> {
        // Others on this computer cannot guess the path.
        let (origin, _) = script.rsplit_once('/')?;
        assert!(origin.starts_with("http://127.0.0.1:"));
        assert_eq!(download_now(&format!("{origin}/other.pac")), None);
        let text = download_now(script)?;
        assert!(text.contains("all.FindProxyForURL = "));
        self.runs.lock().unwrap().push(address.to_owned());
        let answer = text.split('\'').nth(1)?;
        let digits: String = answer
            .encode_utf16()
            .map(|unit| format!("{unit:04x}"))
            .collect();
        (answer != "fails").then(|| format!("x{digits}"))
    }
}

struct Setup {
    proxies: ScriptedProxies<FakeSystem>,
    runs: Arc<BlockingMutex<Vec<String>>>,
}

fn set_up(detected: Detected, script: Option<&str>, servers: &str) -> Setup {
    let runs = Arc::default();
    let proxies = ScriptedProxies::new(FakeSystem {
        settings: Settings {
            detects: detected != Detected::Failed || script.is_none(),
            script: script.map(str::to_owned),
            manual: Manual {
                servers: servers.to_owned(),
                exceptions: String::new(),
            },
        },
        detected: BlockingMutex::new(detected),
        runs: Arc::clone(&runs),
    });
    Setup { proxies, runs }
}

impl Setup {
    async fn route(&self, address: &str) -> String {
        let route = self.proxies.route(address.parse().unwrap()).await;
        match route {
            Route::Direct => "direct".to_owned(),
            Route::Unknown => "unknown".to_owned(),
            Route::Through(servers) => format!("{servers:?}"),
        }
    }
}

/// A server for a script in the network, which can be changed.
async fn publish(content: Arc<BlockingMutex<(&'static str, String)>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let _ = stream.read(&mut [0; 1024]).await;
            let (status, body) = content.lock().unwrap().clone();
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.write_all(body.as_bytes()).await;
        }
    });
    format!("http://{address}/proxy.pac")
}

fn script(answer: &str) -> String {
    format!("function FindProxyForURL(url, host) {{ return '{answer}'; }}")
}

async fn publish_answer(answer: &str) -> String {
    publish(Arc::new(BlockingMutex::new(("200 OK", script(answer))))).await
}

const PIC: &str = "https://pic.example/";

#[test]
fn answers_of_scripts_are_read() {
    let through = |servers: &str| Route::from_addresses(servers.split(' '));
    for (answer, expected) in [
        ("DIRECT", Route::Direct),
        ("  direct ; PROXY a:1", Route::Direct),
        ("", Route::Direct),
        ("PROXY a:1", through("http://a:1")),
        ("PROXY a:1; DIRECT", through("http://a:1")),
        ("SOCKS5 a:1; DIRECT", through("socks5://a:1")),
        (
            "SOCKS a; SOCKS4 b;HTTPS c;HTTP d;",
            through("socks://a:1080 socks4://b:1080 https://c:443 http://d:80"),
        ),
        ("QUIC a:1; PROXY b:2", through("http://b:2")),
        ("QUIC a:1; DIRECT", Route::Unknown),
        ("PROXY; DIRECT", Route::Unknown),
        ("null", Route::Unknown),
        ("undefined", Route::Unknown),
    ] {
        assert_eq!(read_answer(answer), expected, "{answer}");
    }
}

#[test]
fn only_hidden_answers_are_taken() {
    assert_eq!(unwrap("x00440049").unwrap(), "DI");
    assert_eq!(unwrap("X").unwrap(), "");
    for other in ["", "a.example", "x004", "x004g", "xd800", "x字字"] {
        assert_eq!(unwrap(other), None, "{other}");
    }
}

#[tokio::test]
async fn a_script_decides_for_every_server() {
    let source = publish_answer("SOCKS5 s.example:1080; DIRECT").await;
    let setup = set_up(Detected::Failed, Some(&source), "manual:1");
    for _ in 0..3 {
        assert_eq!(setup.route(PIC).await, "[Socks5 s.example:1080]");
    }
    setup.route("http://pic.example/").await;
    assert_eq!(*setup.runs.lock().unwrap(), [PIC, "http://pic.example/"]);
}

#[tokio::test]
async fn a_script_that_does_not_work_is_not_ignored() {
    let gone = Arc::new(BlockingMutex::new(("404 Not Found", script("DIRECT"))));
    let page = Arc::new(BlockingMutex::new(("200 OK", "<html>Login</html>".into())));
    let large = script(&"x".repeat(MAX_BYTES));
    let large = Arc::new(BlockingMutex::new(("200 OK", large)));
    let sources = [
        publish(gone).await,
        publish(page).await,
        publish(large).await,
        publish_answer("fails").await,
        "http://127.0.0.1:9/p.pac".to_owned(),
        "file:///C:/p.pac".to_owned(),
        "nonsense".to_owned(),
    ];
    for source in sources {
        let setup = set_up(Detected::Failed, Some(&source), "");
        assert_eq!(setup.route(PIC).await, "unknown", "{source}");
    }
}

#[tokio::test]
async fn a_network_without_a_script_does_not_matter() {
    let page = Arc::new(BlockingMutex::new(("200 OK", "<html>Login</html>".into())));
    for detected in [
        Detected::Nothing,
        Detected::Failed,
        Detected::Script(publish(page).await),
        Detected::Script("http://127.0.0.1:9/wpad.dat".to_owned()),
    ] {
        let setup = set_up(detected.clone(), None, "");
        assert_eq!(setup.route(PIC).await, "direct", "{detected:?}");
        let setup = set_up(detected.clone(), None, "manual:1");
        assert_eq!(setup.route(PIC).await, "[Http manual:1]", "{detected:?}");
    }
    // The script that the user has entered is next.
    let source = publish_answer("PROXY entered:1").await;
    let setup = set_up(Detected::Nothing, Some(&source), "");
    assert_eq!(setup.route(PIC).await, "[Http entered:1]");
}

#[tokio::test]
async fn a_script_of_the_network_that_is_gone_is_missed() {
    let content = Arc::new(BlockingMutex::new(("200 OK", script("PROXY a:1"))));
    let source = publish(Arc::clone(&content)).await;
    let setup = set_up(Detected::Script(source), None, "");
    assert_eq!(setup.route(PIC).await, "[Http a:1]");
    // As if the time was over for which this is believed.
    let forget = async || {
        let mut state = setup.proxies.state.lock().await;
        state.detected = None;
        state.script = None;
    };
    *content.lock().unwrap() = ("500 Oh", String::new());
    forget().await;
    assert_eq!(setup.route(PIC).await, "unknown");
    *setup.proxies.system.detected.lock().unwrap() = Detected::Failed;
    forget().await;
    assert_eq!(setup.route(PIC).await, "unknown");

    // Another script gives other answers.
    let content = Arc::new(BlockingMutex::new(("200 OK", script("PROXY b:1"))));
    let source = publish(content).await;
    *setup.proxies.system.detected.lock().unwrap() = Detected::Script(source);
    forget().await;
    assert_eq!(setup.route(PIC).await, "[Http b:1]");
    // The computer is somewhere else.
    *setup.proxies.system.detected.lock().unwrap() = Detected::Nothing;
    forget().await;
    assert_eq!(setup.route(PIC).await, "direct");
}
