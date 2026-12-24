//! Passes on what a client and the engine or the server say to each other.
//!
//! Nothing is kept here that the other side has not taken. What a client has sent lies in
//! `rustls` once, and no more is read from the client until the engine or the server has taken
//! it. What goes to a client waits in `rustls` once, and no more is taken from the engine or the
//! server until the kernel has it. So whoever is slow makes the other side wait, and the front
//! holds one piece of at most 16 KB each way.

use std::{
    future::poll_fn,
    io,
    mem::MaybeUninit,
    pin::{Pin, pin},
    task::{Context, Poll},
};

use tokio::{
    io::{AsyncBufRead, AsyncRead, AsyncWrite, ReadBuf},
    net::UnixStream,
    time::{Instant, Sleep, sleep_until},
};

use crate::{
    Front,
    connection::Client,
    limits,
    places::Mark,
    settings::Role,
    tls::{End, end_of},
};

/// The way from the client to the engine or the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Up {
    /// What the client sends is passed on.
    Open,
    /// The client has ended, and the engine or the server is told so.
    Ending,
    /// The engine or the server has ended. What the client still sends has nobody to go to.
    Dropped,
    /// Nothing comes this way any more.
    Over,
}

/// The way from the engine or the server to the client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Down {
    /// What the engine or the server sends is passed on.
    Open,
    /// The engine or the server has ended. What waits is sent, and the client is told so.
    Ending,
    /// Nothing goes this way any more.
    Over,
}

/// What one step on the way up has found.
enum Came {
    /// The engine or the server has taken so many bytes.
    Taken(usize),
    ClientEnded,
    ClientFailed(io::Error),
    /// The engine or the server takes nothing more.
    BackendEnded,
}

struct Passing<'a> {
    front: &'a Front,
    mark: &'a Mark,
    client: Client,
    backend: UnixStream,
    up: Up,
    down: Down,
    /// Whether the client has said anything since its handshake.
    heard: bool,
    /// When a byte last passed.
    last: Instant,
    /// When it is over at the latest, once one side has ended.
    until: Option<Instant>,
    /// The clock has to be set anew.
    set: bool,
}

/// Passes bytes on both ways until the connection ends, and says how it ended.
pub async fn pass(front: &Front, mark: &Mark, client: Client, backend: UnixStream) -> End {
    let now = Instant::now();
    let mut passing = Passing {
        front,
        mark,
        client,
        backend,
        up: Up::Open,
        down: Down::Open,
        heard: false,
        last: now,
        until: None,
        set: false,
    };
    let mut clock = pin!(sleep_until(now + front.numbers.silence));
    poll_fn(|cx| passing.poll(cx, clock.as_mut())).await
}

