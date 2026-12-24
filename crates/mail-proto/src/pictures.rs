//! Fetches the pictures of a message from other servers. The sender chose the addresses, so they
//! must not reach this computer or its network, and the servers learn as little as possible.

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use reqwest::{
    Client, ClientBuilder, Response, StatusCode,
    dns::{Addrs, Name, Resolve, Resolving},
    header,
    redirect::Policy,
};
use tokio::{net::TcpStream, sync::Semaphore};
use url::{Host, Url};

use crate::proxies::{NoProxies, Proxies, Route, Server, SystemProxies};

const TIMEOUT: Duration = Duration::from_secs(20);
/// For the way through a proxy, so that there is time for another one.
const CONNECTING: Duration = Duration::from_secs(8);
/// For finding out whether a proxy is there at all.
const PROBING: Duration = Duration::from_secs(3);
const MAX_BYTES: usize = 10 << 20;
const MAX_REDIRECTS: usize = 5;
const AT_ONCE: usize = 8;
/// Some servers refuse requests without one. This says nothing about the program or the computer.
const USER_AGENT: &str = "Mozilla/5.0";

#[derive(Debug, thiserror::Error)]
pub enum PictureError {
    #[error("the address is not on the public internet")]
    NotPublic,
    #[error("the picture could not be loaded")]
    Network,
    #[error("the server answered with status {0}")]
    Status(u16),
    #[error("the picture is too large")]
    TooLarge,
    #[error("the server redirected too often")]
    TooManyRedirects,
    /// Without a proxy, the picture would show the sender what the proxy hides.
    #[error("the proxy of the system is not known or not supported")]
    ProxyUnknown,
    #[error("the proxy of the system does not answer")]
    ProxyUnreachable,
}

/// Asks the resolver of the system.
struct SystemNames;

impl Resolve for SystemNames {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let found: Vec<SocketAddr> = found.collect();
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

/// Clones share the limit of requests at the same time.
#[derive(Clone)]
pub struct Pictures {
    slots: Arc<Semaphore>,
    allow_local: bool,
    /// Everything that looks up a name uses this.
    names: Arc<dyn Resolve>,
    proxies: Arc<Proxies>,
}

impl Pictures {
    pub fn new(system: Arc<dyn SystemProxies>) -> Self {
        Self {
            slots: Arc::new(Semaphore::new(AT_ONCE)),
            allow_local: false,
            names: Arc::new(SystemNames),
            proxies: Arc::new(Proxies::new(system)),
        }
    }

    /// Also loads from this computer. Only for tests.
    pub fn allowing_local() -> Self {
        Self {
            allow_local: true,
            ..Self::new(Arc::new(NoProxies))
        }
    }

    /// Returns what is at the address, whatever it is.
    pub async fn fetch(&self, url: Url) -> Result<Vec<u8>, PictureError> {
        let _slot = self.slots.acquire().await;
        tokio::time::timeout(TIMEOUT, self.follow(url))
            .await
            .map_err(|_| PictureError::Network)?
    }

    async fn follow(&self, mut url: Url) -> Result<Vec<u8>, PictureError> {
        for _ in 0..=MAX_REDIRECTS {
            let mut response = self.send(&url).await?;
            let status = response.status();
            if status.is_redirection() {
                let target = response.headers().get(header::LOCATION);
                let target = target.and_then(|target| target.to_str().ok());
                url = target
                    .and_then(|target| url.join(target).ok())
                    .filter(|url| matches!(url.scheme(), "http" | "https"))
                    .ok_or(PictureError::Network)?;
                continue;
            }
            if !status.is_success() {
                return Err(PictureError::Status(status.as_u16()));
            }
            let mut data = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| PictureError::Network)? {
                if data.len() + chunk.len() > MAX_BYTES {
                    return Err(PictureError::TooLarge);
                }
                data.extend_from_slice(&chunk);
            }
            return Ok(data);
        }
        Err(PictureError::TooManyRedirects)
    }

