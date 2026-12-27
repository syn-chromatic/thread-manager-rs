use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};
use thread_manager::ThreadManager;

fn next(s: &mut u64) -> usize {
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    (*s >> 11) as usize
}

/// Runs random operations and checks the counts after each one.
/// Set SECS for a longer run, or SEED to try different sequences.
fn run(seed: u64, wpc: usize) {
    let mut s = seed.wrapping_mul(0x9E3779B97F4A7C15) | 1;
    let ran = Arc::new(AtomicUsize::new(0));
    let mul = wpc.max(1);
    let start = (1 + next(&mut s) % 6) * mul;
    let mut m: ThreadManager<usize> = if wpc == 0 {
        ThreadManager::new(start)
    } else {
        ThreadManager::new_asymmetric(start, wpc)
    };
    let mut log = vec![format!("start {start} wpc {wpc}")];
    let (mut sent, mut good, mut taken, mut discarded) = (0usize, 0usize, 0usize, false);
    let slow = next(&mut s) % 3 == 0;
    for _ in 0..40 {
        match next(&mut s) % 12 {
            0..=4 => {
                let n = next(&mut s) % 12;
                log.push(format!("exec {n}"));
                for _ in 0..n {
                    let bad = next(&mut s) % 9 == 0;
                    let us = if slow { next(&mut s) % 300 } else { 0 };
                    let r = ran.clone();
                    m.execute(move || {
                        if us > 0 {
                            thread::sleep(Duration::from_micros(us as u64));
                        }
                        r.fetch_add(1, Ordering::SeqCst);
                        if bad {
                            panic!()
                        }
                        1
                    });
                    sent += 1;
                    if !bad {
                        good += 1
                    }
                }
            }
            5..=7 => {
                let n = (1 + next(&mut s) % 9) * mul;
                log.push(format!("resize {n}"));
                m.resize(n);
            }
            8 => {
                log.push("join".into());
                m.join();
                assert_eq!(m.active_threads(), 0, "active after join {log:?}");
                assert!(m.has_finished(), "{log:?}");
            }
            9 => {
                log.push("yield".into());
                taken += m.yield_results().count();
                if !discarded {
                    assert_eq!(taken, good, "yield {log:?}");
                }
                assert!(m.has_finished());
            }
            10 => {
                log.push("results".into());
                taken += m.results().count();
            }
            _ => {
                if next(&mut s) % 3 == 0 {
                    log.push("terminate".into());
                    m.terminate_all();
                    discarded = true;
                    assert_eq!(m.active_threads(), 0);
                    assert!(m.has_finished());
                } else {
                    log.push("release".into());
                    m.release_idle();
                }
            }
        }
        assert!(m.job_queue() <= sent, "queue underflow {log:?}");
    }
    taken += m.yield_results().count();
    if !discarded {
        assert_eq!(taken, good, "end {log:?}");
        assert_eq!(ran.load(Ordering::SeqCst), sent, "ran {log:?}");
        assert_eq!(m.concluded_jobs(), sent);
    }
    assert_eq!(
        m.sent_jobs(),
        ran.load(Ordering::SeqCst),
        "sent=ran {log:?}"
    );
    assert_eq!(
        m.job_distribution().iter().sum::<usize>(),
        ran.load(Ordering::SeqCst),
        "dist {log:?}"
    );
    assert_eq!(m.job_queue(), 0);
    // new batch must still work, then settle
    for _ in 0..30 {
        m.execute(|| 1);
    }
    assert_eq!(m.yield_results().count(), 30, "after {log:?}");
    m.join();
    assert_eq!(
        (m.active_threads(), m.busy_threads(), m.waiting_threads()),
        (0, 0, 0),
        "{log:?}"
    );
}

#[test]
fn fuzz() {
    std::panic::set_hook(Box::new(|i| {
        let t = i.to_string();
        if t.contains("explicit panic") {
            return;
        }
        eprintln!("{t}");
    }));
    let secs: u64 = std::env::var("SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(5);
    let base: u64 = std::env::var("SEED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let t = Instant::now();
    let mut n = 0u64;
    while t.elapsed().as_secs() < secs {
        for wpc in [0, 1, 2, 3] {
            let seed = base * 1_000_000 + n;
            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                run(seed, wpc);
                let _ = tx.send(());
            });
            if let Err(e) = rx.recv_timeout(Duration::from_secs(10)) {
                panic!("seed {seed} wpc {wpc}: {e:?} (Timeout = hang)");
            }
        }
        n += 1;
    }
    println!("{} random runs ok", n * 4);
}
