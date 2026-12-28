use std::cell::Cell;
use std::panic::catch_unwind;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::thread;

use crossbeam_channel::RecvError;

use crate::channel::JobChannel;
use crate::channel::MessageKind;
use crate::channel::ResultChannel;

use crate::status::WorkerStatus;

use crate::order::LOAD_ORDER;
use crate::order::STORE_ORDER;

pub struct ThreadWorker<F, T>
where
    F: FnOnce() -> T + Send + 'static,
{
    thread: Cell<Option<thread::JoinHandle<()>>>,
    worker: Arc<Worker<F, T>>,
}

impl<F, T> ThreadWorker<F, T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    pub fn new(
        id: usize,
        job_channel: Arc<JobChannel<F>>,
        result_channel: Arc<ResultChannel<Option<T>>>,
    ) -> Self {
        let thread: Cell<Option<thread::JoinHandle<()>>> = Cell::new(None);
        let worker: Arc<Worker<F, T>> = Worker::new(id, job_channel, result_channel);

        Self { thread, worker }
    }

    pub fn start(&self) {
        if !self.worker.status().is_active() {
            self.worker.set_active(true);
            self.worker.set_termination(false);
            self.create_thread();
        }
    }

    pub fn send(&self, job: F) {
        self.worker.send_job(job);
        self.start();
    }
}

impl<F, T> ThreadWorker<F, T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    pub fn status(&self) -> &WorkerStatus {
        self.worker.status()
    }

    pub fn join(&self) {
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    pub fn set_termination(&self, state: bool) {
        self.worker.set_termination(state)
    }

    pub fn send_release(&self) {
        self.worker.send_release()
    }
}

impl<F, T> ThreadWorker<F, T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    fn create_thread(&self) {
        let worker: Arc<Worker<F, T>> = self.worker.clone();
        let thread: thread::JoinHandle<()> = thread::spawn(worker.create());
        self.thread.set(Some(thread));
    }
}

pub struct Worker<F, T>
where
    F: FnOnce() -> T + Send + 'static,
{
    id: usize,
    termination: AtomicBool,
    job_channel: Arc<JobChannel<F>>,
    result_channel: Arc<ResultChannel<Option<T>>>,
    worker_status: WorkerStatus,
}

impl<F, T> Worker<F, T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    pub fn new(
        id: usize,
        job_channel: Arc<JobChannel<F>>,
        result_channel: Arc<ResultChannel<Option<T>>>,
    ) -> Arc<Worker<F, T>> {
        let termination: AtomicBool = AtomicBool::new(false);
        let worker_status: WorkerStatus = WorkerStatus::new();

        Arc::new(Self {
            id,
            termination,
            job_channel,
            result_channel,
            worker_status,
        })
    }

    pub fn id(self: &Arc<Self>) -> usize {
        self.id
    }

    pub fn send_job(self: &Arc<Self>, job: F) {
        self.job_channel
            .send(job)
            .unwrap_or_else(|_| panic!("Failed to send job to Worker [{}]", self.id()));
    }

    pub fn create(self: Arc<Self>) -> impl Fn() {
        let worker = move || {
            self.worker();
            self.set_termination(false);
            self.set_active(false);
        };
        worker
    }

    pub fn status<'a>(self: &'a Arc<Self>) -> &'a WorkerStatus {
        &self.worker_status
    }

    pub fn set_active(self: &Arc<Self>, state: bool) {
        self.worker_status.set_active(state);
    }

    pub fn set_termination(self: &Arc<Self>, state: bool) {
        self.termination.store(state, STORE_ORDER);
    }

    pub fn send_release(self: &Arc<Self>) {
        self.job_channel
            .send_release()
            .unwrap_or_else(|_| panic!("Failed to release Worker [{}]", self.id()));
    }
}

impl<F, T> Worker<F, T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    fn worker(self: &Arc<Self>) {
        while !self.termination.load(LOAD_ORDER) {
            let recv: Result<MessageKind<F>, RecvError> = self.job_channel.recv();

            if let Ok(message) = recv {
                match message {
                    MessageKind::Job(job) => self.job_recv(job),
                    MessageKind::Release => break,
                }
            }
        }
    }

    fn job_recv(self: &Arc<Self>, job: F) {
        self.worker_status.add_received();

        // `None` if the job panicked.
        let result: Option<T> = catch_unwind(AssertUnwindSafe(job)).ok();

        // Before sending, so whoever takes the result already sees the job as concluded.
        self.worker_status.add_concluded();
        self.result_channel
            .send(result)
            .expect("Failed to send result");
    }
}
