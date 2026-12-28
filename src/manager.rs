use std::panic::catch_unwind;
use std::panic::resume_unwind;
use std::panic::AssertUnwindSafe;
use std::slice::Iter;
use std::sync::Arc;

use crate::assert::assert_wpc;
use crate::channel::JobChannel;
use crate::channel::ResultChannel;
use crate::dispatch::DispatchCycle;
use crate::iterator::ResultIter;
use crate::iterator::YieldResultIter;
use crate::scope::Scope;
use crate::worker::ThreadWorker;

pub(crate) type FnType<T> = Box<dyn FnOnce() -> T + Send + 'static>;

/// A thread manager for executing jobs in parallel.
/// This struct manages a pool of worker threads and distributes jobs among them.
///
/// # Type Parameters
/// - `F`: The type of the function or closure that the threads will execute.
/// - `T`: The type of the value returned by the function or closure.
///
/// # Fields
/// - `wpc`: The number of Workers-Per-Channel.
/// - `shared`: Whether all workers share one channel, whatever the size.
/// - `dispatch`: An instance of `DispatchCycle` to manage job distribution.
/// - `workers`: A vector of `ThreadWorker` instances representing the worker threads.
/// - `channels`: A vector of job channels for dispatching jobs to workers.
/// - `result_channel`: A channel for collecting the results of the jobs.
pub struct ThreadManagerCore<F, T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    wpc: usize,
    shared: bool,
    dispatch: DispatchCycle,
    workers: Vec<ThreadWorker<F, T>>,
    channels: Vec<Arc<JobChannel<F>>>,
    result_channel: Arc<ResultChannel<Option<T>>>,
}

impl<F, T> ThreadManagerCore<F, T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    /// Creates a new instance of `ThreadManagerCore` where all worker threads share one channel.
    /// Similar to calling new_asymmetric(n, n).
    /// But, unlike `new_asymmetric`, it can be resized to any size.
    ///
    /// # Arguments
    /// - `size`: The number of worker threads to create.
    ///
    /// # Returns
    /// A new instance of `ThreadManagerCore` with a shared channel.
    pub fn new(size: usize) -> Self {
        let mut manager: ThreadManagerCore<F, T> = Self::new_asymmetric(size, size);
        manager.shared = true;
        manager
    }

    /// Creates a new instance of `ThreadManagerCore` with a specified number of worker threads
    /// and a specific workers-per-channel ratio.
    ///
    /// # Arguments
    /// - `size`: The number of worker threads to create.
    /// - `wpc`: The number of workers per channel.
    ///
    /// # Returns
    /// A new instance of `ThreadManagerCore` with the specified configuration.
    pub fn new_asymmetric(size: usize, wpc: usize) -> Self {
        assert_wpc(size, wpc);
        let dispatch: DispatchCycle = DispatchCycle::new(size);
        let workers: Vec<ThreadWorker<F, T>> = Vec::with_capacity(size);
        let channels: Vec<Arc<JobChannel<F>>> = Vec::with_capacity(size);
        let result_channel: Arc<ResultChannel<Option<T>>> = Arc::new(ResultChannel::new());

        let mut manager: ThreadManagerCore<F, T> = Self {
            wpc,
            shared: false,
            dispatch,
            workers,
            channels,
            result_channel,
        };
        manager.create_workers(size);
        manager
    }

    /// Executes a given function by sending it to an available worker thread.
    ///
    /// # Arguments
    /// - `function`: The function to be executed by the worker thread.
    pub fn execute(&self, function: F) {
        let id: usize = self.dispatch.fetch_and_update();
        let worker: &ThreadWorker<F, T> = &self.workers[id];
        worker.send(function);
    }

    /// Resizes the pool of worker threads.
    ///
    /// # Arguments
    /// - `size`: The new size of the worker pool.
    pub fn resize(&mut self, size: usize) {
        if self.shared {
            return self.resize_shared(size);
        }
        assert_wpc(size, self.wpc);
        let dispatch_size: usize = self.dispatch.fetch_size();

        if size > self.workers.len() {
            let additional_size: usize = size - self.workers.len();
            self.start_workers(dispatch_size, self.workers.len());
            self.create_workers(additional_size);
            self.dispatch.set_size(size);
        } else if size < dispatch_size {
            self.dispatch.set_size(size);
            self.release_idle();
        } else if size > dispatch_size {
            self.start_workers(dispatch_size, size);
            self.dispatch.set_size(size);
        }
    }

    /// Stops the extra threads left over after shrinking, if they have no jobs left.
    /// Threads that still have jobs are skipped, so this never waits for a job.
    ///
    /// `resize` already calls this, but threads that were still busy get skipped and
    /// stay asleep after finishing their jobs. Call this once they are done to stop them too.
    ///
    /// Only needed with `new_asymmetric`. With `new`, extra threads stop by themselves.
    pub fn release_idle(&self) {
        // With a shared channel, extra workers stop by themselves.
        if self.shared {
            return;
        }
        let size: usize = self.dispatch.fetch_size();

        let channels: Iter<'_, Arc<JobChannel<F>>> = self.channels[size / self.wpc..].iter();

        for (workers, channel) in self.workers[size..].chunks(self.wpc).zip(channels) {
            let concluded: usize = workers.iter().map(|w| w.status().concluded()).sum();
            if concluded != channel.sent() {
                continue;
            }

            let active: usize = workers.iter().filter(|w| w.status().is_active()).count();
            for worker in workers.iter().take(active) {
                worker.send_release();
            }

            for worker in workers.iter() {
                worker.join();
            }
        }
    }
}

