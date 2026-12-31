//! Requests to addresses that the sender of a message has chosen. They must not reach this computer
//! or its network, and the servers learn as little as possible.

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use reqwest::{
    Client, ClientBuilder, RequestBuilder, Response, StatusCode,
    dns::{Addrs, Name, Resolve, Resolving},
    redirect::Policy,
};
use tokio::net::TcpStream;
use url::{Host, Url};

use crate::proxies::{Proxies, Route, Server, SystemProxies};

/// For everything that one request leads to.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(20);
/// For the way through a proxy, so that there is time for another one.
const CONNECTING: Duration = Duration::from_secs(8);
/// For finding out whether a proxy is there at all.
const PROBING: Duration = Duration::from_secs(3);
/// Some servers refuse requests without one. This says nothing about the program or the computer.
const USER_AGENT: &str = "Mozilla/5.0";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WebError {
    /// The address is not on the public internet.
    NotPublic,
    /// There was no connection, so the server has not received anything.
    Unreachable,
    /// The connection was lost. The server may have received the request.
    Lost,
    /// Without a proxy, the request would show the sender what the proxy hides.
    ProxyUnknown,
    ProxyUnreachable,
}

/// What to ask a server for.
pub(crate) trait Ask: Sync {
    /// What this kind of request needs besides what all of them have.
    fn client(&self, builder: ClientBuilder) -> ClientBuilder {
        builder
    }

    fn request(&self, client: &Client, url: Url) -> RequestBuilder;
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

/// Clones share what is known about the proxies.
#[derive(Clone)]
pub struct Web {
    /// Everything that looks up a name uses this.
    names: Arc<dyn Resolve>,
    proxies: Arc<Proxies>,
    #[cfg(any(test, feature = "test-servers"))]
    local: Option<Local>,
}

/// Lets requests reach servers on this computer. Only builds for tests have it.
#[cfg(any(test, feature = "test-servers"))]
#[derive(Clone, Default)]
struct Local {
    /// The only one to trust. `None` for those of the system.
    authority: Option<reqwest::Certificate>,
}

#[cfg(all(feature = "test-servers", not(debug_assertions)))]
compile_error!("the feature `test-servers` is only for tests, and not for a release");

impl Web {
    pub fn new(system: Arc<dyn SystemProxies>) -> Self {
        Self {
            names: Arc::new(SystemNames),
            proxies: Arc::new(Proxies::new(system)),
            #[cfg(any(test, feature = "test-servers"))]
            local: None,
        }
    }

    #[cfg(any(test, feature = "test-servers"))]
    fn allows_local(&self) -> bool {
        self.local.is_some()
    }

    #[cfg(not(any(test, feature = "test-servers")))]
    fn allows_local(&self) -> bool {
        false
    }

    /// Asks for one address, without following redirects, keeping cookies or sending a `Referer`.
    /// The proxy is decided here and only once, so that the client cannot see that differently.
    /// Names are not looked up for a proxy, because the sender may be able to see who asks.
    pub(crate) async fn send(&self, url: &Url, ask: &dyn Ask) -> Result<Response, WebError> {
        let host = url.host().ok_or(WebError::NotPublic)?;
        if !self.allows_local() {
            match host {
                Host::Ipv4(address) => check(IpAddr::V4(address))?,
                Host::Ipv6(address) => check(IpAddr::V6(address))?,
                Host::Domain(name) if !is_public_name(name) => return Err(WebError::NotPublic),
                Host::Domain(_) => {}
            }
        }
        match self.proxies.route(url).await {
            Route::Direct => {
                let mut builder = self.builder(ask);
                if let Host::Domain(name) = host {
                    // It only connects to the addresses that were checked, because the name may
                    // stand for others a moment later.
                    builder = builder.resolve_to_addrs(name, &self.addresses(name).await?);
                }
                let client = builder.build().map_err(|_| WebError::Unreachable)?;
                let answer = ask.request(&client, url.clone()).send().await;
                answer.map_err(|error| {
                    if error.is_connect() {
                        WebError::Unreachable
                    } else {
                        WebError::Lost
                    }
                })
            }
            Route::Through(servers) => self.send_through(&servers, url, ask).await,
            Route::Unknown => Err(WebError::ProxyUnknown),
        }
    }

