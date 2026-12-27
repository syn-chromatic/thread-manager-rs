use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::Hash;
use std::hash::Hasher;
use std::hint::black_box;
use std::thread::available_parallelism;
use std::time::Duration;
use std::time::Instant;

use crossbeam_channel::unbounded;
use rayon::prelude::*;
use rayon::ThreadPool;
use rayon::ThreadPoolBuilder;

use thread_manager::ThreadManager;

type Job = fn(usize) -> u64;

/// Rounds per measurement. The order rotates every round, so with a multiple of
/// three each library runs first, second and last equally often.
const ROUNDS: usize = 9;

struct Workload {
    name: &'static str,
    jobs: usize,
    /// Jobs submitted before waiting for their results.
    batch: usize,
    job: Job,
}

const WORKLOADS: [Workload; 18] = [
    Workload {
        name: "Add two numbers",
        jobs: 200_000,
        batch: 200_000,
        job: add_numbers,
    },
    Workload {
        name: "Loop 20 times",
        jobs: 200_000,
        batch: 200_000,
        job: short_loop,
    },
    Workload {
        name: "Parse a number",
        jobs: 200_000,
        batch: 200_000,
        job: parse_number,
    },
    Workload {
        name: "Binary search",
        jobs: 200_000,
        batch: 200_000,
        job: binary_search,
    },
    Workload {
        name: "Hash text",
        jobs: 100_000,
        batch: 100_000,
        job: hash_text,
    },
    Workload {
        name: "Sort 32 numbers",
        jobs: 100_000,
        batch: 100_000,
        job: sort_small,
    },
    Workload {
        name: "Build text",
        jobs: 100_000,
        batch: 100_000,
        job: build_text,
    },
    Workload {
        name: "Tiny jobs mixed",
        jobs: 200_000,
        batch: 200_000,
        job: tiny_mixed,
    },
    Workload {
        name: "Tiny jobs, bursts of 32",
        jobs: 32_000,
        batch: 32,
        job: tiny_mixed,
    },
    Workload {
        name: "Loop 2000 times",
        jobs: 50_000,
        batch: 50_000,
        job: medium_loop,
    },
    Workload {
        name: "Count words",
        jobs: 20_000,
        batch: 20_000,
        job: count_words,
    },
    Workload {
        name: "Find primes (uneven)",
        jobs: 10_000,
        batch: 10_000,
        job: find_primes,
    },
    Workload {
        name: "Edit distance",
        jobs: 1_000,
        batch: 1_000,
        job: edit_distance,
    },
    Workload {
        name: "Multiply 48x48 matrices",
        jobs: 1_500,
        batch: 1_500,
        job: multiply_matrices,
    },
    Workload {
        name: "Mandelbrot rows (uneven)",
        jobs: 1_000,
        batch: 1_000,
        job: mandelbrot_row,
    },
    Workload {
        name: "Sort 20000 numbers",
        jobs: 300,
        batch: 300,
        job: sort_large,
    },
    Workload {
        name: "All sizes mixed",
        jobs: 2_000,
        batch: 2_000,
        job: mixed,
    },
    Workload {
        name: "All sizes, bursts of 64",
        jobs: 1_600,
        batch: 64,
        job: mixed,
    },
];

