//! Leaves a mailing list with the request of RFC 8058. Only call this right after the user has asked
//! for it: whoever gets the request learns that somebody reads the messages.

use reqwest::{Client, ClientBuilder, RequestBuilder, header, retry};
use url::Url;

use crate::web::{Ask, TIMEOUT, Web, WebError};

/// The whole content of the request.
pub const ONE_CLICK: &str = "List-Unsubscribe=One-Click";

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum UnsubscribeError {
    /// It is not encrypted, contains a login, or leads into this network.
    #[error("the address must not be used")]
    Unsafe,
    #[error("the server cannot be reached")]
    Unreachable,
    /// Nobody knows whether it has received the request.
    #[error("the server did not answer")]
    Unanswered,
    #[error("the server answered with status {0}")]
    Refused(u16),
    /// Without a proxy, the request would show the sender what the proxy hides.
    #[error("the proxy of the system is not known or not supported")]
    ProxyUnknown,
    #[error("the proxy of the system does not answer")]
    ProxyUnreachable,
}

impl From<WebError> for UnsubscribeError {
    fn from(error: WebError) -> Self {
        match error {
            WebError::NotPublic => Self::Unsafe,
            WebError::Unreachable => Self::Unreachable,
            WebError::Lost => Self::Unanswered,
            WebError::ProxyUnknown => Self::ProxyUnknown,
            WebError::ProxyUnreachable => Self::ProxyUnreachable,
        }
    }
}

struct OneClick;

impl Ask for OneClick {
    fn client(&self, builder: ClientBuilder) -> ClientBuilder {
        builder.retry(retry::never())
    }

    fn request(&self, client: &Client, url: Url) -> RequestBuilder {
        client
            .post(url)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(ONE_CLICK)
    }
}

