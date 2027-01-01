//! The requests of the other threads to the engine, and the mark that one waits.

use std::ops::Deref;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SendError, Sender};

use crate::machine::Machine;
use crate::reply::Request;

/// The side of the other threads: the terminal, the sockets, the networks.
pub struct Requests<M: Machine> {
    sender: Sender<Request<M>>,
    waiting: Arc<AtomicBool>,
}

/// The side of the engine.
pub struct Inbox<M: Machine> {
    receiver: Receiver<Request<M>>,
    /// A look at the channel costs too much for each step of a machine. A look at this mark does not.
    waiting: Arc<AtomicBool>,
}

/// The mark of an [`Inbox`] without the channel: the engine looks at its clock and its lamps, and the run can end.
pub struct Mark(Arc<AtomicBool>);

impl Mark {
    pub fn set(&self) {
        self.0.store(true, Ordering::Release);
    }
}

/// The channel between the two sides.
pub fn requests<M: Machine>() -> (Requests<M>, Inbox<M>) {
    let (sender, receiver) = mpsc::channel();
    let waiting = Arc::new(AtomicBool::new(false));
    let requests = Requests {
        sender,
        waiting: waiting.clone(),
    };
    (requests, Inbox { receiver, waiting })
}

impl<M: Machine> Requests<M> {
    /// Gives the request to the engine. The mark comes second, so that the engine finds the request behind it.
    pub fn send(&self, request: Request<M>) -> Result<(), SendError<Request<M>>> {
        let result = self.sender.send(request);
        self.waiting.store(true, Ordering::Release);
        result
    }
}

impl<M: Machine> Clone for Requests<M> {
    fn clone(&self) -> Self {
        Requests {
            sender: self.sender.clone(),
            waiting: self.waiting.clone(),
        }
    }
}

impl<M: Machine> Inbox<M> {
    /// The mark, for a machine that looks at it in the middle of its work.
    pub fn waiting(&self) -> &AtomicBool {
        &self.waiting
    }

    /// The mark for a thread that has no requests.
    pub fn mark(&self) -> Mark {
        Mark(self.waiting.clone())
    }

    /// Takes the mark away, before the engine takes the requests.
    pub fn clear(&self) {
        self.waiting.swap(false, Ordering::AcqRel);
    }
}

impl<M: Machine> Deref for Inbox<M> {
    type Target = Receiver<Request<M>>;

    fn deref(&self) -> &Self::Target {
        &self.receiver
    }
}
