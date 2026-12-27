use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use crossbeam_utils::CachePadded;

use crate::order::LOAD_ORDER;
use crate::order::STORE_ORDER;

/// A counter that only one thread writes to, while any thread can read it.
/// Having a single writer means it needs no atomic read-modify-write.
pub struct Counter {
    value: AtomicUsize,
}

impl Counter {
    pub fn new() -> Self {
        let value: AtomicUsize = AtomicUsize::new(0);
        Self { value }
    }

    pub fn get(&self) -> usize {
        self.value.load(LOAD_ORDER)
    }

    /// Must only be called by the thread that owns the counter.
    pub fn add(&self, count: usize) {
        let value: usize = self.value.load(Ordering::Relaxed);
        self.value.store(value + count, STORE_ORDER);
    }

    /// Must only be called by the thread that owns the counter.
    pub fn sub(&self, count: usize) {
        let value: usize = self.value.load(Ordering::Relaxed);
        self.value.store(value - count, STORE_ORDER);
    }
}

struct JobCounters {
    received: Counter,
    concluded: Counter,
}

pub struct WorkerStatus {
    active: AtomicBool,
    // Written by the worker on every job, so it gets its own cache line.
    jobs: CachePadded<JobCounters>,
}

impl WorkerStatus {
    pub fn new() -> Self {
        let active: AtomicBool = AtomicBool::new(false);
        let jobs: CachePadded<JobCounters> = CachePadded::new(JobCounters {
            received: Counter::new(),
            concluded: Counter::new(),
        });

        Self { active, jobs }
    }

    pub fn is_active(&self) -> bool {
        self.active.load(LOAD_ORDER)
    }

    pub fn is_waiting(&self) -> bool {
        self.is_active() && !self.is_busy()
    }

    /// A worker is busy while it has received a job that it hasn't concluded.
    pub fn is_busy(&self) -> bool {
        let concluded: usize = self.concluded();
        self.received() != concluded
    }

    pub fn received(&self) -> usize {
        self.jobs.received.get()
    }

    pub fn concluded(&self) -> usize {
        self.jobs.concluded.get()
    }

    pub fn set_active(&self, state: bool) {
        self.active.store(state, STORE_ORDER);
    }

    pub fn add_received(&self) {
        self.jobs.received.add(1);
    }

    pub fn add_concluded(&self) {
        self.jobs.concluded.add(1);
    }
}
