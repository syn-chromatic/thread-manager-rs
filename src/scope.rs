use std::marker::PhantomData;
use std::mem::transmute;

use crate::manager::FnType;
use crate::manager::ThreadManager;

/// Lets jobs borrow data from outside of the scope.
/// Created by `ThreadManager::scope`.
pub struct Scope<'scope, 'env: 'scope, T>
where
    T: Send + 'static,
{
    manager: &'scope ThreadManager<T>,
    scope: PhantomData<&'scope mut &'scope ()>,
    env: PhantomData<&'env mut &'env ()>,
}

impl<'scope, 'env, T> Scope<'scope, 'env, T>
where
    T: Send + 'static,
{
    pub(crate) fn new(manager: &'scope ThreadManager<T>) -> Self {
        Self {
            manager,
            scope: PhantomData,
            env: PhantomData,
        }
    }

    /// Executes a function that can borrow data from outside of the scope.
    ///
    /// # Arguments
    /// - `function`: The function to be executed by the worker thread.
    pub fn execute<F>(&'scope self, function: F)
    where
        F: FnOnce() -> T + Send + 'scope,
    {
        let job: Box<dyn FnOnce() -> T + Send + 'scope> = Box::new(function);

        let job: FnType<T> =
            unsafe { transmute::<Box<dyn FnOnce() -> T + Send + 'scope>, FnType<T>>(job) };
        self.manager.manager.execute(job);
    }
}
