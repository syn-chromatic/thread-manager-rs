use std::hint::spin_loop;

use std::time::Duration;
use std::time::Instant;

use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use crossbeam_channel::unbounded;
use crossbeam_channel::Receiver;
use crossbeam_channel::RecvError;
use crossbeam_channel::SendError;
use crossbeam_channel::Sender;
use crossbeam_channel::TryRecvError;
use crossbeam_utils::CachePadded;

use crate::status::Counter;

/// How long a worker keeps checking for a new job before it goes to sleep.
/// Waking a sleeping thread takes much longer than running a small job.
const AWAKE_TIME: Duration = Duration::from_micros(50);

pub enum MessageKind<T> {
    Job(T),
    Release,
}

pub struct JobChannel<T> {
    sender: Sender<MessageKind<T>>,
    receiver: Receiver<MessageKind<T>>,
    sent: CachePadded<Counter>,
}

impl<T> JobChannel<T> {
    pub fn new() -> Self {
        let (sender, receiver): (Sender<MessageKind<T>>, Receiver<MessageKind<T>>) = unbounded();
        let sent: CachePadded<Counter> = CachePadded::new(Counter::new());

        Self {
            sender,
            receiver,
            sent,
        }
    }

    pub fn sent(&self) -> usize {
        self.sent.get()
    }

    pub fn send(&self, value: T) -> Result<(), SendError<MessageKind<T>>> {
        self.sender.send(MessageKind::Job(value))?;
        self.sent.add(1);
        Ok(())
    }

    pub fn send_release(&self) -> Result<(), SendError<MessageKind<T>>> {
        self.sender.send(MessageKind::Release)
    }

    pub fn recv(&self) -> Result<MessageKind<T>, RecvError> {
        if let Ok(message) = self.receiver.try_recv() {
            return Ok(message);
        }

        let now: Instant = Instant::now();
        while now.elapsed() < AWAKE_TIME {
            for _ in 0..16 {
                spin_loop();
            }
            if !self.receiver.is_empty() {
                if let Ok(message) = self.receiver.try_recv() {
                    return Ok(message);
                }
            }
        }
        self.receiver.recv()
    }

    pub fn clear(&self) {
        while let Ok(message) = self.receiver.try_recv() {
            if let MessageKind::Job(_) = message {
                self.sent.sub(1);
            }
        }
    }
}

pub struct ResultChannel<T> {
    sender: Sender<T>,
    receiver: Receiver<T>,
    delivered: CachePadded<AtomicUsize>,
}

impl<T> ResultChannel<T> {
    pub fn new() -> Self {
        let (sender, receiver): (Sender<T>, Receiver<T>) = unbounded();
        let delivered: CachePadded<AtomicUsize> = CachePadded::new(AtomicUsize::new(0));

        Self {
            sender,
            receiver,
            delivered,
        }
    }

    pub fn delivered(&self) -> usize {
        self.delivered.load(Ordering::Relaxed)
    }

    pub fn is_empty(&self) -> bool {
        self.receiver.is_empty()
    }

    pub fn send(&self, value: T) -> Result<(), SendError<T>> {
        self.sender.send(value)
    }

    pub fn recv(&self) -> Result<T, RecvError> {
        let result: T = self.receiver.recv()?;
        self.delivered.fetch_add(1, Ordering::Relaxed);
        Ok(result)
    }

    pub fn try_recv(&self) -> Result<T, TryRecvError> {
        let result: T = self.receiver.try_recv()?;
        self.delivered.fetch_add(1, Ordering::Relaxed);
        Ok(result)
    }
}
