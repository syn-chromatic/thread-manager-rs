use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use thread_manager::ThreadManager;

/// Fails instead of blocking forever if `function` hangs.
fn with_timeout<F: FnOnce() + Send + 'static>(function: F) {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        function();
        let _ = sender.send(());
    });
    receiver
        .recv_timeout(Duration::from_secs(60))
        .expect("yield_results hung or panicked");
}

#[test]
fn yield_never_hangs() {
    with_timeout(|| {
        for round in 0..20_000 {
            let wpc: usize = 1 + round % 2;
            let manager = ThreadManager::<usize>::new_asymmetric(2, wpc);
            for idx in 0..5 {
                manager.execute(move || idx);
            }
            assert_eq!(manager.yield_results().count(), 5);
        }
    });
}

#[test]
fn yield_after_terminate() {
    with_timeout(|| {
        let manager = ThreadManager::<usize>::new(2);
        for idx in 0..100 {
            manager.execute(move || {
                thread::sleep(Duration::from_millis(1));
                idx
            });
        }
        manager.terminate_all();
        assert!(manager.yield_results().count() <= 100);
    });
}

#[test]
fn yield_with_jobs_added_while_iterating() {
    with_timeout(|| {
        let manager = ThreadManager::<usize>::new(2);
        manager.execute(|| 0);
        let mut count: usize = 0;
        for result in manager.yield_results() {
            count += 1;
            if result < 9 {
                manager.execute(move || result + 1);
            }
        }
        assert_eq!(count, 10);
    });
}