    /// Asks for one address, without following it. Cookies are not kept, and no `Referer` is sent.
    ///
    /// Whether there is a proxy is decided here and only once, so that the client cannot see that
    /// differently. A name must not be looked up for a proxy: the sender may be able to see who asks
    /// for it, and that is what the proxy hides.
    async fn send(&self, url: &Url) -> Result<Response, PictureError> {
        let host = url.host().ok_or(PictureError::NotPublic)?;
        if !self.allow_local {
            match host {
                Host::Ipv4(address) => check(IpAddr::V4(address))?,
                Host::Ipv6(address) => check(IpAddr::V6(address))?,
                Host::Domain(name) if !is_public_name(name) => return Err(PictureError::NotPublic),
                Host::Domain(_) => {}
            }
        }
        match self.proxies.route(url).await {
            Route::Direct => {
                let mut builder = self.builder();
                if let Host::Domain(name) = host {
                    // It connects to the addresses that were checked, and to no others that the
                    // name may stand for a moment later.
                    builder = builder.resolve_to_addrs(name, &self.addresses(name).await?);
                }
                let client = builder.build().map_err(|_| PictureError::Network)?;
                get(&client, url).await.map_err(|_| PictureError::Network)
            }
            Route::Through(servers) => self.send_through(&servers, url).await,
            Route::Unknown => Err(PictureError::ProxyUnknown),
        }
    }

    fn builder(&self) -> ClientBuilder {
        Client::builder()
            .redirect(Policy::none())
            .referer(false)
            .user_agent(USER_AGENT)
            .dns_resolver(Arc::clone(&self.names))
            // Only those from here.
            .no_proxy()
    }

    /// Tries one after the other. There is no other way if none of them works.
    async fn send_through(&self, servers: &[Server], url: &Url) -> Result<Response, PictureError> {
        let mut has_answered = false;
        for server in servers {
            for proxy in server.clients() {
                let builder = proxy.map(|proxy| self.builder().proxy(proxy));
                let client =
                    builder.and_then(|builder| builder.connect_timeout(CONNECTING).build());
                let client = client.map_err(|_| PictureError::ProxyUnknown)?;
                match get(&client, url).await {
                    Ok(response)
                        if response.status() == StatusCode::PROXY_AUTHENTICATION_REQUIRED =>
                    {
                        return Err(PictureError::ProxyUnreachable);
                    }
                    Ok(response) => return Ok(response),
                    Err(error) if !error.is_connect() => return Err(PictureError::Network),
                    // It may also be the server of the picture that is not there.
                    Err(_) => {}
                }
                if !self.is_there(server).await {
                    break;
                }
                has_answered = true;
            }
        }
        Err(if has_answered {
            PictureError::Network
        } else {
            PictureError::ProxyUnreachable
        })
    }

    async fn is_there(&self, server: &Server) -> bool {
        let connect = async {
            let host = server.host().trim_start_matches('[').trim_end_matches(']');
            let addresses: Vec<_> = match host.parse::<IpAddr>() {
                Ok(address) => vec![address],
                Err(_) => {
                    let found = self.names.resolve(host.parse().ok()?).await.ok()?;
                    found.map(|address| address.ip()).collect()
                }
            };
            for address in addresses {
                if TcpStream::connect((address, server.port())).await.is_ok() {
                    return Some(());
                }
            }
            None
        };
        matches!(tokio::time::timeout(PROBING, connect).await, Ok(Some(())))
    }

    async fn addresses(&self, name: &str) -> Result<Vec<SocketAddr>, PictureError> {
        let name = name.parse().map_err(|_| PictureError::Network)?;
        let found = self.names.resolve(name).await;
        let found: Vec<SocketAddr> = found.map_err(|_| PictureError::Network)?.collect();
        if found.is_empty() {
            return Err(PictureError::Network);
        }
        if !self.allow_local {
            for address in &found {
                check(address.ip())?;
            }
        }
        Ok(found)
    }
}

async fn get(client: &Client, url: &Url) -> reqwest::Result<Response> {
    let request = client.get(url.clone());
    request.header(header::ACCEPT, "image/*").send().await
}

