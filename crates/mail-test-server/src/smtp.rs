use std::{
    collections::HashMap,
    io,
    net::SocketAddr,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use tokio::{
    net::{TcpListener, TcpStream},
    sync::Notify,
    task::{AbortHandle, JoinSet},
    time::sleep,
};
use tokio_rustls::TlsAcceptor;

use crate::{tls, wire::Wire};

/// Where a [`Fault`] happens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmtpStep {
    /// Instead of the greeting.
    Greeting,
    Ehlo,
    Auth,
    Mail,
    Rcpt,
    Data,
    /// While the client is still sending the message.
    Body,
    /// After the end of the message.
    End,
}

/// What an [`FakeSmtp`] does instead of what it should.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Ends the connection.
    Drop,
    /// Never answers.
    Hang,
    /// Waits before it goes on as usual.
    Delay(Duration),
    /// Answers with this line. A message is not accepted then.
    Reply(String),
    /// Accepts the message, but its answer gets lost. Only for [`SmtpStep::End`].
    LoseAnswer,
    /// Accepts the message, and answers with this instead. Only for [`SmtpStep::End`].
    AcceptWith(String),
}

/// A message that the server has accepted, so that a real one would deliver it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Accepted {
    pub sender: String,
    pub recipients: Vec<String>,
    pub message: Vec<u8>,
}

/// An SMTP server on a free local port that stops when it is dropped. It accepts every login with
/// `AUTH PLAIN` or `XOAUTH2`, and every message, unless told otherwise.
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
    waiting: Notify,
    go_on: Notify,
}

struct State {
    /// What `EHLO` lists.
    extensions: Vec<String>,
    login_answer: String,
    commands: Vec<String>,
    faults: Vec<(SmtpStep, Fault, usize)>,
    /// Recipients with the answer to them.
    rejected: HashMap<String, String>,
    accepted: Vec<Accepted>,
    /// How many messages are on their way.
    receiving: usize,
}

impl State {
    fn fault(&mut self, step: SmtpStep) -> Option<Fault> {
        let index = self.faults.iter().position(|(at, ..)| *at == step)?;
        let (_, fault, times) = &mut self.faults[index];
        let fault = fault.clone();
        *times -= 1;
        if *times == 0 {
            self.faults.remove(index);
        }
        Some(fault)
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    async fn wait(&self, delay: Duration) {
        let delay = sleep(delay);
        let go_on = self.go_on.notified();
        self.waiting.notify_one();
        tokio::select! {
            () = delay => {}
            () = go_on => {}
        }
    }

    async fn hang<T>(&self) -> T {
        self.waiting.notify_one();
        std::future::pending().await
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
                extensions: vec!["STARTTLS".to_owned(), "AUTH PLAIN XOAUTH2".to_owned()],
                login_answer: "235 2.7.0 welcome".to_owned(),
                commands: Vec::new(),
                faults: Vec::new(),
                rejected: HashMap::new(),
                accepted: Vec::new(),
                receiving: 0,
            }),
            waiting: Notify::new(),
            go_on: Notify::new(),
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

    /// Lets a step go wrong the next `times`. Faults for the same step happen one after the other.
    pub fn fail(&self, step: SmtpStep, fault: Fault, times: usize) {
        if times > 0 {
            self.shared.state().faults.push((step, fault, times));
        }
    }

    /// Forgets the faults that have not happened yet.
    pub fn recover(&self) {
        self.shared.state().faults.clear();
    }

    /// Returns once the server has come to a [`Fault::Hang`] or [`Fault::Delay`]. Each of them counts
    /// for one call. For [`give_up`](crate::give_up) and [`pass_time`](crate::pass_time).
    pub async fn is_waiting(&self) {
        self.shared.waiting.notified().await;
    }

    /// Ends the next [`Fault::Delay`], or the one that is going on.
    pub fn go_on(&self) {
        self.shared.go_on.notify_one();
    }

    /// Answers this recipient with `answer` from now on, for example `550 5.1.1 nobody`.
    pub fn reject(&self, recipient: &str, answer: &str) {
        let mut state = self.shared.state();
        state
            .rejected
            .insert(recipient.to_owned(), answer.to_owned());
    }

    /// Accepts everybody again.
    pub fn accept_all(&self) {
        self.shared.state().rejected.clear();
    }

    /// Every message that was accepted, in this order.
    pub fn accepted(&self) -> Vec<Accepted> {
        self.shared.state().accepted.clone()
    }

