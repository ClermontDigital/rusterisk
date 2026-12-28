//! Has the engine change what callers have left, because only the engine writes there, and take
//! the tickets of pages in browsers.
//!
//! It confirms each change once that is on its disk. If this server does not hear that, it asks for
//! the same again later, and that does no harm.

use std::time::Duration;

use ::types::{DeviceId, KeyHash, RequestId};
use link::Order;
use tokio::{
    sync::{mpsc, oneshot},
    time::timeout,
};

use super::Engine;
use crate::{
    db::Task,
    voicemail::{BoxFuture, CarryOut, NotDone},
};

/// The keeper of the messages wants one thing after the other.
const WAITING: usize = 4;

type Say = oneshot::Sender<Result<(), NotDone>>;

/// What the engine is asked for.
enum Want {
    /// By the keeper of the messages.
    Messages(Task),
    /// Whoever comes with what has this hash is this page in a browser, once and for a minute.
    Ticket(DeviceId, KeyHash),
}

pub(super) struct Wish {
    want: Want,
    say: Say,
}

pub(super) fn wishes() -> (mpsc::Sender<Wish>, mpsc::Receiver<Wish>) {
    mpsc::channel(WAITING)
}

/// What the engine was asked for on this connection. If that ends, whoever waits hears it.
#[derive(Default)]
pub(super) struct Asked {
    last: u64,
    open: Option<(RequestId, Say)>,
}

impl Asked {
    /// The engine does one after the other, so it gets one after the other.
    pub(super) fn is_free(&self) -> bool {
        self.open.as_ref().is_none_or(|(_, say)| say.is_closed())
    }

    /// `None`: nobody waits for it any more.
    pub(super) fn ask(&mut self, wish: Wish) -> Option<Order> {
        if wish.say.is_closed() {
            return None;
        }
        self.last += 1;
        let request = RequestId(self.last);
        self.open = Some((request, wish.say));
        Some(match wish.want {
            Want::Messages(Task::MarkHeard(extension, message)) => Order::MarkHeard {
                request,
                extension,
                message,
            },
            Want::Messages(Task::Delete(extension, message)) => Order::DeleteMessage {
                request,
                extension,
                message,
            },
            Want::Messages(Task::Erase(extension)) => Order::EraseMessages { request, extension },
            Want::Ticket(device, hash) => Order::Ticket {
                request,
                device,
                hash,
            },
        })
    }

    pub(super) fn done(&mut self, request: RequestId, failed: Option<Box<str>>) {
        if let Some((_, say)) = self.open.take_if(|(asked, _)| *asked == request) {
            let _ = say.send(failed.map_or(Ok(()), |why| Err(NotDone::Failed(why))));
        }
    }
}

impl CarryOut for Engine {
    fn carry_out(&self, task: Task) -> BoxFuture<'_, Result<(), NotDone>> {
        Box::pin(async move {
            match self.takes_messages() {
                Some(true) => {}
                Some(false) => return Err(NotDone::Impossible),
                None => return Err(NotDone::Unreachable),
            }
            // A whole mailbox goes only where the engine goes by what this database says now. With
            // another database, or an older copy of this one, it may be somebody's there.
            if matches!(task, Task::Erase(_)) && !self.has_site() {
                return Err(NotDone::Waits);
            }
            self.wish(Want::Messages(task)).await
        })
    }
}

impl Engine {
    /// Waits for its turn, and for the engine to say that it is done.
    async fn wish(&self, want: Want) -> Result<(), NotDone> {
        let (say, answer) = oneshot::channel();
        let asked = async {
            self.wishes.send(Wish { want, say }).await.ok()?;
            answer.await.ok()
        };
        let answer = timeout(self.done_within, asked).await;
        answer.ok().flatten().unwrap_or(Err(NotDone::Unreachable))
    }

    /// Has the engine take a ticket for this page in a browser. Whoever shows what has this hash
    /// within a minute is that page, once. It comes back when the engine has it.
    pub async fn ticket(&self, page: DeviceId, hash: KeyHash) -> Result<(), NotDone> {
        if !self.is_connected() {
            return Err(NotDone::Unreachable);
        }
        self.wish(Want::Ticket(page, hash)).await
    }
}

/// Longer than the engine itself waits for its disk.
pub(super) const DONE_WITHIN: Duration = Duration::from_secs(10);
