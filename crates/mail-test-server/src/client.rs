use std::io;

use tokio::net::{TcpStream, ToSocketAddrs};

use crate::{tls, wire::Wire};

/// A client that sends what it is told to and returns what the server answers.
pub struct RawClient {
    wire: Wire,
    commands: usize,
}

impl RawClient {
    /// Connects with TLS from the first byte and reads the greeting.
    ///
    /// `authority` is the PEM certificate to trust.
    pub async fn connect_tls(
        address: impl ToSocketAddrs,
        authority: &str,
    ) -> io::Result<(Self, String)> {
        let stream = TcpStream::connect(address).await?;
        Self::greeted(tls::connect(stream, authority).await?).await
    }

    /// Connects without TLS and reads the greeting.
    pub async fn connect_plain(address: impl ToSocketAddrs) -> io::Result<(Self, String)> {
        let stream = TcpStream::connect(address).await?;
        Self::greeted(Wire::new(stream)).await
    }

    async fn greeted(wire: Wire) -> io::Result<(Self, String)> {
        let mut client = Self { wire, commands: 0 };
        let greeting = client.read().await?;
        Ok((client, greeting))
    }

    /// Sends STARTTLS and continues with TLS.
    pub async fn start_tls(mut self, authority: &str) -> io::Result<Self> {
        self.expect_ok("STARTTLS").await;
        Ok(Self {
            wire: tls::connect(self.wire.into_inner(), authority).await?,
            commands: self.commands,
        })
    }

    /// Reads one line, with the literals in it.
    pub async fn read(&mut self) -> io::Result<String> {
        let line = self.wire.read(None).await?;
        Ok(String::from_utf8_lossy(&line).into_owned())
    }

    /// Sends a line as it is.
    pub async fn send(&mut self, line: &str) -> io::Result<()> {
        self.wire.write(format!("{line}\r\n").as_bytes()).await
    }

    /// Sends a command and returns the lines of the answer. The last one is the result, without
    /// the tag.
    pub async fn command(&mut self, command: &str) -> io::Result<Vec<String>> {
        self.commands += 1;
        let tag = format!("R{}", self.commands);
        self.send(&format!("{tag} {command}")).await?;
        let mut lines = Vec::new();
        loop {
            let line = self.read().await?;
            let result = line.strip_prefix(&tag).and_then(|l| l.strip_prefix(' '));
            if let Some(result) = result {
                lines.push(result.to_owned());
                return Ok(lines);
            }
            lines.push(line);
        }
    }

    /// Like [`Self::command`], but panics unless the command succeeds, and returns only the lines
    /// before the result.
    pub async fn expect_ok(&mut self, command: &str) -> Vec<String> {
        let mut lines = self.command(command).await.unwrap();
        let result = lines.pop().unwrap();
        assert!(result.starts_with("OK"), "{command}: {result}");
        lines
    }

    /// Adds a message to a mailbox. `flags` are separated by spaces. The server needs LITERAL+.
    pub async fn append(&mut self, mailbox: &str, flags: &str, message: &str) {
        let length = message.len();
        let command = format!("APPEND {mailbox} ({flags}) {{{length}+}}\r\n{message}");
        self.expect_ok(&command).await;
    }
}