impl<F, T> ThreadManagerCore<F, T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    fn resize_shared(&mut self, size: usize) {
        assert!(size > 0, "Size must be greater than 0");
        let current: usize = self.dispatch.fetch_size();
        let created: usize = self.workers.len();
        self.dispatch.set_size(size);

        if size < current {
            self.start_workers(0, size);
            self.set_termination_workers(size, current);
            return;
        }

        for worker in self.workers[current..size.min(created)].iter() {
            worker.set_termination(false);
            worker.start();
        }
        if size > created {
            // Keeps every worker on the first channel.
            self.wpc = size;
            self.create_workers(size - created);
        }
    }

    fn get_channel(&self, id: usize) -> Arc<JobChannel<F>> {
        let channel_id: usize = id / self.wpc;
        self.channels[channel_id].clone()
    }

    fn create_channels(&mut self, size: usize) {
        for _ in 0..(size / self.wpc) {
            let channel: JobChannel<F> = JobChannel::new();
            let channel: Arc<JobChannel<F>> = Arc::new(channel);
            self.channels.push(channel);
        }
    }

    fn create_workers(&mut self, size: usize) {
        self.create_channels(size);
        let worker_size: usize = self.workers.len();

        for idx in 0..size {
            let id: usize = idx + worker_size;
            let job_channel: Arc<JobChannel<F>> = self.get_channel(id);
            let result_channel: Arc<ResultChannel<Option<T>>> = self.result_channel.clone();
            let worker: ThreadWorker<F, T> = ThreadWorker::new(id, job_channel, result_channel);

            worker.start();
            self.workers.push(worker);
        }
    }
}

