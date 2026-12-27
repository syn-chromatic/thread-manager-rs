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
        .recv_timeout(Duration::from_secs(30))
        .expect("Hung or panicked");
}

/// Panicking jobs give no result, and every other job still runs.
#[test]
fn panic_test() {
    std::panic::set_hook(Box::new(|_| {}));
    with_timeout(|| {
        for round in 0..2_000 {
            for wpc in [1, 2, 4] {
                let manager: ThreadManager<usize> = ThreadManager::new_asymmetric(4, wpc);
                for idx in 0..20 {
                    manager.execute(move || {
                        if idx % 3 == round % 3 || idx == 19 {
                            panic!("Job {} failed", idx);
                        }
                        idx
                    });
                }
                let expected: usize = (0..19).filter(|idx| idx % 3 != round % 3).count();
                assert_eq!(manager.yield_results().count(), expected);
                assert!(manager.has_finished());
                assert_eq!(manager.active_threads(), 4);
                assert_eq!(manager.job_queue(), 0);

                manager.execute(|| 1);
                manager.execute(|| panic!());
                manager.join();
                assert_eq!(manager.results().count(), 1);
            }
        }
    });
}
