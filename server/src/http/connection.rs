//! What the HTTP library sees of a connection.

use std::{
    io::{self, IoSlice},
    pin::Pin,
    task::{Context, Poll},
};

use preface::{LONGEST, Preface};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, ReadBuf};

use super::listener::Stream;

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

pub struct Connection<S> {
    pub stream: S,
    /// Has come already, and is read before anything else.
    pub first: Vec<u8>,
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
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, bytes)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write_vectored(cx, bytes)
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
