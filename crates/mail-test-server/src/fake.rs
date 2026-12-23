use std::{
    future::pending,
    io,
    net::SocketAddr,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use tokio::{
    net::{TcpListener, TcpStream},
    sync::Notify,
    task::{AbortHandle, JoinSet},
};
use tokio_rustls::TlsAcceptor;

use crate::{tls, wire::Wire};

/// Use this instead of a command name to change what happens when a client connects.
pub const GREETING: &str = "<greeting>";

/// One thing that a [`FakeServer`] does in answer to a command.
#[derive(Clone, Debug)]
pub enum Step {
    /// Sends a line. The line break is added.
    Line(String),
    /// Sends bytes as they are, for example half a line.
    Raw(Vec<u8>),
    /// Ends the command: sends its tag and this text, for example `NO [OVERQUOTA] full`.
    Finish(String),
    /// Waits for a line from the client, such as the `DONE` after `IDLE`.
    Read,
    Wait(Duration),
    /// Waits until the test calls [`Notify::notify_one`].
    Until(Arc<Notify>),
    /// Keeps the connection open and never reads or sends anything again, as if the network had
    /// silently gone away.
    Stall,
    /// Closes the connection properly.
    Close,
    /// Drops the connection without closing TLS first, as when the network breaks.
    Disconnect,
}

impl Step {
    pub fn line(text: impl Into<String>) -> Self {
        Self::Line(text.into())
    }

    pub fn finish(text: impl Into<String>) -> Self {
        Self::Finish(text.into())
    }

    /// What a server does when it ends a session by itself.
    pub fn bye(text: &str) -> [Self; 2] {
        [Self::Line(format!("* BYE {text}")), Self::Close]
    }
}

/// An IMAP server on a free local port that stops when it is dropped.
///
/// Without further instructions it accepts every login, has one empty mailbox, and answers `BAD`
/// to commands that need more than that.
pub struct FakeServer {
    address: SocketAddr,
    authority: String,
    shared: Arc<Shared>,
    task: AbortHandle,
}

struct Shared {
    tls: TlsAcceptor,
    implicit_tls: bool,
    state: Mutex<State>,
    received: Notify,
    waiting: Notify,
}

struct State {
    capabilities: String,
    /// Used up one after the other, before `always`.
    once: Vec<Rule>,
    always: Vec<Rule>,
    commands: Vec<String>,
    connections: usize,
}

struct Rule {
    command: String,
    answer: Answer,
}

type Answer = Arc<dyn Fn(&str) -> Vec<Step> + Send + Sync>;

impl FakeServer {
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
                capabilities: "IMAP4rev1 IDLE MOVE SASL-IR STARTTLS UIDPLUS".to_owned(),
                once: Vec::new(),
                always: Vec::new(),
                commands: Vec::new(),
                connections: 0,
            }),
            received: Notify::new(),
            waiting: Notify::new(),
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

    pub fn set_capabilities(&self, capabilities: &str) {
        self.shared.state().capabilities = capabilities.to_owned();
    }

    /// Answers the next command that starts with `command` with `steps`. Several instructions for
    /// the same command are used in the order in which they were given.
    ///
    /// Commands are compared without their tag and without regard to case, by whole words:
    /// `UID FETCH` matches `A1 uid fetch 1:5 (FLAGS)`.
    pub fn once(&self, command: &str, steps: impl IntoIterator<Item = Step>) {
        let steps: Vec<_> = steps.into_iter().collect();
        self.once_with(command, move |_| steps.clone());
    }

    /// Like [`Self::once`], with steps that depend on the command.
    pub fn once_with(
        &self,
        command: &str,
        answer: impl Fn(&str) -> Vec<Step> + Send + Sync + 'static,
    ) {
        self.shared.state().once.push(Rule::new(command, answer));
    }

    /// Answers every command that starts with `command` with `steps`, replacing earlier
    /// instructions of this kind.
    pub fn always(&self, command: &str, steps: impl IntoIterator<Item = Step>) {
        let steps: Vec<_> = steps.into_iter().collect();
        self.always_with(command, move |_| steps.clone());
    }

    /// Like [`Self::always`], with steps that depend on the command.
    pub fn always_with(
        &self,
        command: &str,
        answer: impl Fn(&str) -> Vec<Step> + Send + Sync + 'static,
    ) {
        let rule = Rule::new(command, answer);
        let mut state = self.shared.state();
        state.always.retain(|old| old.command != rule.command);
        state.always.push(rule);
    }

    /// Every command so far, without tags, from all connections.
    pub fn commands(&self) -> Vec<String> {
        self.shared.state().commands.clone()
    }

    /// How many connections were accepted so far.
    pub fn connections(&self) -> usize {
        self.shared.state().connections
    }

    /// Waits until `count` commands that start with `command` have arrived.
    pub async fn received(&self, command: &str, count: usize) {
        loop {
            let notified = self.shared.received.notified();
            let matching = |received: &&String| matches(received, command);
            if self.commands().iter().filter(matching).count() >= count {
                return;
            }
            notified.await;
        }
    }

    /// Returns once an answer has come to a [`Step::Wait`] or [`Step::Stall`]. Each of them counts
    /// for one call. For [`give_up`](crate::give_up) and [`pass_time`](crate::pass_time).
    pub async fn is_waiting(&self) {
        self.shared.waiting.notified().await;
    }
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Rule {
    fn new(command: &str, answer: impl Fn(&str) -> Vec<Step> + Send + Sync + 'static) -> Self {
        Self {
            command: command.to_ascii_uppercase(),
            answer: Arc::new(answer),
        }
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Records a command and returns the answer to it.
    fn answer(&self, command: &str) -> Vec<Step> {
        let mut state = self.state();
        if command != GREETING {
            state.commands.push(command.to_owned());
            self.received.notify_waiters();
        }
        let once = state
            .once
            .iter()
            .position(|rule| matches(command, &rule.command));
        let answer = match once {
            Some(index) => Some(state.once.remove(index).answer),
            None => {
                let mut always = state.always.iter();
                let rule = always.find(|rule| matches(command, &rule.command));
                rule.map(|rule| Arc::clone(&rule.answer))
            }
        };
        match answer {
            Some(answer) => {
                // The answer may give the server new instructions.
                drop(state);
                answer(command)
            }
            None => default_answer(command, &state.capabilities),
        }
    }
}

/// Whether `command` starts with the words of `pattern`.
fn matches(command: &str, pattern: &str) -> bool {
    let (command, pattern) = (command.as_bytes(), pattern.as_bytes());
    command.len() >= pattern.len()
        && command[..pattern.len()].eq_ignore_ascii_case(pattern)
        && command.get(pattern.len()).is_none_or(|&byte| byte == b' ')
}

fn default_answer(command: &str, capabilities: &str) -> Vec<Step> {
    let mut words = command.split(' ');
    let name = words.next().unwrap_or_default().to_ascii_uppercase();
    let untagged: &[&str] = match name.as_str() {
        _ if command == GREETING => return vec![Step::line("* OK ready")],
        "CAPABILITY" => &[&format!("* CAPABILITY {capabilities}")],
        "AUTHENTICATE" if words.count() < 2 => {
            return vec![Step::line("+ "), Step::Read, Step::finish("OK done")];
        }
        "IDLE" => return vec![Step::line("+ idling"), Step::Read, Step::finish("OK done")],
        "LOGOUT" => {
            return vec![
                Step::line("* BYE see you"),
                Step::finish("OK done"),
                Step::Close,
            ];
        }
        "LIST" => &[r#"* LIST (\HasNoChildren) "/" INBOX"#],
        "SELECT" | "EXAMINE" => &[
            r"* FLAGS (\Answered \Flagged \Deleted \Seen \Draft)",
            "* 0 EXISTS",
            "* 0 RECENT",
            "* OK [UIDVALIDITY 1] valid",
            "* OK [UIDNEXT 1] next",
        ],
        "AUTHENTICATE" | "CLOSE" | "ENABLE" | "LOGIN" | "NOOP" | "STARTTLS" | "UNSELECT" => &[],
        _ => return vec![Step::finish("BAD the test has no answer for this command")],
    };
    let mut steps: Vec<_> = untagged.iter().map(|line| Step::line(*line)).collect();
    steps.push(Step::finish("OK done"));
    steps
}

tokio::task_local! {
    static CONNECTION: usize;
}

/// Which connection an answer is for, counted from 1. Only works in the functions given to
/// [`FakeServer::once_with`] and [`FakeServer::always_with`], for what servers remember for each
/// connection, such as the selected folder.
pub fn current_connection() -> usize {
    CONNECTION.get()
}

async fn accept(listener: TcpListener, shared: Arc<Shared>) {
    // Dropping this set with the task ends all connections.
    let mut connections = JoinSet::new();
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        let number = {
            let mut state = shared.state();
            state.connections += 1;
            state.connections
        };
        let shared = Arc::clone(&shared);
        // Errors only mean that the client is gone.
        let serve = async move { serve(stream, &shared).await };
        connections.spawn(CONNECTION.scope(number, serve));
    }
}

async fn serve(stream: TcpStream, shared: &Shared) -> io::Result<()> {
    // Answers consist of many small writes, each of which would otherwise wait for the last one.
    stream.set_nodelay(true)?;
    let mut wire = if shared.implicit_tls {
        Wire::new(shared.tls.accept(stream).await?)
    } else {
        Wire::new(stream)
    };
    if !run(&mut wire, shared, "*", shared.answer(GREETING)).await? {
        return Ok(());
    }
    loop {
        let line = wire.read(Some(b"+ go ahead\r\n")).await?;
        let line = String::from_utf8_lossy(&line).into_owned();
        let Some((tag, command)) = line.split_once(' ') else {
            wire.write(b"* BAD the command has no tag\r\n").await?;
            continue;
        };
        if !run(&mut wire, shared, tag, shared.answer(command)).await? {
            return Ok(());
        }
        if matches(command, "STARTTLS") {
            wire = Wire::new(shared.tls.accept(wire.into_inner()).await?);
        }
    }
}

/// Returns whether the connection goes on.
async fn run(wire: &mut Wire, shared: &Shared, tag: &str, steps: Vec<Step>) -> io::Result<bool> {
    for step in steps {
        match step {
            Step::Line(text) => wire.write(format!("{text}\r\n").as_bytes()).await?,
            Step::Raw(bytes) => wire.write(&bytes).await?,
            Step::Finish(text) => wire.write(format!("{tag} {text}\r\n").as_bytes()).await?,
            Step::Read => drop(wire.read(None).await?),
            Step::Wait(duration) => {
                let wait = tokio::time::sleep(duration);
                shared.waiting.notify_one();
                wait.await;
            }
            Step::Until(notify) => notify.notified().await,
            Step::Stall => {
                shared.waiting.notify_one();
                pending().await
            }
            Step::Close => {
                wire.close().await?;
                return Ok(false);
            }
            Step::Disconnect => return Ok(false),
        }
    }
    Ok(true)
}
