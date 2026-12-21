use std::{
    io,
    net::SocketAddr,
    sync::{Arc, Mutex, MutexGuard},
};

use tokio::{
    net::{TcpListener, TcpStream},
    task::{AbortHandle, JoinSet},
};
use tokio_rustls::TlsAcceptor;

use crate::{tls, wire::Wire};

/// An SMTP server on a free local port that stops when it is dropped. It accepts every login with
/// `AUTH PLAIN`, unless told otherwise, and no mail.
pub struct FakeSmtp {
    address: SocketAddr,
    authority: String,
    shared: Arc<Shared>,
    task: AbortHandle,
}

struct Shared {
    tls: TlsAcceptor,
    implicit_tls: bool,
    state: Mutex<State>,
}

struct State {
    /// What `EHLO` lists.
    extensions: Vec<String>,
    login_answer: String,
    commands: Vec<String>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }
}

impl FakeSmtp {
    /// Starts a server that uses TLS from the first byte.
    pub async fn start() -> Self {
        Self::new(true).await
    }

    /// Starts a server that uses TLS after the client sent `STARTTLS`.
    pub async fn start_plain() -> Self {
        Self::new(false).await
    }

    async fn new(implicit_tls: bool) -> Self {
        let (tls, authority) = tls::acceptor();
        let shared = Arc::new(Shared {
            tls,
            implicit_tls,
            state: Mutex::new(State {
                extensions: vec!["STARTTLS".to_owned(), "AUTH PLAIN".to_owned()],
                login_answer: "235 2.7.0 welcome".to_owned(),
                commands: Vec::new(),
            }),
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

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// The certificate to trust, as PEM. It is valid for `localhost` and `127.0.0.1`.
    pub fn authority(&self) -> &str {
        &self.authority
    }

    pub fn set_extensions(&self, extensions: &[&str]) {
        self.shared.state().extensions = extensions.iter().map(|&name| name.to_owned()).collect();
    }

    /// Answers logins with this from now on, for example `535 5.7.8 wrong password`.
    pub fn answer_logins(&self, answer: &str) {
        self.shared.state().login_answer = answer.to_owned();
    }

    /// Every command so far, from all connections.
    pub fn commands(&self) -> Vec<String> {
        self.shared.state().commands.clone()
    }
}

impl Drop for FakeSmtp {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn accept(listener: TcpListener, shared: Arc<Shared>) {
    // Dropping this set with the task ends all connections.
    let mut connections = JoinSet::new();
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        let shared = Arc::clone(&shared);
        // Errors only mean that the client is gone.
        connections.spawn(async move { serve(stream, &shared).await });
    }
}

async fn serve(stream: TcpStream, shared: &Shared) -> io::Result<()> {
    let mut wire = if shared.implicit_tls {
        Wire::new(shared.tls.accept(stream).await?)
    } else {
        Wire::new(stream)
    };
    wire.write(b"220 ready\r\n").await?;
    loop {
        let line = wire.read(None).await?;
        let command = String::from_utf8_lossy(&line).into_owned();
        let name = command.split(' ').next().unwrap_or_default();
        let answer = {
            let mut state = shared.state();
            state.commands.push(command.clone());
            match name {
                "EHLO" => {
                    let extensions = state.extensions.iter();
                    let lines: String = extensions.map(|name| format!("250-{name}\r\n")).collect();
                    format!("{lines}250 HELP")
                }
                "STARTTLS" => "220 go ahead".to_owned(),
                "AUTH" => state.login_answer.clone(),
                "NOOP" => "250 done".to_owned(),
                "QUIT" => "221 bye".to_owned(),
                _ => "502 not implemented".to_owned(),
            }
        };
        wire.write(format!("{answer}\r\n").as_bytes()).await?;
        match name {
            "STARTTLS" => wire = Wire::new(shared.tls.accept(wire.into_inner()).await?),
            "QUIT" => return wire.close().await,
            _ => {}
        }
    }
}