impl Passing<'_> {
    fn poll(&mut self, cx: &mut Context<'_>, mut clock: Pin<&mut Sleep>) -> Poll<End> {
        loop {
            let before = (self.up, self.down);
            if let Some(end) = self.go_up(cx) {
                return Poll::Ready(end);
            }
            if let Some(end) = self.go_down(cx) {
                return Poll::Ready(end);
            }
            if (self.up, self.down) == (Up::Over, Down::Over) {
                return Poll::Ready(End::Closed);
            }
            if (self.up, self.down) != before {
                // What has changed on one way can let the other one go on.
                continue;
            }

            // Both ways wait. The clock says for how long at most.
            let now = Instant::now();
            if self.until.is_some_and(|until| now >= until) {
                return Poll::Ready(End::Closed);
            }
            let silent = self.last + self.front.numbers.silence;
            if now >= silent {
                return Poll::Ready(End::Silent);
            }
            // It is set anew only when it has run out, and not for every byte that passes.
            if self.set || clock.is_elapsed() {
                let next = self.until.map_or(silent, |until| until.min(silent));
                clock.as_mut().reset(next);
                self.set = false;
            }
            if clock.as_mut().poll(cx).is_pending() {
                return Poll::Pending;
            }
        }
    }

    fn passed(&mut self) {
        self.last = Instant::now();
        // For the one who decides which connection gives way.
        self.mark.passes(self.front.places.since());
    }

    /// One side has ended. What waits is still sent, but not for long.
    fn ends(&mut self) {
        if self.until.is_none() {
            self.until = Some(Instant::now() + limits::ENDING);
            self.set = true;
        }
    }

    /// What it is called when reading from the client fails.
    fn failed(&self, error: &io::Error) -> End {
        match end_of(error) {
            // A client may say only now that it does not take our certificate.
            (end, Some(refusal)) if !self.heard => {
                self.front.refused(refusal);
                end
            }
            (_, Some(_)) => End::Closed,
            (end, None) => end,
        }
    }

    /// The engine or the server has closed the connection, or takes nothing more.
    fn backend_ended(&mut self, cx: &mut Context<'_>) -> Option<End> {
        if self.front.role == Role::Phones {
            // The engine has ended it, perhaps because it threw a stranger out, and a stranger
            // shall not keep a place by not reading. What waits goes to the kernel as far as
            // the kernel takes it now, and the front does not wait for the client.
            let _ = Pin::new(&mut self.client).poll_shutdown(cx);
            return Some(End::Closed);
        }
        self.down = Down::Ending;
        if self.up == Up::Open {
            self.up = Up::Dropped;
        }
        self.ends();
        None
    }

    /// Goes on from the client to the engine or the server as far as it can. Gives the end of
    /// the connection, if this was it.
    fn go_up(&mut self, cx: &mut Context<'_>) -> Option<End> {
        loop {
            match self.up {
                Up::Open => {
                    // What has come lies in `rustls` until the other side has taken it.
                    let came = match Pin::new(&mut self.client).poll_fill_buf(cx) {
                        Poll::Pending => return None,
                        Poll::Ready(Ok([])) => Came::ClientEnded,
                        Poll::Ready(Ok(bytes)) => {
                            match Pin::new(&mut self.backend).poll_write(cx, bytes) {
                                Poll::Pending => return None,
                                Poll::Ready(Ok(0) | Err(_)) => Came::BackendEnded,
                                Poll::Ready(Ok(taken)) => Came::Taken(taken),
                            }
                        }
                        // It has gone without saying so, as many do.
                        Poll::Ready(Err(error)) if error.kind() == io::ErrorKind::UnexpectedEof => {
                            Came::ClientEnded
                        }
                        Poll::Ready(Err(error)) => Came::ClientFailed(error),
                    };
                    match came {
                        Came::Taken(taken) => {
                            Pin::new(&mut self.client).consume(taken);
                            self.heard = true;
                            self.passed();
                        }
                        Came::ClientEnded => {
                            self.up = Up::Ending;
                            self.ends();
                        }
                        Came::ClientFailed(error) => return Some(self.failed(&error)),
                        Came::BackendEnded => {
                            if let Some(end) = self.backend_ended(cx) {
                                return Some(end);
                            }
                        }
                    }
                }
                Up::Ending => match Pin::new(&mut self.backend).poll_shutdown(cx) {
                    Poll::Pending => return None,
                    Poll::Ready(_) => self.up = Up::Over,
                },
                Up::Dropped => {
                    // Until the client has seen that it is over. Closing before that can cost
                    // it the last of what was sent to it.
                    let came = match Pin::new(&mut self.client).poll_fill_buf(cx) {
                        Poll::Pending => return None,
                        Poll::Ready(Ok([]) | Err(_)) => None,
                        Poll::Ready(Ok(bytes)) => Some(bytes.len()),
                    };
                    match came {
                        Some(dropped) => Pin::new(&mut self.client).consume(dropped),
                        None => self.up = Up::Over,
                    }
                }
                Up::Over => return None,
            }
        }
    }

    /// Goes on from the engine or the server to the client as far as it can. Gives the end of
    /// the connection, if this was it.
    fn go_down(&mut self, cx: &mut Context<'_>) -> Option<End> {
        loop {
            match self.down {
                Down::Open => {
                    // The last piece first. No other one is taken while it waits.
                    if self.client.get_ref().1.wants_write() {
                        match Pin::new(&mut self.client).poll_flush(cx) {
                            Poll::Pending => return None,
                            // The client has gone.
                            Poll::Ready(Err(_)) => return Some(End::Closed),
                            Poll::Ready(Ok(())) => {}
                        }
                    }
                    // A piece stands here only for the moment in which it goes into `rustls`.
                    let mut space = [MaybeUninit::<u8>::uninit(); limits::WAITING];
                    let mut piece = ReadBuf::uninit(&mut space);
                    match Pin::new(&mut self.backend).poll_read(cx, &mut piece) {
                        Poll::Pending => return None,
                        Poll::Ready(Ok(())) if !piece.filled().is_empty() => {}
                        Poll::Ready(_) => {
                            if let Some(end) = self.backend_ended(cx) {
                                return Some(end);
                            }
                            continue;
                        }
                    }
                    let piece = piece.filled();
                    match Pin::new(&mut self.client).poll_write(cx, piece) {
                        Poll::Ready(Ok(taken)) if taken == piece.len() => self.passed(),
                        Poll::Ready(Err(_)) => return Some(End::Closed),
                        // `rustls` had nothing waiting, so it takes a whole piece.
                        _ => return Some(End::Fault),
                    }
                }
                Down::Ending => match Pin::new(&mut self.client).poll_shutdown(cx) {
                    Poll::Pending => return None,
                    Poll::Ready(_) => self.down = Down::Over,
                },
                Down::Over => return None,
            }
        }
    }
}