    /// Whether a message can still be accepted without the client doing anything more. It may be gone
    /// already, after it has sent everything.
    pub fn is_receiving(&self) -> bool {
        self.shared.state().receiving > 0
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
    if let Some(answer) = step(shared, SmtpStep::Greeting, "220 ready").await? {
        wire.write(format!("{answer}\r\n").as_bytes()).await?;
    }
    let mut envelope = None::<Accepted>;
    loop {
        let line = wire.read_line().await?;
        let command = String::from_utf8_lossy(&line).into_owned();
        shared.state().commands.push(command.clone());
        let (name, rest) = command.split_once(' ').unwrap_or((&command, ""));
        let answer = match name {
            "EHLO" => {
                let extensions = shared.state().extensions.clone();
                let extensions = extensions.iter();
                let lines: String = extensions.map(|name| format!("250-{name}\r\n")).collect();
                step(shared, SmtpStep::Ehlo, &format!("{lines}250 HELP")).await?
            }
            "STARTTLS" => Some("220 go ahead".to_owned()),
            "AUTH" => {
                let answer = shared.state().login_answer.clone();
                step(shared, SmtpStep::Auth, &answer).await?
            }
            // The client has read the reason in a challenge.
            "" => Some("535 5.7.8 refused".to_owned()),
            "MAIL" => {
                let answer = step(shared, SmtpStep::Mail, "250 ok").await?;
                if answer.as_deref() == Some("250 ok") {
                    envelope = Some(Accepted {
                        sender: address(rest),
                        recipients: Vec::new(),
                        message: Vec::new(),
                    });
                }
                answer
            }
            "RCPT" => {
                let recipient = address(rest);
                let rejected = shared.state().rejected.get(&recipient).cloned();
                match (&mut envelope, rejected) {
                    (_, Some(answer)) => Some(answer),
                    (None, None) => Some("503 no sender".to_owned()),
                    (Some(envelope), None) => {
                        let answer = step(shared, SmtpStep::Rcpt, "250 ok").await?;
                        if answer.as_deref() == Some("250 ok") {
                            envelope.recipients.push(recipient);
                        }
                        answer
                    }
                }
            }
            "DATA" => match envelope.take().filter(|e| !e.recipients.is_empty()) {
                None => Some("503 no recipients".to_owned()),
                Some(envelope) => {
                    let answer = step(shared, SmtpStep::Data, "354 go ahead").await?;
                    if answer.as_deref() == Some("354 go ahead") {
                        shared.state().receiving += 1;
                        let answer = match wire.write(b"354 go ahead\r\n").await {
                            Ok(()) => receive(&mut wire, shared, envelope).await,
                            Err(error) => Err(error),
                        };
                        shared.state().receiving -= 1;
                        answer?
                    } else {
                        answer
                    }
                }
            },
            "RSET" => {
                envelope = None;
                Some("250 ok".to_owned())
            }
            "NOOP" => Some("250 done".to_owned()),
            "QUIT" => Some("221 bye".to_owned()),
            _ => Some("502 not implemented".to_owned()),
        };
        let Some(answer) = answer else {
            continue;
        };
        wire.write(format!("{answer}\r\n").as_bytes()).await?;
        match name {
            "STARTTLS" => wire = Wire::new(shared.tls.accept(wire.into_inner()).await?),
            "QUIT" => return wire.close().await,
            _ => {}
        }
    }
}

fn lost() -> io::Error {
    io::ErrorKind::ConnectionAborted.into()
}

/// Returns what to answer at a step. An error ends the connection.
async fn step(shared: &Shared, step: SmtpStep, answer: &str) -> io::Result<Option<String>> {
    let fault = shared.state().fault(step);
    Ok(Some(match fault {
        None => answer.to_owned(),
        Some(Fault::Drop | Fault::LoseAnswer) => return Err(lost()),
        Some(Fault::Hang) => shared.hang().await,
        Some(Fault::Delay(delay)) => {
            shared.wait(delay).await;
            answer.to_owned()
        }
        Some(Fault::Reply(reply) | Fault::AcceptWith(reply)) => reply,
    }))
}

/// Takes a message and returns the answer to it.
async fn receive(
    wire: &mut Wire,
    shared: &Shared,
    envelope: Accepted,
) -> io::Result<Option<String>> {
    let fault = shared.state().fault(SmtpStep::Body);
    match fault {
        None => {}
        Some(Fault::Delay(delay)) => shared.wait(delay).await,
        Some(Fault::Hang) => {
            wire.read_line().await?;
            return shared.hang().await;
        }
        Some(Fault::Reply(reply)) => {
            // Early, while the client does not look for it.
            wire.write(format!("{reply}\r\n").as_bytes()).await?;
            while wire.read_line().await? != b"." {}
            return Ok(None);
        }
        Some(Fault::Drop | Fault::LoseAnswer | Fault::AcceptWith(_)) => {
            wire.read_line().await?;
            return Err(lost());
        }
    }
    let mut message = Vec::new();
    loop {
        let line = wire.read_line().await?;
        if line == b"." {
            break;
        }
        message.extend_from_slice(line.strip_prefix(b".").unwrap_or(&line));
        message.extend_from_slice(b"\r\n");
    }
    let accept = || {
        shared.state().accepted.push(Accepted {
            message,
            ..envelope
        });
    };
    let fault = shared.state().fault(SmtpStep::End);
    Ok(Some(match fault {
        None => {
            accept();
            "250 2.0.0 queued".to_owned()
        }
        Some(Fault::Drop) => return Err(lost()),
        Some(Fault::Hang) => shared.hang().await,
        Some(Fault::Delay(delay)) => {
            accept();
            shared.wait(delay).await;
            "250 2.0.0 queued".to_owned()
        }
        Some(Fault::Reply(reply)) => reply,
        Some(Fault::LoseAnswer) => {
            accept();
            return Err(lost());
        }
        Some(Fault::AcceptWith(reply)) => {
            accept();
            reply
        }
    }))
}

/// The address in `FROM:<a@example.com>` or `TO:<a@example.com>`.
fn address(argument: &str) -> String {
    let start = argument.find('<').map_or(0, |start| start + 1);
    let end = argument.find('>').unwrap_or(argument.len());
    argument[start..end].to_owned()
}
