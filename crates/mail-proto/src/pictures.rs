//! Fetches the pictures of a message from other servers. The sender chose the addresses, so they
//! must not reach this computer or its network, and the servers learn as little as possible.

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use reqwest::{Client, header, redirect::Policy};
use tokio::sync::Semaphore;
use url::{Host, Url};

const TIMEOUT: Duration = Duration::from_secs(20);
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
}

/// Clones share the limit of requests at the same time.
#[derive(Clone)]
pub struct Pictures {
    slots: Arc<Semaphore>,
    allow_local: bool,
}

impl Default for Pictures {
    fn default() -> Self {
        Self {
            slots: Arc::new(Semaphore::new(AT_ONCE)),
            allow_local: false,
        }
    }
}

impl Pictures {
    /// Also loads from this computer. Only for tests.
    pub fn allowing_local() -> Self {
        Self {
            allow_local: true,
            ..Self::default()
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
            let client = self.client(&url).await?;
            let request = client.get(url.clone()).header(header::ACCEPT, "image/*");
            let mut response = request.send().await.map_err(|_| PictureError::Network)?;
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

    /// A client that connects to the addresses that were checked, and to no others that the name
    /// may stand for a moment later. Cookies are not kept, and no `Referer` is sent.
    async fn client(&self, url: &Url) -> Result<Client, PictureError> {
        let mut builder = Client::builder()
            .redirect(Policy::none())
            .referer(false)
            .user_agent(USER_AGENT);
        if !self.allow_local {
            match url.host().ok_or(PictureError::NotPublic)? {
                Host::Ipv4(address) => check(IpAddr::V4(address))?,
                Host::Ipv6(address) => check(IpAddr::V6(address))?,
                Host::Domain(name) => {
                    if !is_public_name(name) {
                        return Err(PictureError::NotPublic);
                    }
                    // Behind a proxy, this can fail although the proxy knows the name.
                    if let Ok(found) = tokio::net::lookup_host((name, 0)).await {
                        let found: Vec<SocketAddr> = found.collect();
                        for address in &found {
                            check(address.ip())?;
                        }
                        builder = builder.resolve_to_addrs(name, &found);
                    }
                }
            }
        }
        builder.build().map_err(|_| PictureError::Network)
    }
}

fn check(address: IpAddr) -> Result<(), PictureError> {
    if is_public(address) {
        Ok(())
    } else {
        Err(PictureError::NotPublic)
    }
}

/// A proxy could resolve names that only mean something in the local network.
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
    };

    use super::*;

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
            let error = Pictures::default().fetch(url).await.unwrap_err();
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