fn check(address: IpAddr) -> Result<(), PictureError> {
    if is_public(address) {
        Ok(())
    } else {
        Err(PictureError::NotPublic)
    }
}

/// A proxy could resolve names that only mean something in the local network. Behind one, this and
/// the check of written addresses are all that can be done without looking up the name.
fn is_public_name(name: &str) -> bool {
    let name = name.trim_end_matches('.').to_ascii_lowercase();
    let local = [
        "localhost",
        "local",
        "internal",
        "lan",
        "home",
        "corp",
        "intranet",
        "arpa",
    ];
    name.rsplit_once('.')
        .is_some_and(|(_, last)| !local.contains(&last))
}

fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => is_public_v4(address),
        IpAddr::V6(address) => is_public_v6(address),
    }
}

/// 198.18.0.0/15 counts as public: nothing real is there, and some VPN programs answer all names
/// with such addresses.
fn is_public_v4(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    !(a == 0
        || address.is_private()
        || address.is_loopback()
        || address.is_link_local()
        || a == 100 && (64..128).contains(&b)
        || (a, b, c) == (192, 0, 0)
        // Multicast, reserved and broadcast
        || a >= 224)
}

fn is_public_v6(address: Ipv6Addr) -> bool {
    let segments = address.segments();
    let embedded = |high: u16, low: u16| {
        let [a, b] = high.to_be_bytes();
        let [c, d] = low.to_be_bytes();
        is_public_v4(Ipv4Addr::new(a, b, c, d))
    };
    match segments {
        // Old and new ways to write IPv4 addresses, and ::1
        [0, 0, 0, 0, 0, 0 | 0xffff, high, low]
        | [0x64, 0xff9b, 0, 0, 0, 0, high, low]
        | [0x2002, high, low, ..] => embedded(high, low),
        // Everything public is in 2000::/3.
        [first, ..] => first & 0xe000 == 0x2000,
    }
}

