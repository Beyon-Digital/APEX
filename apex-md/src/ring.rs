//! Bounded single-producer single-consumer rings.
//!
//! Each end is one value that cannot be cloned and needs `&mut self`, so the type system keeps
//! there being one producer and one consumer:
//!
//! ```compile_fail
//! let (producer, _consumer) = apex_md::ring::<u8>(std::num::NonZeroUsize::MIN);
//! let second = producer.clone();
//! ```
//!
//! The storage is crossbeam's lock-free bounded queue, so this crate needs no `unsafe`. A full
//! ring never blocks and never grows.

use crossbeam::queue::ArrayQueue;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

struct Shared<T> {
    queue: ArrayQueue<T>,
    producer_alive: AtomicBool,
    consumer_alive: AtomicBool,
}

pub struct Producer<T> {
    shared: Arc<Shared<T>>,
    dropped: u64,
}

pub struct Consumer<T> {
    shared: Arc<Shared<T>>,
}

pub fn ring<T>(capacity: NonZeroUsize) -> (Producer<T>, Consumer<T>) {
    let shared = Arc::new(Shared {
        queue: ArrayQueue::new(capacity.get()),
        producer_alive: AtomicBool::new(true),
        consumer_alive: AtomicBool::new(true),
    });
    let producer = Producer {
        shared: shared.clone(),
        dropped: 0,
    };
    (producer, Consumer { shared })
}

impl<T> Producer<T> {
    /// Send `value`, or give it back if the ring is full.
    pub fn try_push(&mut self, value: T) -> Result<(), T> {
        self.shared.queue.push(value)
    }

    /// Send `value`, or drop it and count it if the ring is full.
    pub fn push_or_drop(&mut self, value: T) -> bool {
        let sent = self.try_push(value).is_ok();
        self.dropped += u64::from(!sent);
        sent
    }

    /// How many values [`push_or_drop`](Self::push_or_drop) has dropped.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    pub fn capacity(&self) -> usize {
        self.shared.queue.capacity()
    }

    pub fn is_consumer_alive(&self) -> bool {
        self.shared.consumer_alive.load(Ordering::Acquire)
    }
}

impl<T> Consumer<T> {
    pub fn try_pop(&mut self) -> Option<T> {
        self.shared.queue.pop()
    }

    pub fn len(&self) -> usize {
        self.shared.queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.shared.queue.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.shared.queue.capacity()
    }

    /// Once this is false, whatever is still in the ring is all there will ever be.
    pub fn is_producer_alive(&self) -> bool {
        self.shared.producer_alive.load(Ordering::Acquire)
    }
}

impl<T> Drop for Producer<T> {
    fn drop(&mut self) {
        self.shared.producer_alive.store(false, Ordering::Release);
    }
}

impl<T> Drop for Consumer<T> {
    fn drop(&mut self) {
        self.shared.consumer_alive.store(false, Ordering::Release);
    }
}
