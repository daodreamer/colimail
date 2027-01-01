//! A web server that only takes requests with TLS, and answers as the test tells it to.

use std::{
    collections::VecDeque,
    io,
    net::SocketAddr,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Notify,
    task::AbortHandle,
};
use tokio_rustls::TlsAcceptor;

use crate::tls;

/// What happens to a request.
#[derive(Clone, Debug)]
pub enum WebAnswer {
    /// The status, and more headers with their line breaks.
    Status(u16, &'static str),
    /// Closes the connection without an answer.
    Drop,
    /// Answers with this status after [`FakeWeb::release`].
    Hold(u16),
}

/// Stops when it is dropped.
pub struct FakeWeb {
    address: SocketAddr,
    authority: String,
    shared: Arc<Shared>,
    task: AbortHandle,
}

struct Shared {
    tls: TlsAcceptor,
    state: Mutex<State>,
    received: Notify,
    released: Notify,
}

#[derive(Default)]
struct State {
    answers: VecDeque<WebAnswer>,
    requests: Vec<String>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl FakeWeb {
    /// Starts a server that has a certificate for these names.
    pub async fn start(names: &[&str]) -> Self {
        let (tls, authority) = tls::acceptor_for(names);
        let shared = Arc::new(Shared {
            tls,
            state: Mutex::default(),
            received: Notify::new(),
            released: Notify::new(),
        });
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(accept(listener, Arc::clone(&shared))).abort_handle();
        Self {
            address,
            authority,
            shared,
            task,
        }
    }

    pub fn port(&self) -> u16 {
        self.address.port()
    }

    /// The certificate to trust, as PEM.
    pub fn authority(&self) -> &str {
        &self.authority
    }

    /// Answers the next request like this. Without that, the answer is status 200.
    pub fn answer(&self, answer: WebAnswer) {
        self.shared.state().answers.push_back(answer);
    }

    /// Lets one request go on that is held.
    pub fn release(&self) {
        self.shared.released.notify_one();
    }

    /// Every request so far, with its headers and its content.
    pub fn requests(&self) -> Vec<String> {
        self.shared.state().requests.clone()
    }

    /// Waits until `count` requests have arrived.
    pub async fn received(&self, count: usize) {
        loop {
            let notified = self.shared.received.notified();
            if self.requests().len() >= count {
                return;
            }
            notified.await;
        }
    }
}

impl Drop for FakeWeb {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn accept(listener: TcpListener, shared: Arc<Shared>) {
    while let Ok((stream, _)) = listener.accept().await {
        let shared = Arc::clone(&shared);
        tokio::spawn(async move { serve(stream, &shared).await });
    }
}

/// Answers all requests of a connection, so that a client could send another one on it.
async fn serve(stream: TcpStream, shared: &Shared) -> io::Result<()> {
    let mut stream = shared.tls.accept(stream).await?;
    loop {
        let Some(request) = read(&mut stream).await? else {
            return Ok(());
        };
        let answer = {
            let mut state = shared.state();
            state.requests.push(request);
            state.answers.pop_front()
        };
        shared.received.notify_waiters();
        let (status, headers) = match answer.unwrap_or(WebAnswer::Status(200, "")) {
            WebAnswer::Status(status, headers) => (status, headers),
            WebAnswer::Drop => return Ok(()),
            WebAnswer::Hold(status) => {
                shared.released.notified().await;
                (status, "")
            }
        };
        let answer = format!("HTTP/1.1 {status} X\r\n{headers}content-length: 0\r\n\r\n");
        stream.write_all(answer.as_bytes()).await?;
        stream.flush().await?;
    }
}

/// Returns `None` at the end of the connection.
pub(crate) async fn read(stream: &mut (impl AsyncReadExt + Unpin)) -> io::Result<Option<String>> {
    let mut request = Vec::new();
    loop {
        if stream.read_buf(&mut request).await? == 0 {
            return Ok(None);
        }
        let text = String::from_utf8_lossy(&request);
        let Some((head, content)) = text.split_once("\r\n\r\n") else {
            continue;
        };
        let length = head.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            let is_length = name.eq_ignore_ascii_case("content-length");
            is_length.then(|| value.trim().parse::<usize>().ok())?
        });
        if content.len() >= length.unwrap_or(0) {
            return Ok(Some(text.into_owned()));
        }
    }
}