#[cfg(test)]
mod tests {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        sync::mpsc,
    };

    use std::sync::Mutex;

    use super::*;
    use crate::proxies::{Manual, Routing};

    /// Knows some names, and remembers what it was asked.
    #[derive(Default)]
    struct FakeNames {
        known: Vec<(&'static str, IpAddr)>,
        asked: Mutex<Vec<String>>,
    }

    impl Resolve for FakeNames {
        fn resolve(&self, name: Name) -> Resolving {
            self.asked.lock().unwrap().push(name.as_str().to_owned());
            let found: Vec<_> = self
                .known
                .iter()
                .filter(|(known, _)| *known == name.as_str())
                .map(|(_, address)| SocketAddr::new(*address, 0))
                .collect();
            Box::pin(async move { Ok(Box::new(found.into_iter()) as Addrs) })
        }
    }

    impl FakeNames {
        fn knowing(name: &'static str, address: &str) -> Arc<Self> {
            Arc::new(Self {
                known: vec![(name, address.parse().unwrap())],
                asked: Mutex::default(),
            })
        }

        fn asked(&self) -> Vec<String> {
            self.asked.lock().unwrap().clone()
        }
    }

    /// Proxies that a user could have entered.
    struct Entered(Manual);

    impl SystemProxies for Entered {
        fn route(&self, address: Url) -> Routing<'_> {
            Box::pin(async move { self.0.route(&address) })
        }
    }

    struct Fixed(Route);

    impl SystemProxies for Fixed {
        fn route(&self, _: Url) -> Routing<'_> {
            Box::pin(async { self.0.clone() })
        }
    }

    fn with(names: &Arc<FakeNames>, system: impl SystemProxies + 'static) -> Pictures {
        Pictures {
            names: Arc::clone(names) as Arc<dyn Resolve>,
            proxies: Arc::new(Proxies::without_variables(Arc::new(system))),
            ..Pictures::new(Arc::new(NoProxies))
        }
    }

    /// With proxies for `http` and `https`, and what goes around them.
    fn pictures(names: &Arc<FakeNames>, http: &str, https: &str, no: &str) -> Pictures {
        let entry = |scheme: &str, server: &str| match server {
            "" => String::new(),
            _ => format!("{scheme}={server};"),
        };
        let servers = entry("http", http) + &entry("https", https);
        let exceptions = no.to_owned();
        with(
            names,
            Entered(Manual {
                servers,
                exceptions,
            }),
        )
    }

    const PICTURE: &str = "HTTP/1.1 200 OK\r\ncontent-length: 3\r\n\r\nabc";

    #[tokio::test]
    async fn names_are_not_looked_up_for_a_proxy() {
        let (proxy, mut requests) = serve(PICTURE.to_owned()).await;
        let proxy = proxy.origin().ascii_serialization();
        let names = Arc::new(FakeNames::default());
        let through = pictures(&names, &proxy.replace("//", "//me:secret@"), &proxy, "");

        let url = "http://pixel.sender.example/a.png".parse().unwrap();
        assert_eq!(through.fetch(url).await.unwrap(), b"abc");
        let request = requests.recv().await.unwrap();
        assert!(
            request.starts_with("GET http://pixel.sender.example/a.png "),
            "{request}"
        );
        let request = request.to_ascii_lowercase();
        assert!(request.contains("proxy-authorization: basic bwu6c2vjcmv0"));

        // The proxy only sees the name here as well. It does not answer as one that knows TLS.
        let url = "https://pixel.sender.example/a.png".parse().unwrap();
        through.fetch(url).await.unwrap_err();
        let request = requests.recv().await.unwrap();
        assert!(
            request.starts_with("CONNECT pixel.sender.example:443 "),
            "{request}"
        );
        assert_eq!(names.asked(), [""; 0]);
    }

    #[tokio::test]
    async fn the_proxy_of_the_system_is_asked_for_every_redirect() {
        // The first server is behind the proxy, the second one is not.
        let (direct, mut direct_requests) = serve(PICTURE.to_owned()).await;
        let port = direct.port().unwrap();
        let answer = format!(
            "HTTP/1.1 302 Found\r\nlocation: http://near.example:{port}/b\r\ncontent-length: 0\r\n\r\n"
        );
        let (proxy, mut requests) = serve(answer).await;
        let proxy = proxy.origin().ascii_serialization();

        let names = FakeNames::knowing("near.example", "127.0.0.1");
        let url: Url = "http://far.example/a".parse().unwrap();
        // What goes around the proxy is protected as if there was none.
        let around = pictures(&names, &proxy, "", "near.example");
        let error = around.fetch(url.clone()).await.unwrap_err();
        assert!(matches!(error, PictureError::NotPublic), "{error}");
        assert!(direct_requests.try_recv().is_err());
        assert_eq!(names.asked(), ["near.example"]);

        let allowed = Pictures {
            allow_local: true,
            ..around
        };
        assert_eq!(allowed.fetch(url).await.unwrap(), b"abc");
        assert!(direct_requests.recv().await.is_some());
        assert!(requests.recv().await.unwrap().contains("far.example"));
        assert_eq!(names.asked(), ["near.example"; 2]);
    }

    #[tokio::test]
    async fn the_proxy_of_one_scheme_is_not_used_for_the_other() {
        let (proxy, mut requests) = serve(PICTURE.to_owned()).await;
        let proxy = proxy.origin().ascii_serialization();
        let names = FakeNames::knowing("cdn.example", "192.168.1.1");
        let only_https = pictures(&names, "", &proxy, "");
        let url = "http://cdn.example/a".parse().unwrap();
        let error = only_https.fetch(url).await.unwrap_err();
        assert!(matches!(error, PictureError::NotPublic), "{error}");
        assert_eq!(names.asked(), ["cdn.example"]);
        assert!(requests.try_recv().is_err());

        let url = "https://cdn.example/a".parse().unwrap();
        only_https.fetch(url).await.unwrap_err();
        assert!(requests.recv().await.unwrap().starts_with("CONNECT "));
        assert_eq!(names.asked().len(), 1);
    }

    #[tokio::test]
    async fn a_proxy_does_not_open_the_way_to_this_network() {
        let (proxy, mut requests) = serve(PICTURE.to_owned()).await;
        let proxy = proxy.origin().ascii_serialization();
        let names = Arc::new(FakeNames::default());
        let through = pictures(&names, &proxy, &proxy, "");
        for host in ["127.0.0.1", "10.0.0.1", "[::1]", "2130706433", "localhost"] {
            for scheme in ["http", "https"] {
                let url = format!("{scheme}://{host}/a").parse().unwrap();
                let error = through.fetch(url).await.unwrap_err();
                assert!(matches!(error, PictureError::NotPublic), "{host}: {error}");
            }
        }
        for host in ["router", "nas.local", "printer.lan."] {
            let url = format!("http://{host}/a").parse().unwrap();
            let error = through.fetch(url).await.unwrap_err();
            assert!(matches!(error, PictureError::NotPublic), "{host}: {error}");
        }
        // Also if the server of the sender says so.
        let (proxy, mut redirected) = serve(
            "HTTP/1.1 302 Found\r\nlocation: http://192.168.0.1/b\r\ncontent-length: 0\r\n\r\n"
                .to_owned(),
        )
        .await;
        let proxy = proxy.origin().ascii_serialization();
        let through = pictures(&names, &proxy, &proxy, "");
        let url = "http://far.example/a".parse().unwrap();
        let error = through.fetch(url).await.unwrap_err();
        assert!(matches!(error, PictureError::NotPublic), "{error}");
        redirected.recv().await.unwrap();
        assert!(redirected.try_recv().is_err());
        assert!(requests.try_recv().is_err());
        assert_eq!(names.asked(), [""; 0]);
    }

    /// Takes what the client of a SOCKS proxy sends, and answers as a proxy that then is the server
    /// of the picture itself. Returns the address and what it was asked.
    async fn serve_socks(versions: &'static [u8]) -> (String, mpsc::UnboundedReceiver<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (sender, asked) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut part = vec![0; 1024];
                let mut length = stream.read(&mut part).await.unwrap_or(0);
                if length == 0 || !versions.contains(&part[0]) {
                    continue;
                }
                let is_new = part[0] == 5;
                if is_new {
                    let needs_login = part[1..length].contains(&2);
                    let way = if needs_login { 2 } else { 0 };
                    let _ = stream.write_all(&[5, way]).await;
                    length = stream.read(&mut part).await.unwrap_or(0);
                    if needs_login {
                        let _ = sender.send(part[..length].to_vec());
                        let _ = stream.write_all(&[1, 0]).await;
                        length = stream.read(&mut part).await.unwrap_or(0);
                    }
                }
                let _ = sender.send(part[..length].to_vec());
                let granted: &[u8] = if is_new {
                    &[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]
                } else {
                    &[0, 0x5a, 0, 0, 0, 0, 0, 0]
                };
                let _ = stream.write_all(granted).await;
                let _ = stream.read(&mut part).await;
                let _ = stream.write_all(PICTURE.as_bytes()).await;
            }
        });
        (address, asked)
    }

    fn mentions(data: &[u8], text: &str) -> bool {
        data.windows(text.len()).any(|at| at == text.as_bytes())
    }

    #[tokio::test]
    async fn socks_proxies_look_up_the_names() {
        let names = Arc::new(FakeNames::default());
        let url: Url = "http://pixel.sender.example/a.png".parse().unwrap();
        // What the user has entered, and what the proxy knows.
        let cases: [(&str, &'static [u8]); 6] = [
            ("socks=ADDRESS", &[5]),
            ("socks=ADDRESS", &[4]),
            ("http=socks5://ADDRESS", &[5]),
            ("socks://ADDRESS", &[4, 5]),
            ("https=a.example:1;socks=ADDRESS", &[5]),
            ("socks=socks4://ADDRESS", &[4]),
        ];
        for (entry, versions) in cases {
            let (address, mut asked) = serve_socks(versions).await;
            let manual = Manual {
                servers: entry.replace("ADDRESS", &address),
                ..Manual::default()
            };
            let through = with(&names, Entered(manual));
            assert_eq!(through.fetch(url.clone()).await.unwrap(), b"abc", "{entry}");
            let asked = asked.recv().await.unwrap();
            assert!(mentions(&asked, "pixel.sender.example"), "{entry}");
            assert_eq!(names.asked(), [""; 0], "{entry}");
        }
    }

    #[tokio::test]
    async fn a_login_for_socks_is_used() {
        let (address, mut asked) = serve_socks(&[5]).await;
        let names = Arc::new(FakeNames::default());
        let route = Route::from_addresses([&*format!("socks5://me:a%26b%3D@{address}")]);
        let url = "http://pixel.sender.example/a.png".parse().unwrap();
        with(&names, Fixed(route)).fetch(url).await.unwrap();
        assert_eq!(asked.recv().await.unwrap(), b"\x01\x02me\x04a&b=");
    }

    /// An address where nobody listens.
    async fn nobody() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().to_string()
    }

    #[tokio::test]
    async fn without_its_proxy_a_picture_is_not_loaded() {
        // It would be reached if anything went around the proxy.
        let (server, mut requests) = serve(PICTURE.to_owned()).await;
        let names = FakeNames::knowing("pic.example", "127.0.0.1");
        let url: Url = format!("http://pic.example:{}/a", server.port().unwrap())
            .parse()
            .unwrap();
        let gone = nobody().await;
        let fetch = async |route: Route| {
            let pictures = Pictures {
                allow_local: true,
                ..with(&names, Fixed(route))
            };
            pictures.fetch(url.clone()).await
        };
        let error = fetch(Route::Unknown).await.unwrap_err();
        assert!(matches!(error, PictureError::ProxyUnknown), "{error}");
        for scheme in ["http", "socks5", "socks4", "socks"] {
            let route = Route::from_addresses([&*format!("{scheme}://{gone}"), "direct://"]);
            let error = fetch(route).await.unwrap_err();
            assert!(matches!(error, PictureError::ProxyUnreachable), "{error}");
        }
        assert_eq!(names.asked(), [""; 0]);
        assert!(requests.try_recv().is_err());

        // The next one is used if there is one.
        let (proxy, mut asked) = serve(PICTURE.to_owned()).await;
        let proxy = proxy.origin().ascii_serialization();
        let route = Route::from_addresses([&*format!("http://{gone}"), "direct://", &*proxy]);
        assert_eq!(fetch(route).await.unwrap(), b"abc");
        assert!(asked.recv().await.unwrap().contains("pic.example"));
        assert_eq!(names.asked(), [""; 0]);
        assert!(requests.try_recv().is_err());
    }

    #[tokio::test]
    async fn a_proxy_is_not_blamed_for_the_server_of_the_picture() {
        let refusal = "HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\n\r\n";
        let (proxy, _requests) = serve(refusal.to_owned()).await;
        let proxy = proxy.origin().ascii_serialization();
        let names = Arc::new(FakeNames::default());
        let through = pictures(&names, "", &proxy, "");
        let url = "https://gone.example/a".parse().unwrap();
        let error = through.fetch(url).await.unwrap_err();
        assert!(matches!(error, PictureError::Network), "{error}");
    }

    #[tokio::test]
    async fn only_checked_addresses_are_used_without_a_proxy() {
        let (server, mut requests) = serve(PICTURE.to_owned()).await;
        let port = server.port().unwrap();
        let url: Url = format!("http://cdn.example:{port}/a").parse().unwrap();
        for private in ["127.0.0.1", "10.0.0.1", "::1", "fe80::1"] {
            let names = FakeNames::knowing("cdn.example", private);
            let error = pictures(&names, "", "", "").fetch(url.clone()).await;
            assert!(matches!(error, Err(PictureError::NotPublic)), "{private}");
            assert_eq!(names.asked(), ["cdn.example"], "{private}");
        }
        // The client must not ask again itself: the answer could be another one then.
        let names = Arc::new(FakeNames::default());
        let error = pictures(&names, "", "", "").fetch(url).await;
        assert!(matches!(error, Err(PictureError::Network)));
        assert_eq!(names.asked(), ["cdn.example"]);
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn only_public_addresses_are_allowed() {
        for good in ["1.1.1.1", "172.32.0.1", "198.18.0.5", "2606:4700::1111"] {
            assert!(is_public(good.parse().unwrap()), "{good}");
        }
        for bad in [
            "0.0.0.0",
            "10.1.2.3",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "192.168.1.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:192.168.0.1",
            "64:ff9b::a00:1",
            "2002:7f00:1::",
            "fc00::1",
            "fe80::1",
            "ff02::1",
        ] {
            assert!(!is_public(bad.parse().unwrap()), "{bad}");
        }
        assert!(is_public_name("cdn.example.com"));
        for bad in [
            "localhost",
            "router",
            "printer.local.",
            "a.LAN",
            "x.localhost",
        ] {
            assert!(!is_public_name(bad), "{bad}");
        }
    }

    /// Answers every connection with the same text, and returns the address and the requests.
    async fn serve(answer: String) -> (Url, tokio::sync::mpsc::UnboundedReceiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/a.png", listener.local_addr().unwrap());
        let (sender, requests) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = vec![0; 4096];
                let length = stream.read(&mut request).await.unwrap_or(0);
                let _ = sender.send(String::from_utf8_lossy(&request[..length]).into_owned());
                let _ = stream.write_all(answer.as_bytes()).await;
            }
        });
        (url.parse().unwrap(), requests)
    }

    #[tokio::test]
    async fn pictures_are_fetched_without_saying_who_asks() {
        let answer = "HTTP/1.1 200 OK\r\nset-cookie: a=1\r\ncontent-length: 3\r\n\r\nabc";
        let (url, mut requests) = serve(answer.to_owned()).await;
        let pictures = Pictures::allowing_local();
        for _ in 0..2 {
            assert_eq!(pictures.fetch(url.clone()).await.unwrap(), b"abc");
            let request = requests.recv().await.unwrap().to_ascii_lowercase();
            assert!(request.contains("user-agent: mozilla/5.0\r\n"), "{request}");
            for private in ["cookie", "referer", "colimail", "accept-language"] {
                assert!(!request.contains(private), "{request}");
            }
        }
    }

    #[tokio::test]
    async fn this_computer_is_out_of_reach() {
        let (url, mut requests) = serve(String::new()).await;
        for host in ["127.0.0.1", "localhost", "[::1]", "2130706433", "0x7f.1"] {
            let url = url.as_str().replace("127.0.0.1", host).parse().unwrap();
            let error = Pictures::new(Arc::new(NoProxies))
                .fetch(url)
                .await
                .unwrap_err();
            assert!(matches!(error, PictureError::NotPublic), "{host}: {error}");
        }
        assert!(requests.try_recv().is_err());
    }

    #[tokio::test]
    async fn redirects_and_sizes_are_limited() {
        let (url, mut requests) =
            serve("HTTP/1.1 302 Found\r\nlocation: /b\r\ncontent-length: 0\r\n\r\n".to_owned())
                .await;
        let error = Pictures::allowing_local().fetch(url).await.unwrap_err();
        assert!(matches!(error, PictureError::TooManyRedirects));
        let mut count = 0;
        while requests.try_recv().is_ok() {
            count += 1;
        }
        assert_eq!(count, MAX_REDIRECTS + 1);

        let (url, _requests) =
            serve("HTTP/1.1 302 Found\r\nlocation: file:///etc/passwd\r\n\r\n".to_owned()).await;
        assert!(Pictures::allowing_local().fetch(url).await.is_err());

        let body = "x".repeat(MAX_BYTES + 1);
        let answer = format!(
            "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        let (url, _requests) = serve(answer).await;
        let error = Pictures::allowing_local().fetch(url).await.unwrap_err();
        assert!(matches!(error, PictureError::TooLarge));
    }
}
