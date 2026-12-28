use std::panic::catch_unwind;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::thread::sleep;
use std::time::Duration;

use thread_manager::ThreadManager;

/// Jobs can only run once, so they can give away what they own.
#[test]
fn fn_once_test() {
    let manager: ThreadManager<Vec<i32>> = ThreadManager::new(2);
    let data: Vec<i32> = vec![1, 2, 3];
    manager.execute(move || data);

    let results: Vec<Vec<i32>> = manager.yield_results().collect();
    assert_eq!(results, vec![vec![1, 2, 3]]);
}

/// Jobs can read local data and return results.
#[test]
fn scope_results_test() {
    for wpc in [1, 2, 4] {
        let manager: ThreadManager<usize> = ThreadManager::new_asymmetric(4, wpc);
        let numbers: Vec<usize> = (0..100).collect();

        for _ in 0..1_000 {
            let results: Vec<usize> = manager.scope(|scope| {
                for chunk in numbers.chunks(7) {
                    scope.execute(move || chunk.iter().sum());
                }
            });
            assert_eq!(results.len(), 15);
            assert_eq!(results.iter().sum::<usize>(), 4950);
        }
    }
}

/// Jobs can change local data, and all changes are done when the scope returns.
#[test]
fn scope_change_test() {
    let manager: ThreadManager<()> = ThreadManager::new(4);
    for _ in 0..1_000 {
        let mut numbers: Vec<i32> = vec![1; 100];
        manager.scope(|scope| {
            for chunk in numbers.chunks_mut(7) {
                scope.execute(move || {
                    for number in chunk {
                        *number += 1;
                    }
                });
            }
        });
        assert_eq!(numbers, vec![2; 100]);
    }
}

/// A job that panics gives no result, and the scope still waits for the others.
#[test]
fn scope_job_panic_test() {
    let manager: ThreadManager<usize> = ThreadManager::new(4);
    let finished: AtomicUsize = AtomicUsize::new(0);

    let results: Vec<usize> = manager.scope(|scope| {
        for idx in 0..20 {
            let finished: &AtomicUsize = &finished;
            scope.execute(move || {
                if idx % 2 == 0 {
                    panic!("Job {} failed", idx);
                }
                sleep(Duration::from_millis(1));
                finished.fetch_add(1, Ordering::Relaxed);
                idx
            });
        }
    });
    assert_eq!(results.len(), 10);
    assert_eq!(finished.load(Ordering::Relaxed), 10);
}

/// If the scope itself panics, it still waits for its jobs before the panic goes on.
#[test]
fn scope_panic_test() {
    let manager: ThreadManager<()> = ThreadManager::new(4);
    let finished: AtomicUsize = AtomicUsize::new(0);

    let outcome = catch_unwind(AssertUnwindSafe(|| {
        manager.scope(|scope| {
            for _ in 0..20 {
                scope.execute(|| {
                    sleep(Duration::from_millis(5));
                    finished.fetch_add(1, Ordering::Relaxed);
                });
            }
            panic!("Scope failed");
        })
    }));
    assert!(outcome.is_err());
    assert_eq!(finished.load(Ordering::Relaxed), 20);
}
