use std::thread::sleep;
use std::time::Duration;

use thread_manager::ThreadManager;

/// Checks every counter while jobs run, after they finish, and after terminating.
#[test]
fn status_test() {
    for wpc in [1, 2, 4] {
        let manager: ThreadManager<usize> = ThreadManager::new_asymmetric(4, wpc);
        for idx in 0..40 {
            manager.execute(move || {
                sleep(Duration::from_millis(20));
                idx
            });
        }
        sleep(Duration::from_millis(10));
        assert_eq!(manager.active_threads(), 4);
        assert_eq!(manager.busy_threads(), 4);
        assert_eq!(manager.waiting_threads(), 0);
        assert_eq!(manager.sent_jobs(), 40);
        assert_eq!(manager.job_queue() + manager.received_jobs(), 40);
        assert!(!manager.has_finished());

        while !manager.has_finished() {}
        assert_eq!(manager.results().count(), 40);
        assert_eq!(manager.yield_results().count(), 0);
        assert_eq!(manager.busy_threads(), 0);
        assert_eq!(manager.waiting_threads(), 4);
        assert_eq!(manager.job_queue(), 0);
        assert_eq!(manager.concluded_jobs(), 40);

        for idx in 0..40 {
            manager.execute(move || {
                sleep(Duration::from_millis(5));
                idx
            });
        }
        manager.terminate_all();
        assert_eq!(manager.active_threads(), 0);
        assert!(manager.has_finished());
        let left: usize = manager.concluded_jobs() - 40;
        assert_eq!(manager.yield_results().count(), left);
    }
}
