//! What the HTTP library sees of a connection.

use std::{
    io::{self, IoSlice},
    pin::Pin,
    task::{Context, Poll, ready},
};

use preface::{LONGEST, Preface};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, ReadBuf},
    sync::watch,
    time::{Instant, Sleep, sleep_until},
};

use super::{HttpLimits, listener::Stream};

/// Reads the line that says whose connection it is. Also gives what has come along with it.
pub async fn first_line(stream: &mut impl Stream) -> io::Result<(Preface, Vec<u8>)> {
    let mut bytes = Vec::with_capacity(LONGEST);
    let mut stream = stream.take(LONGEST as u64);
    while stream.read_buf(&mut bytes).await? > 0 {
        if let Some((preface, length)) = preface::read(&bytes).map_err(io::Error::other)? {
            return Ok((preface, bytes.split_off(length)));
        }
    }
    Err(io::ErrorKind::UnexpectedEof.into())
}

/// Whoever asks for something has to read the answer.
pub struct Connection<S> {
    stream: S,
    /// Has come already, and is read before anything else.
    first: Vec<u8>,
    limits: HttpLimits,
    /// When the answer that is on its way now began.
    began: watch::Receiver<Instant>,
    /// Runs while the kernel takes nothing more, because the client does not read.
    waits: Option<Pin<Box<Sleep>>>,
}

impl<S: Stream> Connection<S> {
    pub fn new(
        stream: S,
        first: Vec<u8>,
        limits: HttpLimits,
        began: watch::Receiver<Instant>,
    ) -> Self {
        Self {
            stream,
            first,
            limits,
            began,
            waits: None,
        }
    }
}

impl<S: Stream> AsyncRead for Connection<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        into: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.first.is_empty() {
            return Pin::new(&mut self.stream).poll_read(cx, into);
        }
        let length = self.first.len().min(into.remaining());
        into.put_slice(self.first.drain(..length).as_slice());
        Poll::Ready(Ok(()))
    }
}

impl<S: Stream> AsyncWrite for Connection<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.poll_write_vectored(cx, &[IoSlice::new(bytes)])
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if let Poll::Ready(written) = Pin::new(&mut this.stream).poll_write_vectored(cx, bytes) {
            this.waits = None;
            return Poll::Ready(written);
        }
        let end = *this.began.borrow() + this.limits.answer;
        let waits = this.waits.get_or_insert_with(|| {
            let progress = Instant::now() + this.limits.progress;
            Box::pin(sleep_until(progress.min(end)))
        });
        ready!(waits.as_mut().poll(cx));
        this.waits = None;
        // The kernel only wakes us when the client has read most of what it holds. A slow one may
        // have read some of it, and then there is room if we ask.
        if Instant::now() < end
            && let Ok(written) = rustix::io::writev(&this.stream, bytes)
        {
            return Poll::Ready(Ok(written));
        }
        Poll::Ready(Err(io::ErrorKind::TimedOut.into()))
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}