    fn builder(&self, ask: &dyn Ask) -> ClientBuilder {
        let builder = Client::builder()
            .redirect(Policy::none())
            .referer(false)
            .user_agent(USER_AGENT)
            .dns_resolver(Arc::clone(&self.names))
            // Only those from here.
            .no_proxy();
        #[cfg(any(test, feature = "test-servers"))]
        let builder = match self
            .local
            .as_ref()
            .and_then(|local| local.authority.clone())
        {
            Some(authority) => builder.tls_certs_only([authority]),
            None => builder,
        };
        ask.client(builder)
    }

    /// Tries one after the other. There is no other way if none of them works.
    async fn send_through(
        &self,
        servers: &[Server],
        url: &Url,
        ask: &dyn Ask,
    ) -> Result<Response, WebError> {
        let mut has_answered = false;
        for server in servers {
            for proxy in server.clients() {
                let builder = proxy.map(|proxy| self.builder(ask).proxy(proxy));
                let client =
                    builder.and_then(|builder| builder.connect_timeout(CONNECTING).build());
                let client = client.map_err(|_| WebError::ProxyUnknown)?;
                match ask.request(&client, url.clone()).send().await {
                    Ok(response)
                        if response.status() == StatusCode::PROXY_AUTHENTICATION_REQUIRED =>
                    {
                        return Err(WebError::ProxyUnreachable);
                    }
                    Ok(response) => return Ok(response),
                    Err(error) if !error.is_connect() => return Err(WebError::Lost),
                    // It may also be the server behind it that is not there.
                    Err(_) => {}
                }
                if !self.is_there(server).await {
                    break;
                }
                has_answered = true;
            }
        }
        Err(if has_answered {
            WebError::Unreachable
        } else {
            WebError::ProxyUnreachable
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

    async fn addresses(&self, name: &str) -> Result<Vec<SocketAddr>, WebError> {
        let name = name.parse().map_err(|_| WebError::Unreachable)?;
        let found = self.names.resolve(name).await;
        let found: Vec<SocketAddr> = found.map_err(|_| WebError::Unreachable)?.collect();
        if found.is_empty() {
            return Err(WebError::Unreachable);
        }
        if !self.allows_local() {
            for address in &found {
                check(address.ip())?;
            }
        }
        Ok(found)
    }
}

fn check(address: IpAddr) -> Result<(), WebError> {
    if is_public(address) {
        Ok(())
    } else {
        Err(WebError::NotPublic)
    }
}

/// A proxy could resolve names of the local network. Behind one, this and the check of written
/// addresses are all that can be done without looking up the name.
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

#[cfg(any(test, feature = "test-servers"))]
pub mod testing {
    //! What stands for the internet in tests.

    use std::sync::Mutex;

    use super::{Addrs, Arc, IpAddr, Local, Name, Proxies, Resolve, Resolving, SocketAddr, Web};
    use crate::proxies::{NoProxies, SystemProxies};

    /// Knows some names, and remembers what it was asked.
    #[derive(Default)]
    pub struct FakeNames {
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
        pub fn knowing(name: &'static str, address: &str) -> Arc<Self> {
            Arc::new(Self {
                known: vec![(name, address.parse().unwrap())],
                asked: Mutex::default(),
            })
        }

        pub fn asked(&self) -> Vec<String> {
            self.asked.lock().unwrap().clone()
        }
    }

    impl Web {
        /// Looks up names there, and only uses the proxies of `system`.
        pub fn with(
            names: &Arc<impl Resolve + 'static>,
            system: impl SystemProxies + 'static,
        ) -> Self {
            Self {
                names: Arc::clone(names) as Arc<dyn Resolve>,
                proxies: Arc::new(Proxies::without_variables(Arc::new(system))),
                ..Self::new(Arc::new(NoProxies))
            }
        }

        /// Also reaches this computer.
        #[must_use]
        pub fn allowing_local(self) -> Self {
            Self {
                local: Some(Local::default()),
                ..self
            }
        }

        /// Also reaches this computer, and trusts only this certificate, as PEM.
        #[must_use]
        pub fn trusting(self, authority: &str) -> Self {
            let authority = reqwest::Certificate::from_pem(authority.as_bytes());
            Self {
                local: Some(Local {
                    authority: Some(authority.unwrap()),
                }),
                ..self
            }
        }
    }
}

#[cfg(test)]
mod tests {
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
}