/// Jobs from a single addition up to a few hundred microseconds.
///
/// - Every library keeps the same pool for the whole benchmark
/// - The order in which they run rotates every round
/// - Every library hands back all results, which are checked
#[test]
fn real_bench() {
    let cores: usize = available_parallelism().map_or(1, |cores| cores.get());
    let mut threads: Vec<usize> = vec![cores / 4, cores / 2, cores];
    threads.retain(|count| *count > 0);
    threads.dedup();

    println!("Logical cores: {} | Rounds: {}", cores, ROUNDS);
    println!("Speedup over a single thread, higher is better (ns/job in brackets)");
    println!("The last column is the lead of `new` over `rayon spawn`");

    let mut leads: Vec<(usize, f64, f64)> = Vec::new();

    for workload in WORKLOADS.iter() {
        let expected: u64 = run_single(workload);
        let mut times: Vec<Duration> = (0..ROUNDS)
            .map(|_| measure(expected, || run_single(workload)))
            .collect();
        let single: Duration = median(&mut times);

        println!(
            "\n[{}] single thread: {:.0}ns/job",
            workload.name,
            nanos(single, workload.jobs)
        );
        println!(
            "{:>7} {:>17} {:>17} {:>17} {:>8}",
            "threads", "new", "rayon spawn", "rayon par_iter", "lead"
        );

        for count in threads.iter().copied() {
            let results: [Duration; 3] = compare(workload, count, expected);

            print!("{:>7}", count);
            for elapsed in results {
                let speedup: f64 = ratio(single, elapsed);
                let time: f64 = nanos(elapsed, workload.jobs);
                print!(" {:>17}", format!("{:.2}x ({:.0})", speedup, time));
            }

            let over_spawn: f64 = ratio(results[1], results[0]);
            let over_iter: f64 = ratio(results[2], results[0]);
            println!(" {:>8}", format!("{:+.0}%", (over_spawn - 1.0) * 100.0));
            leads.push((count, over_spawn, over_iter));
        }
    }

    println!("\n[SUMMARY] average lead of `new` over all workloads");
    for count in threads.iter().copied() {
        let spawn: Vec<f64> = leads.iter().filter(|l| l.0 == count).map(|l| l.1).collect();
        let iter: Vec<f64> = leads.iter().filter(|l| l.0 == count).map(|l| l.2).collect();
        println!(
            "{:>3} threads | rayon spawn: {:+.0}% ({} of {} faster) | rayon par_iter: {:+.0}% ({} of {} faster)",
            count,
            (geometric_mean(&spawn) - 1.0) * 100.0,
            spawn.iter().filter(|lead| **lead > 1.0).count(),
            spawn.len(),
            (geometric_mean(&iter) - 1.0) * 100.0,
            iter.iter().filter(|lead| **lead > 1.0).count(),
            iter.len(),
        );
    }
}

fn compare(workload: &Workload, count: usize, expected: u64) -> [Duration; 3] {
    let manager: ThreadManager<u64> = ThreadManager::new(count);
    let pool: ThreadPool = ThreadPoolBuilder::new()
        .num_threads(count)
        .build()
        .expect("Failed to build Rayon pool");

    let run = |library: usize| match library {
        0 => run_manager(&manager, workload),
        1 => run_rayon_spawn(&pool, workload),
        _ => run_rayon_iter(&pool, workload),
    };

    // One round each without measuring, so every pool starts warm.
    for library in 0..3 {
        black_box(run(library));
    }

    let mut times: [Vec<Duration>; 3] = Default::default();
    for round in 0..ROUNDS {
        for step in 0..3 {
            let library: usize = (round + step) % 3;
            times[library].push(measure(expected, || run(library)));
        }
    }
    times.map(|mut times| median(&mut times))
}

fn batches(workload: &Workload) -> impl Iterator<Item = std::ops::Range<usize>> {
    let jobs: usize = workload.jobs;
    let batch: usize = workload.batch;
    (0..jobs)
        .step_by(batch)
        .map(move |start| start..(start + batch).min(jobs))
}

fn run_single(workload: &Workload) -> u64 {
    let job: Job = black_box(workload.job);
    (0..workload.jobs).fold(0, |sum, idx| sum.wrapping_add(job(idx)))
}

fn run_manager(manager: &ThreadManager<u64>, workload: &Workload) -> u64 {
    let job: Job = black_box(workload.job);
    let mut total: u64 = 0;
    for batch in batches(workload) {
        for idx in batch {
            manager.execute(move || job(idx));
        }
        total = manager.yield_results().fold(total, u64::wrapping_add);
    }
    total
}

/// Rayon's `spawn` returns nothing, so results come back through a channel.
fn run_rayon_spawn(pool: &ThreadPool, workload: &Workload) -> u64 {
    let job: Job = black_box(workload.job);
    let (sender, receiver) = unbounded::<u64>();
    let sender = &sender;
    let mut total: u64 = 0;
    for batch in batches(workload) {
        let count: usize = batch.len();
        pool.in_place_scope(|scope| {
            for idx in batch {
                scope.spawn(move |_| {
                    let _ = sender.send(job(idx));
                });
            }
            // Takes results as they finish, like `yield_results` does.
            total = receiver.iter().take(count).fold(total, u64::wrapping_add);
        });
    }
    total
}

