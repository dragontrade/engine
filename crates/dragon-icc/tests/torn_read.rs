//! Torn-read stress tests, in the style the Mantra blog used to expose
//! fence-less seqlocks: a producer rewrites an entire array with a counter
//! while consumers verify every element of every successful read is
//! identical. The blog observed naive implementations failing from 512 B
//! payloads up — so 512 B and 8 KiB payloads are the load-bearing cases.
//!
//! Run time is bounded (~300 ms per size); set DRAGON_STRESS_MS to run
//! longer soak passes. Under miri the writer is iteration-bounded instead
//! of wall-clock-bounded, and a post-quiescence read guarantees every
//! reader checks at least one snapshot.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use dragon_icc::Seqlock;

fn stress_ms() -> u64 {
    std::env::var("DRAGON_STRESS_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300)
}

fn torn_read_test<const N: usize>() {
    let lock = Seqlock::new([0u64; N]);
    let done = AtomicBool::new(false);
    let duration = Duration::from_millis(stress_ms());

    std::thread::scope(|s| {
        // two readers: exercises concurrent read contention as well
        for _ in 0..2 {
            s.spawn(|| {
                let mut msg = [0u64; N];
                let check = |msg: &[u64; N]| {
                    let first = msg[0];
                    for (i, v) in msg.iter().enumerate() {
                        assert_eq!(
                            *v, first,
                            "torn read: element {i} = {v}, element 0 = {first} (N={N})"
                        );
                    }
                };
                while !done.load(Ordering::Relaxed) {
                    lock.read(&mut msg);
                    check(&msg);
                }
                // post-quiescence read: at least one snapshot is always
                // checked, even if the writer finished before this thread
                // won a single race
                lock.read(&mut msg);
                check(&msg);
            });
        }
        s.spawn(|| {
            let start = Instant::now();
            let mut count = 0u64;
            let mut msg = [0u64; N];
            loop {
                let finished = if cfg!(miri) {
                    count >= 300
                } else {
                    start.elapsed() >= duration
                };
                if finished {
                    break;
                }
                msg.fill(count);
                lock.write(&msg);
                count = count.wrapping_add(1);
            }
            done.store(true, Ordering::Relaxed);
        });
    });
}

#[test]
fn torn_read_8_bytes() {
    torn_read_test::<1>();
}

#[test]
fn torn_read_64_bytes() {
    torn_read_test::<8>();
}

#[test]
fn torn_read_512_bytes() {
    // the size at which the blog's fence-less version started failing
    torn_read_test::<64>();
}

// The multi-KiB variants add stress coverage, not new code paths — under
// miri (UB detection; ~10^4× slower, every word an interpreted atomic) the
// 512 B case already proves the same monomorphized loops, so the big ones
// only run natively.
#[test]
#[cfg_attr(miri, ignore = "same code paths as 512 B at 2-16x interpreter cost")]
fn torn_read_1_kib() {
    torn_read_test::<128>();
}

#[test]
#[cfg_attr(miri, ignore = "same code paths as 512 B at 2-16x interpreter cost")]
fn torn_read_8_kib() {
    torn_read_test::<1024>();
}