impl<F, T> ThreadManagerCore<F, T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    /// Joins all worker threads, effectively blocking the current thread until all worker threads have completed their execution.
    ///
    /// # Note
    /// This method will block the current thread until all worker threads have finished processing their jobs.
    pub fn join(&self) {
        self.send_release_workers(0, self.workers.len());
        self.join_workers(0, self.workers.len());
        self.clear_channels(0, self.channels.len());
    }

    /// Terminates all worker threads gracefully.
    ///
    /// # Note
    /// This method will block until the currently executing job among threads is completed.
    pub fn terminate_all(&self) {
        self.set_termination_workers(0, self.workers.len());
        self.send_release_workers(0, self.workers.len());
        self.join_workers(0, self.workers.len());
        self.clear_channels(0, self.channels.len());
    }

    /// Provides the job distribution across the worker threads.
    ///
    /// # Returns
    /// A vector containing the count of jobs executed by each worker thread.
    pub fn job_distribution(&self) -> Vec<usize> {
        let mut distribution: Vec<usize> = Vec::with_capacity(self.workers.len());
        for worker in self.workers.iter() {
            distribution.push(worker.status().received());
        }
        distribution
    }

    /// Checks if all jobs have been finished.
    ///
    /// # Returns
    /// `true` if all jobs are finished, `false` otherwise.
    pub fn has_finished(&self) -> bool {
        self.concluded_jobs() == self.sent_jobs()
    }

    /// Retrieves an iterator over the results of completed jobs.
    ///
    /// # Returns
    /// An iterator (`ResultIter`) over the results of the jobs that have been completed.
    pub fn results<'a>(&'a self) -> ResultIter<'a, T> {
        ResultIter::new(&self.result_channel, self.concluded_jobs())
    }

    /// Retrieves an iterator that yields results as they become available.
    ///
    /// # Returns
    /// An iterator (`YieldResultIter`) that yields results from worker threads.
    /// This method blocks for each result until the job queue is complete.
    pub fn yield_results<'a>(&'a self) -> YieldResultIter<'a, F, T> {
        YieldResultIter::new(&self.workers, &self.channels, &self.result_channel)
    }

    /// Returns the number of active worker threads (both busy and waiting).
    ///
    /// # Returns
    /// The total number of active worker threads.
    pub fn active_threads(&self) -> usize {
        self.workers
            .iter()
            .filter(|w| w.status().is_active())
            .count()
    }

    /// Returns the number of worker threads that are currently busy executing a job.
    ///
    /// # Returns
    /// The number of busy worker threads.
    pub fn busy_threads(&self) -> usize {
        self.workers.iter().filter(|w| w.status().is_busy()).count()
    }

    /// Returns the number of worker threads that are currently waiting for a job.
    ///
    /// # Returns
    /// The number of waiting worker threads.
    pub fn waiting_threads(&self) -> usize {
        self.workers
            .iter()
            .filter(|w| w.status().is_waiting())
            .count()
    }

    /// Returns the number of jobs currently in the queue waiting to be executed.
    ///
    /// # Returns
    /// The size of the job queue.
    pub fn job_queue(&self) -> usize {
        self.sent_jobs() - self.received_jobs()
    }

    /// Returns the total number of jobs that have been sent to worker threads.
    ///
    /// # Returns
    /// The number of sent jobs.
    pub fn sent_jobs(&self) -> usize {
        let mut sent: usize = 0;
        for job_channel in self.channels.iter() {
            sent += job_channel.sent();
        }
        sent
    }

    /// Returns the total number of jobs that have been received by worker threads.
    ///
    /// # Returns
    /// The number of received jobs.
    pub fn received_jobs(&self) -> usize {
        let mut received: usize = 0;
        for worker in self.workers.iter() {
            received += worker.status().received();
        }
        received
    }

    /// Returns the total number of jobs that have been concluded by worker threads.
    ///
    /// # Returns
    /// The number of concluded jobs.
    pub fn concluded_jobs(&self) -> usize {
        let mut concluded: usize = 0;
        for worker in self.workers.iter() {
            concluded += worker.status().concluded();
        }
        concluded
    }
}

