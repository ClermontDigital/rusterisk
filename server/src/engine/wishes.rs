//! Has the engine change what callers have left, because only the engine writes there.
//!
//! It confirms each change once that is on its disk. If this server does not hear that, it asks for
//! the same again later, and that does no harm.

use std::time::Duration;

use ::types::RequestId;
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

pub(super) struct Wish {
    task: Task,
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
        Some(match wish.task {
            Task::MarkHeard(extension, message) => Order::MarkHeard {
                request,
                extension,
                message,
            },
            Task::Delete(extension, message) => Order::DeleteMessage {
                request,
                extension,
                message,
            },
            Task::Erase(extension) => Order::EraseMessages { request, extension },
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
            let (say, answer) = oneshot::channel();
            let asked = async {
                self.wishes.send(Wish { task, say }).await.ok()?;
                answer.await.ok()
            };
            let answer = timeout(self.done_within, asked).await;
            answer.ok().flatten().unwrap_or(Err(NotDone::Unreachable))
        })
    }
}

/// Longer than the engine itself waits for its disk.
pub(super) const DONE_WITHIN: Duration = Duration::from_secs(10);