/// Sends the request once. Success means that the server has accepted it, and nothing more. A
/// redirect is a failure, because following it would ask somebody else.
pub async fn unsubscribe(web: &Web, url: &Url) -> Result<(), UnsubscribeError> {
    let has_login = !url.username().is_empty() || url.password().is_some();
    if url.scheme() != "https" || has_login {
        return Err(UnsubscribeError::Unsafe);
    }
    let response = tokio::time::timeout(TIMEOUT, web.send(url, &OneClick))
        .await
        .map_err(|_| UnsubscribeError::Unanswered)??;
    let status = response.status();
    if status.is_success() {
        Ok(())
    } else {
        Err(UnsubscribeError::Refused(status.as_u16()))
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::VecDeque,
        net::SocketAddr,
        sync::{Arc, Mutex},
    };

    use mail_test_server::{FakeWeb, WebAnswer, give_up};
    use reqwest::dns::{Addrs, Name, Resolve, Resolving};
    use tokio::net::TcpListener;

    use super::*;
    use crate::{
        proxies::{NoProxies, Route, Routing, SystemProxies},
        web::testing::FakeNames,
    };

    const HOST: &str = "list.example";

    async fn server() -> FakeWeb {
        FakeWeb::start(&[HOST, "list.example.", "other.example"]).await
    }

    fn address(server: &FakeWeb) -> Url {
        let port = server.port();
        let address = format!("https://{HOST}:{port}/leave?id=a%2Bb&x=1#part");
        address.parse().unwrap()
    }

    /// Reaches the server on this computer.
    fn web(server: &FakeWeb) -> Web {
        let names = FakeNames::knowing(HOST, "127.0.0.1");
        Web::with(&names, NoProxies).trusting(server.authority())
    }

    struct Fixed(Route);

    impl SystemProxies for Fixed {
        fn route(&self, _: Url) -> Routing<'_> {
            Box::pin(async { self.0.clone() })
        }
    }

    #[tokio::test]
    async fn the_request_says_nothing_but_what_it_must() {
        let server = server().await;
        server.answer(WebAnswer::Status(200, "set-cookie: a=1\r\n"));
        let (web, address) = (web(&server), address(&server));
        for _ in 0..2 {
            unsubscribe(&web, &address).await.unwrap();
        }
        let requests = server.requests();
        // The cookie is not sent back.
        assert_eq!(requests[0], requests[1]);
        let (head, content) = requests[0].split_once("\r\n\r\n").unwrap();
        assert_eq!(content, "List-Unsubscribe=One-Click");
        let mut lines = head.lines();
        assert_eq!(
            lines.next(),
            Some("POST /leave?id=a%2Bb&x=1 HTTP/1.1"),
            "{head}"
        );
        let mut headers: Vec<_> = lines.map(str::to_ascii_lowercase).collect();
        headers.sort();
        let host = format!("host: {HOST}:{}", server.port());
        let expected = [
            "accept: */*",
            "content-length: 26",
            "content-type: application/x-www-form-urlencoded",
            &host,
            "user-agent: mozilla/5.0",
        ];
        assert_eq!(headers, expected);
    }

    #[tokio::test]
    async fn only_success_counts_and_nothing_is_repeated() {
        let server = server().await;
        let (web, address) = (web(&server), address(&server));
        let mut count = 0;
        for status in [200, 202, 204] {
            server.answer(WebAnswer::Status(status, ""));
            unsubscribe(&web, &address).await.unwrap();
            count += 1;
        }
        for status in [400, 404, 407, 408, 425, 429, 500, 502, 503, 504] {
            server.answer(WebAnswer::Status(status, "retry-after: 0\r\n"));
            let error = unsubscribe(&web, &address).await.unwrap_err();
            assert_eq!(error, UnsubscribeError::Refused(status));
            count += 1;
        }
        server.answer(WebAnswer::Drop);
        let error = unsubscribe(&web, &address).await.unwrap_err();
        assert_eq!(error, UnsubscribeError::Unanswered);
        assert_eq!(server.requests().len(), count + 1);
    }

    #[tokio::test]
    async fn redirects_are_not_followed() {
        let server = server().await;
        let (web, address) = (web(&server), address(&server));
        for status in [301, 302, 303, 307, 308] {
            server.answer(WebAnswer::Status(status, "location: /elsewhere\r\n"));
            let error = unsubscribe(&web, &address).await.unwrap_err();
            assert_eq!(error, UnsubscribeError::Refused(status));
        }
        let requests = server.requests();
        assert_eq!(requests.len(), 5);
        assert!(requests.iter().all(|it| it.starts_with("POST /leave?")));
    }

    #[tokio::test]
    async fn a_server_that_does_not_answer_is_given_up() {
        let server = server().await;
        server.answer(WebAnswer::Hold(200));
        let (web, address) = (web(&server), address(&server));
        let result = give_up(server.received(1), unsubscribe(&web, &address)).await;
        assert_eq!(result, Err(UnsubscribeError::Unanswered));
        assert_eq!(server.requests().len(), 1);
    }

    #[tokio::test]
    async fn a_server_that_is_not_there_or_not_trusted_gets_nothing() {
        let server = server().await;
        // Its certificate is for other names, or from somebody else.
        let names = FakeNames::knowing("wrong.example", "127.0.0.1");
        let wrong = Web::with(&names, NoProxies).trusting(server.authority());
        let url = address(&server).as_str().replace(HOST, "wrong.example");
        let error = unsubscribe(&wrong, &url.parse().unwrap()).await;
        assert_eq!(error, Err(UnsubscribeError::Unreachable));
        let names = FakeNames::knowing(HOST, "127.0.0.1");
        let stranger = Web::with(&names, NoProxies).allowing_local();
        let error = unsubscribe(&stranger, &address(&server)).await;
        assert_eq!(error, Err(UnsubscribeError::Unreachable));
        assert!(server.requests().is_empty());

        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        let url = format!("https://{HOST}:{port}/").parse().unwrap();
        let error = unsubscribe(&web(&server), &url).await;
        assert_eq!(error, Err(UnsubscribeError::Unreachable));
    }

    /// Without the way that only tests have.
    #[tokio::test]
    async fn this_network_is_out_of_reach() {
        let server = server().await;
        let port = server.port();
        let names = Arc::new(FakeNames::default());
        let web = Web::with(&names, NoProxies);
        for host in [
            "127.0.0.1",
            "2130706433",
            "0x7f.1",
            "localhost",
            "router",
            "nas.local",
            "10.0.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "[::1]",
            "[::ffff:127.0.0.1]",
            "[::ffff:7f00:1]",
            "[::127.0.0.1]",
            "[64:ff9b::7f00:1]",
            "[fe80::1]",
            "[fd00::1]",
        ] {
            let url = format!("https://{host}:{port}/").parse().unwrap();
            let error = unsubscribe(&web, &url).await;
            assert_eq!(error, Err(UnsubscribeError::Unsafe), "{host}");
        }
        assert_eq!(names.asked(), [""; 0]);
        // A name can stand for the same addresses.
        for private in [
            "127.0.0.1",
            "10.0.0.1",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:192.168.0.1",
            "fe80::1",
            "fd00::1",
        ] {
            let names = FakeNames::knowing(HOST, private);
            let error = unsubscribe(&Web::with(&names, NoProxies), &address(&server)).await;
            assert_eq!(error, Err(UnsubscribeError::Unsafe), "{private}");
            assert_eq!(names.asked(), [HOST], "{private}");
        }
        assert!(server.requests().is_empty());
    }

    /// Gives another answer each time, as a sender can whose own server is asked.
    struct Changing(Mutex<VecDeque<Vec<&'static str>>>, Mutex<usize>);

    impl Resolve for Changing {
        fn resolve(&self, _: Name) -> Resolving {
            *self.1.lock().unwrap() += 1;
            let found = self.0.lock().unwrap().pop_front().unwrap_or_default();
            let found: Vec<_> = found
                .into_iter()
                .map(|address| SocketAddr::new(address.parse().unwrap(), 0))
                .collect();
            Box::pin(async move { Ok(Box::new(found.into_iter()) as Addrs) })
        }
    }

    #[tokio::test]
    async fn it_connects_to_the_addresses_that_were_checked() {
        let server = server().await;
        // The way in which a name is written makes no difference.
        for host in [HOST, "LIST.example", "list.example."] {
            // It would not work with the second answer.
            let answers = [vec!["127.0.0.1"], vec!["127.0.0.9"]];
            let names = Arc::new(Changing(Mutex::new(answers.into()), Mutex::default()));
            let web = Web::with(&names, NoProxies).trusting(server.authority());
            let url = format!("https://{host}:{}/", server.port());
            unsubscribe(&web, &url.parse().unwrap()).await.unwrap();
            assert_eq!(*names.1.lock().unwrap(), 1, "{host}");
        }
        assert_eq!(server.requests().len(), 3);

        // One bad address among several is enough, and there is no second question.
        let answers = [vec!["198.18.0.1", "127.0.0.1"], vec!["198.18.0.1"]];
        let names = Arc::new(Changing(Mutex::new(answers.into()), Mutex::default()));
        let error = unsubscribe(&Web::with(&names, NoProxies), &address(&server)).await;
        assert_eq!(error, Err(UnsubscribeError::Unsafe));
        assert_eq!(*names.1.lock().unwrap(), 1);
        assert_eq!(server.requests().len(), 3);
    }

    #[tokio::test]
    async fn addresses_without_encryption_or_with_a_login_are_refused() {
        let server = server().await;
        let web = web(&server);
        let port = server.port();
        for url in [
            format!("http://{HOST}:{port}/"),
            format!("https://me@{HOST}:{port}/"),
            format!("https://me:secret@{HOST}:{port}/"),
            format!("https://:secret@{HOST}:{port}/"),
            format!("ftp://{HOST}:{port}/"),
            "mailto:a@list.example".to_owned(),
        ] {
            let error = unsubscribe(&web, &url.parse().unwrap()).await;
            assert_eq!(error, Err(UnsubscribeError::Unsafe), "{url}");
        }
        assert!(server.requests().is_empty());
    }

    /// The same rules as for pictures: there is no way around the proxy, and nobody is asked for
    /// the name.
    #[tokio::test]
    async fn the_proxy_of_the_system_is_used() {
        let server = server().await;
        let names = FakeNames::knowing(HOST, "127.0.0.1");
        let through = |route| Web::with(&names, Fixed(route)).trusting(server.authority());
        let url = address(&server);
        let error = unsubscribe(&through(Route::Unknown), &url).await;
        assert_eq!(error, Err(UnsubscribeError::ProxyUnknown));

        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let place = format!("http://{}", proxy.local_addr().unwrap());
        let target = format!("127.0.0.1:{}", server.port());
        let asked = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional};
            let (mut client, _) = proxy.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                assert_ne!(client.read_buf(&mut request).await.unwrap(), 0);
            }
            client.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
            // From now on, nobody listens there.
            drop(proxy);
            let mut server = tokio::net::TcpStream::connect(target).await.unwrap();
            let _ = copy_bidirectional(&mut client, &mut server).await;
            String::from_utf8(request).unwrap()
        });
        let route = || Route::from_addresses([&*place]);
        unsubscribe(&through(route()), &url).await.unwrap();
        let asked = asked.await.unwrap();
        let expected = format!("CONNECT {HOST}:{} ", server.port());
        assert!(asked.starts_with(&expected), "{asked}");
        assert_eq!(server.requests().len(), 1);

        let error = unsubscribe(&through(route()), &url).await;
        assert_eq!(error, Err(UnsubscribeError::ProxyUnreachable));
        let private = "https://192.168.0.1/".parse().unwrap();
        let strict = Web::with(&names, Fixed(route()));
        let error = unsubscribe(&strict, &private).await;
        assert_eq!(error, Err(UnsubscribeError::Unsafe));
        assert_eq!(server.requests().len(), 1);
        assert_eq!(names.asked(), [""; 0]);
    }
}
