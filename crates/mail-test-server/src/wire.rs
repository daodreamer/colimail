//! Reading and writing IMAP lines, for either side of a connection.

use std::io;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

pub(crate) trait Io: AsyncRead + AsyncWrite + Send + Unpin {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}

pub(crate) struct Wire(BufReader<Box<dyn Io>>);

impl Wire {
    pub fn new(stream: impl Io + 'static) -> Self {
        Self(BufReader::new(Box::new(stream)))
    }

    /// Returns the stream, to start TLS on it.
    pub fn into_inner(self) -> Box<dyn Io> {
        self.0.into_inner()
    }

    pub async fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.write_all(bytes).await?;
        self.0.flush().await
    }

    /// Ends the connection properly. Dropping it instead looks like a lost connection.
    pub async fn close(&mut self) -> io::Result<()> {
        self.0.shutdown().await
    }

    /// Reads a line without its line break. In SMTP, there are no literals.
    pub async fn read_line(&mut self) -> io::Result<Vec<u8>> {
        let mut line = Vec::new();
        self.0.read_until(b'\n', &mut line).await?;
        if !line.ends_with(b"\r\n") {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        line.truncate(line.len() - 2);
        Ok(line)
    }

    /// Reads a line with the literals in it, without the final line break. Before each
    /// synchronizing literal, sends `continuation`.
    pub async fn read(&mut self, continuation: Option<&[u8]>) -> io::Result<Vec<u8>> {
        let mut line = Vec::new();
        loop {
            self.0.read_until(b'\n', &mut line).await?;
            if !line.ends_with(b"\r\n") {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            let Some((length, synchronizing)) = literal(&line[..line.len() - 2]) else {
                line.truncate(line.len() - 2);
                return Ok(line);
            };
            if let Some(continuation) = continuation.filter(|_| synchronizing) {
                self.write(continuation).await?;
            }
            let start = line.len();
            line.resize(start + length, 0);
            self.0.read_exact(&mut line[start..]).await?;
        }
    }
}

/// Returns the length of the literal that the line announces at its end, and whether the sender
/// waits for permission to send it.
fn literal(line: &[u8]) -> Option<(usize, bool)> {
    let line = line.strip_suffix(b"}")?;
    let start = line.iter().rposition(|&byte| byte == b'{')?;
    let digits = std::str::from_utf8(&line[start + 1..]).ok()?;
    match digits.strip_suffix('+') {
        Some(digits) => Some((digits.parse().ok()?, false)),
        None => Some((digits.parse().ok()?, true)),
    }
}
