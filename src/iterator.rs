use std::sync::Arc;

use crossbeam_channel::RecvError;

use crate::channel::JobChannel;
use crate::channel::ResultChannel;
use crate::worker::ThreadWorker;

pub struct ResultIter<'a, T>
where
    T: Send + 'static,
{
    result_channel: &'a Arc<ResultChannel<Option<T>>>,
    concluded: usize,
}

impl<'a, T> ResultIter<'a, T>
where
    T: Send + 'static,
{
    pub fn new(result_channel: &'a Arc<ResultChannel<Option<T>>>, concluded: usize) -> Self {
        Self {
            result_channel,
            concluded,
        }
    }

    // Checks if results are available.
    pub fn has_results(&self) -> bool {
        self.result_channel.delivered() < self.concluded || !self.result_channel.is_empty()
    }
}

impl<'a, T> Iterator for ResultIter<'a, T>
where
    T: Send + 'static,
{
    type Item = T;

    fn next(&mut self) -> Option<Self::Item> {
        while self.has_results() {
            let result: Result<Option<T>, RecvError> = self.result_channel.recv();
            if let Ok(Some(result)) = result {
                return Some(result);
            }
        }

        None
    }
}

pub struct YieldResultIter<'a, F, T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    workers: &'a Vec<ThreadWorker<F, T>>,
    channels: &'a Vec<Arc<JobChannel<F>>>,
    result_channel: &'a Arc<ResultChannel<Option<T>>>,
}

impl<'a, F, T> YieldResultIter<'a, F, T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    pub fn new(
        workers: &'a Vec<ThreadWorker<F, T>>,
        channels: &'a Vec<Arc<JobChannel<F>>>,
        result_channel: &'a Arc<ResultChannel<Option<T>>>,
    ) -> Self {
        Self {
            workers,
            channels,
            result_channel,
        }
    }

    /// Checks if jobs are pending in the queue.
    pub fn has_jobs(&self) -> bool {
        self.concluded_jobs() != self.sent_jobs()
    }

    /// Checks if results are available.
    pub fn has_results(&self) -> bool {
        self.result_channel.delivered() < self.concluded_jobs()
    }
}

impl<'a, F, T> YieldResultIter<'a, F, T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    fn concluded_jobs(&self) -> usize {
        let mut concluded: usize = 0;
        for worker in self.workers.iter() {
            concluded += worker.status().concluded();
        }
        concluded
    }

    fn sent_jobs(&self) -> usize {
        let mut sent: usize = 0;
        for channel in self.channels.iter() {
            sent += channel.sent();
        }
        sent
    }
}

impl<'a, F, T> Iterator for YieldResultIter<'a, F, T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    type Item = T;

    fn next(&mut self) -> Option<Self::Item> {
        while self.result_channel.delivered() < self.sent_jobs() {
            if let Ok(Some(result)) = self.result_channel.recv() {
                return Some(result);
            }
        }
        None
    }
}