impl<F, T> ThreadManagerCore<F, T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    fn start_workers(&self, st: usize, en: usize) {
        for worker in self.workers[st..en].iter() {
            worker.start();
        }
    }

    fn join_workers(&self, st: usize, en: usize) {
        for worker in self.workers[st..en].iter() {
            worker.join();
        }
    }

    fn clear_channels(&self, st: usize, en: usize) {
        for job_channel in self.channels[st..en].iter() {
            job_channel.clear();
        }
    }

    fn set_termination_workers(&self, st: usize, en: usize) {
        for worker in self.workers[st..en].iter() {
            worker.set_termination(true);
        }
    }

    fn send_release_workers(&self, st: usize, en: usize) {
        for worker in self.workers[st..en].iter() {
            worker.send_release();
        }
    }
}

impl<F, T> Drop for ThreadManagerCore<F, T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    fn drop(&mut self) {
        self.terminate_all();
    }
}

/// A dynamic dispatch version of `ThreadManagerCore` for managing threads that execute functions
/// returning a specific type `T`.
///
/// # Type Parameters
/// - `T`: The type of the value returned by the functions executed by the threads.
pub struct ThreadManager<T>
where
    T: Send + 'static,
{
    pub(crate) manager: ThreadManagerCore<FnType<T>, T>,
}