fn run_rayon_iter(pool: &ThreadPool, workload: &Workload) -> u64 {
    let job: Job = black_box(workload.job);
    let mut total: u64 = 0;
    for batch in batches(workload) {
        let results: Vec<u64> = pool.install(|| batch.into_par_iter().map(job).collect());
        total = results.into_iter().fold(total, u64::wrapping_add);
    }
    total
}

fn measure<M>(expected: u64, run: M) -> Duration
where
    M: Fn() -> u64,
{
    let now: Instant = Instant::now();
    let result: u64 = run();
    let elapsed: Duration = now.elapsed();
    assert_eq!(result, expected, "Lost or wrong results");
    elapsed
}

fn median(times: &mut Vec<Duration>) -> Duration {
    times.sort();
    times[times.len() / 2]
}

fn nanos(elapsed: Duration, jobs: usize) -> f64 {
    elapsed.as_secs_f64() * 1_000_000_000.0 / jobs as f64
}

fn ratio(left: Duration, right: Duration) -> f64 {
    left.as_secs_f64() / right.as_secs_f64()
}

fn geometric_mean(values: &[f64]) -> f64 {
    let sum: f64 = values.iter().map(|value| value.ln()).sum();
    (sum / values.len() as f64).exp()
}

/// Small random number generator, so each job gets different data.
fn next(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

/// Scrambles the index, so neighbouring jobs get unrelated random data.
fn seed(idx: usize) -> u64 {
    (idx as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

fn mixed(idx: usize) -> u64 {
    match (seed(idx) >> 32) % 8 {
        0 => hash_text(idx),
        1 => sort_small(idx),
        2 => count_words(idx),
        3 => find_primes(idx),
        4 => edit_distance(idx),
        5 => multiply_matrices(idx),
        6 => mandelbrot_row(idx % 1_000),
        _ => sort_large(idx),
    }
}

fn add_numbers(idx: usize) -> u64 {
    black_box(idx as u64) + 1
}

fn spin(rounds: u64, idx: usize) -> u64 {
    let mut value: u64 = idx as u64;
    for round in 0..rounds {
        value = black_box(value.wrapping_mul(31).wrapping_add(round));
    }
    value
}

fn short_loop(idx: usize) -> u64 {
    spin(20, idx)
}

fn medium_loop(idx: usize) -> u64 {
    spin(2_000, idx)
}

fn parse_number(idx: usize) -> u64 {
    const NUMBERS: [&str; 4] = ["1234567", "42", "998877665544", "31415926"];
    let number: &str = black_box(NUMBERS[idx % 4]);
    number.parse::<u64>().unwrap_or(0)
}

fn binary_search(idx: usize) -> u64 {
    static PRIMES: [u64; 16] = [2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37, 41, 43, 47, 53];
    let target: u64 = black_box(seed(idx) % 60);
    match PRIMES.binary_search(&target) {
        Ok(position) => position as u64,
        Err(position) => 100 + position as u64,
    }
}

fn build_text(idx: usize) -> u64 {
    let mut text: String = String::new();
    for part in 0..4 {
        text.push_str("item-");
        text.push_str(&(idx + part).to_string());
        text.push(';');
    }
    text.to_uppercase().matches("ITEM-1").count() as u64 + text.len() as u64
}

fn tiny_mixed(idx: usize) -> u64 {
    match (seed(idx) >> 32) % 7 {
        0 => add_numbers(idx),
        1 => short_loop(idx),
        2 => parse_number(idx),
        3 => binary_search(idx),
        4 => hash_text(idx),
        5 => sort_small(idx),
        _ => build_text(idx),
    }
}

fn hash_text(idx: usize) -> u64 {
    let mut hasher: DefaultHasher = DefaultHasher::new();
    for part in 0..8 {
        "the quick brown fox jumps over the lazy dog".hash(&mut hasher);
        (idx + part).hash(&mut hasher);
    }
    hasher.finish()
}

fn sort_small(idx: usize) -> u64 {
    let mut seed: u64 = seed(idx);
    let mut numbers: [u64; 32] = [0; 32];
    for number in numbers.iter_mut() {
        *number = next(&mut seed) % 10_000;
    }
    numbers.sort_unstable();
    numbers[8] + numbers[16] * 3 + numbers[24] * 7
}

fn count_words(idx: usize) -> u64 {
    const WORDS: [&str; 8] = [
        "thread", "pool", "worker", "queue", "job", "result", "channel", "rust",
    ];
    let mut seed: u64 = seed(idx);
    let mut text: String = String::new();
    for _ in 0..100 {
        text.push_str(WORDS[(next(&mut seed) % 8) as usize]);
        text.push(' ');
    }

    let mut counts: HashMap<&str, u64> = HashMap::new();
    for word in text.split_whitespace() {
        *counts.entry(word).or_insert(0) += 1;
    }
    WORDS
        .iter()
        .enumerate()
        .map(|(position, word)| counts.get(word).unwrap_or(&0) * (position as u64 + 1))
        .sum()
}

/// Some jobs check up to 20 times more numbers than others.
fn find_primes(idx: usize) -> u64 {
    let start: u64 = 100_000 + idx as u64;
    let length: u64 = 5 + seed(idx) % 95;
    (start..start + length)
        .filter(|number| {
            (2..)
                .take_while(|d| d * d <= *number)
                .all(|d| number % d != 0)
        })
        .sum()
}

fn edit_distance(idx: usize) -> u64 {
    let mut seed: u64 = seed(idx);
    let left: Vec<u64> = (0..150).map(|_| next(&mut seed) % 4).collect();
    let right: Vec<u64> = (0..150).map(|_| next(&mut seed) % 4).collect();

    let mut previous: Vec<u64> = (0..=right.len() as u64).collect();
    for (row, a) in left.iter().enumerate() {
        let mut current: Vec<u64> = vec![row as u64 + 1; right.len() + 1];
        for (column, b) in right.iter().enumerate() {
            let replace: u64 = previous[column] + u64::from(a != b);
            let shift: u64 = previous[column + 1].min(current[column]) + 1;
            current[column + 1] = replace.min(shift);
        }
        previous = current;
    }
    previous[right.len()]
}

fn multiply_matrices(idx: usize) -> u64 {
    const SIZE: usize = 48;
    let mut seed: u64 = seed(idx);
    let left: Vec<u64> = (0..SIZE * SIZE).map(|_| next(&mut seed) % 100).collect();
    let right: Vec<u64> = (0..SIZE * SIZE).map(|_| next(&mut seed) % 100).collect();

    let mut total: u64 = 0;
    for row in 0..SIZE {
        for column in 0..SIZE {
            let cell: u64 = (0..SIZE)
                .map(|k| left[row * SIZE + k] * right[k * SIZE + column])
                .sum();
            total = total.wrapping_mul(31).wrapping_add(cell);
        }
    }
    total
}

/// Rows through the middle take far longer than rows at the edges.
fn mandelbrot_row(idx: usize) -> u64 {
    let y: f64 = idx as f64 / 1_000.0 * 2.4 - 1.2;
    let mut total: u64 = 0;
    for pixel in 0..200 {
        let x: f64 = pixel as f64 / 200.0 * 3.0 - 2.0;
        let (mut real, mut imaginary): (f64, f64) = (0.0, 0.0);
        let mut steps: u64 = 0;
        while steps < 500 && real * real + imaginary * imaginary <= 4.0 {
            let next_real: f64 = real * real - imaginary * imaginary + x;
            imaginary = 2.0 * real * imaginary + y;
            real = next_real;
            steps += 1;
        }
        total += steps;
    }
    total
}

fn sort_large(idx: usize) -> u64 {
    let mut seed: u64 = seed(idx);
    let mut numbers: Vec<u64> = (0..20_000).map(|_| next(&mut seed)).collect();
    numbers.sort_unstable();
    numbers[5_000] ^ numbers[10_000] ^ numbers[15_000]
}
