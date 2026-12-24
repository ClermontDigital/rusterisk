//! Where connections come from, and who is at the other end.

use std::{
    fs::{self, Permissions},
    future::Future,
    io,
    net::IpAddr,
    os::{
        fd::AsFd,
        unix::fs::{FileTypeExt, PermissionsExt},
    },
    path::Path,
};

use ::types::limits::{PROXY_USER, SERVER_USER};
use rustix::net::sockopt::set_socket_send_buffer_size;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::{TcpListener, TcpStream, UnixListener, UnixStream},
};

/// What the kernel is asked to keep for a client that reads slowly. Linux keeps twice as much. The
/// front asks for the same on its side.
const SEND_BUFFER: usize = 32 * 1024;

pub trait Stream: AsyncRead + AsyncWrite + AsFd + Unpin + Send + 'static {}

impl<S: AsyncRead + AsyncWrite + AsFd + Unpin + Send + 'static> Stream for S {}

/// Who is at the other end, as far as the kernel knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Peer {
    /// Its first line says whose connection it is.
    Front,
    /// The health check. It writes a first line as well.
    Own,
    /// Another user of this machine, who has no business here.
    Stranger,
    /// A client that came without the front, in development.
    Client(IpAddr),
}

pub trait Listener: Send + Sync + 'static {
    type Stream: Stream;

    /// No connection is lost when this is given up halfway.
    fn accept(&self) -> impl Future<Output = io::Result<(Self::Stream, Peer)>> + Send;
}

/// The users that may connect to `web.sock`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebUsers {
    pub front: u32,
    pub own: u32,
}

impl Default for WebUsers {
    fn default() -> Self {
        Self {
            front: PROXY_USER,
            own: SERVER_USER,
        }
    }
}

/// `web.sock`.
pub struct Socket {
    listener: UnixListener,
    users: WebUsers,
}

impl Socket {
    pub fn open(path: &Path, users: WebUsers) -> io::Result<Self> {
        // A server that was killed leaves its socket behind. Nothing else is ever removed.
        if fs::symlink_metadata(path).is_ok_and(|found| found.file_type().is_socket()) {
            fs::remove_file(path)?;
        }
        let listener = UnixListener::bind(path)?;
        // The front is another user, and here nobody can say which. So everyone may knock.
        fs::set_permissions(path, Permissions::from_mode(0o666))?;
        Ok(Self { listener, users })
    }
}

impl Listener for Socket {
    type Stream = UnixStream;

    async fn accept(&self) -> io::Result<(UnixStream, Peer)> {
        let (stream, _) = self.listener.accept().await?;
        let peer = match stream.peer_cred() {
            Ok(user) if user.uid() == self.users.front => Peer::Front,
            Ok(user) if user.uid() == self.users.own => Peer::Own,
            _ => Peer::Stranger,
        };
        // Without it, the size that the system gives to everyone does as well.
        let _ = set_socket_send_buffer_size(&stream, SEND_BUFFER);
        Ok((stream, peer))
    }
}

/// For development on one machine. The settings allow nothing else.
impl Listener for TcpListener {
    type Stream = TcpStream;

    async fn accept(&self) -> io::Result<(TcpStream, Peer)> {
        let (stream, client) = TcpListener::accept(self).await?;
        Ok((stream, Peer::Client(client.ip().to_canonical())))
    }
}
