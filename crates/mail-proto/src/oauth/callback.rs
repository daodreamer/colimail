//! The local web server that the browser is sent to after a login.

use std::time::Duration;

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinSet,
};
use url::Url;

use super::{OAuthError, error_code};

/// Codes can be a few kilobytes long.
const MAX_REQUEST_LEN: usize = 64 * 1024;
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(30);

type Outcome = Result<String, OAuthError>;

/// Waits for the callback that belongs to `state` and returns the code in it.
///
/// Other requests do not end the wait: browsers open spare connections and ask for icons, and any
/// web page can send requests to this port. For the same reason connections are served
/// concurrently.
pub(super) async fn receive_code(listener: TcpListener, state: &str) -> Outcome {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    connections.spawn(serve(stream, state.to_owned()));
                }
                // For example too many open files. Do not spin.
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            },
            Some(served) = connections.join_next() => {
                if let Ok(Some(outcome)) = served {
                    return outcome;
                }
            }
        }
    }
}

async fn serve(mut stream: TcpStream, state: String) -> Option<Outcome> {
    let request = tokio::time::timeout(CONNECTION_TIMEOUT, read_request(&mut stream));
    let outcome = parse(&request.await.ok()??, &state);
    let (status, text) = match &outcome {
        Some(Ok(_)) => ("200 OK", "Login received. Return to Colimail to continue."),
        Some(Err(_)) => (
            "200 OK",
            "The login was not authorized. Return to Colimail to try again.",
        ),
        None => ("404 Not Found", "Not found"),
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\n\
         Content-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
    // The login counts even if the browser is already gone.
    let write = async {
        stream.write_all(response.as_bytes()).await?;
        stream.shutdown().await
    };
    let _ = tokio::time::timeout(CONNECTION_TIMEOUT, write).await;
    outcome
}

/// Reads up to the end of the headers. Returns `None` if the request is incomplete or too long.
async fn read_request(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let mut request = Vec::new();
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        if request.len() > MAX_REQUEST_LEN || stream.read_buf(&mut request).await.ok()? == 0 {
            return None;
        }
    }
    Some(request)
}

/// Returns `None` if the request is not the callback for `state`.
fn parse(request: &[u8], state: &str) -> Option<Outcome> {
    let line = request.split(|&byte| byte == b'\r').next()?;
    let mut words = std::str::from_utf8(line).ok()?.split(' ');
    let ("GET", Some(target)) = (words.next()?, words.next()) else {
        return None;
    };
    let url = Url::parse("http://localhost").ok()?.join(target).ok()?;
    let parameter = |name: &str| {
        let mut pairs = url.query_pairs();
        pairs.find_map(|(key, value)| (key == name).then(|| value.into_owned()))
    };
    if url.path() != "/callback" || parameter("state")? != state {
        return None;
    }
    if let Some(error) = parameter("error") {
        return Some(Err(OAuthError::Denied(error_code(&error))));
    }
    parameter("code").map(Ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn request(port: u16, target: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let request = format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        response
    }

    #[tokio::test]
    async fn only_the_matching_callback_ends_the_wait() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let wait = tokio::spawn(async move { receive_code(listener, "right").await });

        // A spare connection that never sends anything must not block the others.
        let _idle = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        for target in [
            "/favicon.ico",
            "/callback",
            "/callback?code=stolen",
            "/callback?code=stolen&state=wrong",
            "/callback?error=access_denied&state=wrong",
            "/other?code=stolen&state=right",
            "/callback?state=right",
        ] {
            let response = request(port, target).await;
            assert!(response.starts_with("HTTP/1.1 404"), "{target}: {response}");
        }

        let response = request(port, "/callback?state=right&code=a%2Fb%2Bc").await;
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(!response.contains("a/b+c"));
        assert_eq!(wait.await.unwrap().unwrap(), "a/b+c");
    }

    #[test]
    fn refusal_is_reported_without_the_text_of_the_server() {
        let request =
            b"GET /callback?error=access_denied&error_description=secret&state=s HTTP/1.1\r\n\r\n";
        let error = parse(request, "s").unwrap().unwrap_err();
        assert!(matches!(&error, OAuthError::Denied(code) if code == "access_denied"));
        assert!(!format!("{error} {error:?}").contains("secret"));
    }

    #[test]
    fn malformed_requests_are_ignored() {
        for request in [
            &b""[..],
            b"\r\n\r\n",
            b"GET\r\n",
            b"\xff\xfe\r\n",
            b"POST /callback?code=a&state=s HTTP/1.1\r\n",
        ] {
            assert!(parse(request, "s").is_none());
        }
    }
}
