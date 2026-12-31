//! Fetches the remote pictures of a message. The sender chose the addresses, so they must not reach
//! this computer or its network, and the servers learn as little as possible.

use std::sync::Arc;

use reqwest::{Client, RequestBuilder, header};
use tokio::sync::Semaphore;
use url::Url;

use crate::web::{Ask, TIMEOUT, Web, WebError};

const MAX_BYTES: usize = 10 << 20;
const MAX_REDIRECTS: usize = 5;
const AT_ONCE: usize = 8;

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

impl From<WebError> for PictureError {
    fn from(error: WebError) -> Self {
        match error {
            WebError::NotPublic => Self::NotPublic,
            WebError::Unreachable | WebError::Lost => Self::Network,
            WebError::ProxyUnknown => Self::ProxyUnknown,
            WebError::ProxyUnreachable => Self::ProxyUnreachable,
        }
    }
}

struct Picture;

impl Ask for Picture {
    fn request(&self, client: &Client, url: Url) -> RequestBuilder {
        client.get(url).header(header::ACCEPT, "image/*")
    }
}

/// Clones share the limit of requests at the same time.
#[derive(Clone)]
pub struct Pictures {
    slots: Arc<Semaphore>,
    web: Web,
}

impl Pictures {
    pub fn new(web: Web) -> Self {
        Self {
            slots: Arc::new(Semaphore::new(AT_ONCE)),
            web,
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
            let mut response = self.web.send(&url, &Picture).await?;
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
}

#[cfg(test)]
mod tests {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        sync::mpsc,
    };

    use super::*;
    use crate::{
        proxies::{Manual, NoProxies, Route, Routing, SystemProxies},
        web::testing::FakeNames,
    };

    fn allowing_local() -> Pictures {
        Pictures::new(Web::new(Arc::new(NoProxies)).allowing_local())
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
        Pictures::new(Web::with(names, system))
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

        let allowed = Pictures::new(around.web.allowing_local());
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

    /// Takes what the client of a SOCKS proxy sends, and answers as a proxy that is also the server
    /// of the picture. Returns the address and the request.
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
            let pictures = Pictures::new(with(&names, Fixed(route)).web.allowing_local());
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
        let pictures = allowing_local();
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
            let error = Pictures::new(Web::new(Arc::new(NoProxies)))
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
        let error = allowing_local().fetch(url).await.unwrap_err();
        assert!(matches!(error, PictureError::TooManyRedirects));
        let mut count = 0;
        while requests.try_recv().is_ok() {
            count += 1;
        }
        assert_eq!(count, MAX_REDIRECTS + 1);

        let (url, _requests) =
            serve("HTTP/1.1 302 Found\r\nlocation: file:///etc/passwd\r\n\r\n".to_owned()).await;
        assert!(allowing_local().fetch(url).await.is_err());

        let body = "x".repeat(MAX_BYTES + 1);
        let answer = format!(
            "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        let (url, _requests) = serve(answer).await;
        let error = allowing_local().fetch(url).await.unwrap_err();
        assert!(matches!(error, PictureError::TooLarge));
    }
}
