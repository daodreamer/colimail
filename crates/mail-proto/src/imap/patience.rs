use std::{
    fmt, io,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_io_timeout::TimeoutStream;

/// Switches the limit for silence off while no answer is due. Clones belong together.
#[derive(Clone, Default)]
pub(super) struct Patience(Arc<AtomicBool>);

impl Patience {
    pub(super) fn set_unlimited(&self, unlimited: bool) {
        self.0.store(unlimited, Ordering::Relaxed);
    }
}

/// A stream whose reads and writes fail after a silence. [`Patience`] can change that from outside,
/// where the stream is hidden below TLS.
pub(super) struct PatientStream<S> {
    /// Pinned because it must not move once it is used.
    stream: Pin<Box<TimeoutStream<S>>>,
    limit: Duration,
    patience: Patience,
    is_unlimited: bool,
}

impl<S: AsyncRead + AsyncWrite> PatientStream<S> {
    pub(super) fn new(stream: S, limit: Duration, patience: Patience) -> Self {
        let mut stream = TimeoutStream::new(stream);
        stream.set_read_timeout(Some(limit));
        stream.set_write_timeout(Some(limit));
        Self {
            stream: Box::pin(stream),
            limit,
            patience,
            is_unlimited: false,
        }
    }
}

impl<S> fmt::Debug for PatientStream<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PatientStream").finish_non_exhaustive()
    }
}

impl<S: AsyncRead + AsyncWrite> AsyncRead for PatientStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let is_unlimited = this.patience.0.load(Ordering::Relaxed);
        if is_unlimited != this.is_unlimited {
            this.is_unlimited = is_unlimited;
            let limit = (!is_unlimited).then_some(this.limit);
            // This also forgets the silence so far.
            this.stream.as_mut().set_read_timeout_pinned(limit);
        }
        this.stream.as_mut().poll_read(cx, buf)
    }
}

impl<S: AsyncRead + AsyncWrite> AsyncWrite for PatientStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let result = this.stream.as_mut().poll_write(cx, buf);
        if matches!(result, Poll::Ready(Ok(_))) && !this.is_unlimited {
            // The server could not answer before it got this. Without forgetting the silence so
            // far, a pause between two commands, or a long message, would leave it no time.
            this.stream
                .as_mut()
                .set_read_timeout_pinned(Some(this.limit));
        }
        result
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.get_mut().stream.as_mut().poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.get_mut().stream.as_mut().poll_shutdown(cx)
    }
}
