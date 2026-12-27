use std::sync::mpsc;
use std::thread;
use std::thread::sleep;
use std::time::Duration;
use std::time::Instant;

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
        .expect("Hung or panicked");
}

/// Resizes to any size while jobs are running, without losing a job.
#[test]
fn shared_resize_stress_test() {
    with_timeout(|| {
        let mut manager: ThreadManager<usize> = ThreadManager::new(4);
        let sizes: [usize; 9] = [7, 1, 5, 16, 3, 2, 11, 1, 6];
        let mut sent: usize = 0;
        let mut received: usize = 0;
        for round in 0..20_000 {
            manager.resize(sizes[round % sizes.len()]);
            for idx in 0..round % 7 {
                manager.execute(move || idx);
                sent += 1;
            }
            if round % 50 == 0 {
                received += manager.yield_results().count();
                assert_eq!(received, sent);
            }
            if round % 1_000 == 0 {
                manager.join();
            }
        }
        received += manager.yield_results().count();
        assert_eq!(received, sent);
    });
}

/// Resizing never waits, and the number of running jobs follows the size.
#[test]
fn shared_resize_test() {
    with_timeout(|| {
        let mut manager: ThreadManager<()> = ThreadManager::new(8);
        for _ in 0..200 {
            manager.execute(|| sleep(Duration::from_millis(20)));
        }
        for size in [3, 8, 5, 12, 2] {
            let now: Instant = Instant::now();
            manager.resize(size);
            assert!(now.elapsed() < Duration::from_millis(15));
            sleep(Duration::from_millis(60));
            assert_eq!(manager.busy_threads(), size);
            assert_eq!(manager.active_threads(), size);
        }
        manager.resize(12);
        assert_eq!(manager.yield_results().count(), 200);
        manager.terminate_all();
        assert_eq!(manager.active_threads(), 0);
    });
}

/// Extra workers that are asleep stop once new jobs arrive.
#[test]
fn shared_idle_shrink_test() {
    with_timeout(|| {
        let mut manager: ThreadManager<()> = ThreadManager::new(8);
        sleep(Duration::from_millis(20));
        manager.resize(3);
        for _ in 0..100 {
            manager.execute(|| sleep(Duration::from_millis(2)));
        }
        assert_eq!(manager.yield_results().count(), 100);
        sleep(Duration::from_millis(20));
        assert_eq!(manager.active_threads(), 3);
    });
}

/// After `join`, only workers that get a job start again. Shrinking must not
/// stop those and leave the remaining jobs without a worker.
#[test]
fn shared_shrink_after_join_test() {
    with_timeout(|| {
        for before in 0..8 {
            for size in 1..8 {
                let mut manager: ThreadManager<usize> = ThreadManager::new(8);
                for idx in 0..before {
                    manager.execute(move || idx);
                }
                manager.join();
                assert_eq!(manager.yield_results().count(), before);

                for idx in 0..3 {
                    manager.execute(move || {
                        sleep(Duration::from_millis(1));
                        idx
                    });
                }
                for idx in 0..20 {
                    manager.execute(move || idx);
                    if idx == 0 {
                        manager.resize(size);
                    }
                }
                assert_eq!(manager.yield_results().count(), 23);

                manager.join();
                manager.resize(8);
                for idx in 0..2 {
                    manager.execute(move || {
                        sleep(Duration::from_millis(1));
                        idx
                    });
                    manager.execute(move || idx);
                }
                manager.resize(size);
                assert_eq!(manager.yield_results().count(), 4);
            }
        }
    });
}