impl<T> ThreadManager<T>
where
    T: Send + 'static,
{
    /// Creates a new instance of `ThreadManagerCore` where all worker threads share one channel.
    /// Similar to calling new_asymmetric(n, n).
    /// But, unlike `new_asymmetric`, it can be resized to any size.
    ///
    /// # Arguments
    /// - `size`: The number of worker threads to create.
    ///
    /// # Returns
    /// A new instance of `ThreadManager` with a shared channel.
    pub fn new(size: usize) -> Self {
        let manager: ThreadManagerCore<FnType<T>, T> = ThreadManagerCore::new(size);
        Self { manager }
    }

    /// Creates a new instance of `ThreadManager` with a specified number of worker threads
    /// and a specific workers-per-channel ratio.
    ///
    /// # Arguments
    /// - `size`: The number of worker threads to create.
    /// - `wpc`: The number of workers per channel.
    ///
    /// # Returns
    /// A new instance of `ThreadManager` with the specified configuration.
    pub fn new_asymmetric(size: usize, wpc: usize) -> Self {
        let manager: ThreadManagerCore<FnType<T>, T> = ThreadManagerCore::new_asymmetric(size, wpc);
        Self { manager }
    }

    /// Executes a given function by sending it to an available worker thread.
    ///
    /// # Type Parameters
    /// - `F`: The type of the function to execute.
    ///
    /// # Arguments
    /// - `function`: The function to be executed by the worker thread.
    pub fn execute<F>(&self, function: F)
    where
        F: FnOnce() -> T + Send + 'static,
    {
        self.manager.execute(Box::new(function))
    }

    /// Runs jobs that can borrow local data, and returns their results.
    /// Blocks until every job is done. Results can arrive in any order.
    ///
    /// ## Note
    /// Results that were not collected before the scope are returned as well.
    /// Jobs that panic are skipped, the same as in `yield_results`.
    ///
    /// ## Arguments
    /// - `function`: Receives the `Scope` that is used to execute the jobs.
    ///
    /// ## Returns
    /// A vector containing the results of the jobs.
    ///
    /// ## Example
    /// ```
    /// use thread_manager::ThreadManager;
    ///
    /// let manager: ThreadManager<i32> = ThreadManager::new(4);
    /// let numbers: Vec<i32> = (1..=100).collect();
    ///
    /// // Each job borrows its own part of `numbers`.
    /// let sums: Vec<i32> = manager.scope(|manager| {
    ///     for chunk in numbers.chunks(25) {
    ///         manager.execute(move || chunk.iter().sum());
    ///     }
    /// });
    ///
    /// // Every job is done here, and `numbers` can still be used.
    /// ```
    pub fn scope<'env, F>(&self, function: F) -> Vec<T>
    where
        F: for<'scope> FnOnce(&'scope Scope<'scope, 'env, T>),
    {
        let scope: Scope<'_, 'env, T> = Scope::new(self);
        let outcome = catch_unwind(AssertUnwindSafe(|| function(&scope)));

        // Has to wait even if the function panicked, because jobs may still use its data.
        let results: Vec<T> = self.yield_results().collect();

        if let Err(panic) = outcome {
            resume_unwind(panic);
        }
        results
    }

    /// Resizes the pool of worker threads.
    ///
    /// # Arguments
    /// - `size`: The new size of the worker pool.
    pub fn resize(&mut self, size: usize) {
        self.manager.resize(size)
    }

    /// Stops the extra threads left over after shrinking, if they have no jobs left.
    /// Threads that still have jobs are skipped, so this never waits for a job.
    pub fn release_idle(&self) {
        self.manager.release_idle()
    }

    /// Joins all worker threads, effectively blocking the current thread until all worker threads have completed their execution.
    ///
    /// # Note
    /// This method will block the current thread until all worker threads have finished processing their jobs.
    pub fn join(&self) {
        self.manager.join();
    }

    /// Terminates all worker threads gracefully.
    ///
    /// # Note
    /// This method will block until the currently executing job among threads is completed.
    pub fn terminate_all(&self) {
        self.manager.terminate_all()
    }

    /// Provides the job distribution across the worker threads.
    ///
    /// # Returns
    /// A vector containing the count of jobs executed by each worker thread.
    pub fn job_distribution(&self) -> Vec<usize> {
        self.manager.job_distribution()
    }

    /// Checks if all jobs have been finished.
    ///
    /// # Returns
    /// `true` if all jobs are finished, `false` otherwise.
    pub fn has_finished(&self) -> bool {
        self.manager.has_finished()
    }

    /// Retrieves an iterator over the results of completed jobs.
    ///
    /// # Returns
    /// An iterator (`ResultIter`) over the results of the jobs that have been completed.
    pub fn results<'a>(&'a self) -> ResultIter<'a, T> {
        self.manager.results()
    }

    /// Retrieves an iterator that yields results as they become available.
    ///
    /// # Returns
    /// An iterator (`YieldResultIter`) that yields results from worker threads.
    /// This method blocks for each result until the job queue is complete.
    pub fn yield_results<'a>(&'a self) -> YieldResultIter<'a, FnType<T>, T> {
        self.manager.yield_results()
    }

    /// Returns the number of active worker threads (both busy and waiting).
    ///
    /// # Returns
    /// The total number of active worker threads.
    pub fn active_threads(&self) -> usize {
        self.manager.active_threads()
    }

    /// Returns the number of worker threads that are currently busy executing a job.
    ///
    /// # Returns
    /// The number of busy worker threads.
    pub fn busy_threads(&self) -> usize {
        self.manager.busy_threads()
    }

    /// Returns the number of worker threads that are currently waiting for a job.
    ///
    /// # Returns
    /// The number of waiting worker threads.
    pub fn waiting_threads(&self) -> usize {
        self.manager.waiting_threads()
    }

    /// Returns the number of jobs currently in the queue waiting to be executed.
    ///
    /// # Returns
    /// The size of the job queue.
    pub fn job_queue(&self) -> usize {
        self.manager.job_queue()
    }

    /// Returns the total number of jobs that have been sent to worker threads.
    ///
    /// # Returns
    /// The number of sent jobs.
    pub fn sent_jobs(&self) -> usize {
        self.manager.sent_jobs()
    }

    /// Returns the total number of jobs that have been received by worker threads.
    ///
    /// # Returns
    /// The number of received jobs.
    pub fn received_jobs(&self) -> usize {
        self.manager.received_jobs()
    }

    /// Returns the total number of jobs that have been concluded by worker threads.
    ///
    /// # Returns
    /// The number of concluded jobs.
    pub fn concluded_jobs(&self) -> usize {
        self.manager.concluded_jobs()
    }
}
