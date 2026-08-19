//! Loom models of the two ordering protocols (run with:
//! `RUSTFLAGS="--cfg loom" cargo test --test loom_models --release`).
//!
//! These are *protocol replicas*, not the production types: loom must
//! observe every shared access through its own atomics, which the real
//! code's raw-pointer word copies bypass. The replicas use the identical
//! fence/ordering skeleton with the data modeled as atomic words;
//! equivalence of the real copy loops is covered by the torn-read stress
//! tests and (CI, Linux) asm snapshots. Loom passing is necessary, not
//! sufficient — see architecture.org, Verification.

#![cfg(loom)]

use loom::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use loom::sync::atomic::{fence, AtomicU64};
use loom::sync::Arc;
use loom::thread;

/// Seqlock write/read protocol: an accepted read snapshot is never torn.
#[test]
fn seqlock_protocol_no_torn_accepted_reads() {
    loom::model(|| {
        let version = Arc::new(AtomicU64::new(0));
        let d0 = Arc::new(AtomicU64::new(0));
        let d1 = Arc::new(AtomicU64::new(0));

        let writer = {
            let (version, d0, d1) = (version.clone(), d0.clone(), d1.clone());
            thread::spawn(move || {
                for n in 1..=2u64 {
                    let v = version.load(Relaxed);
                    version.store(v + 1, Relaxed);
                    fence(Release); // odd version before data words
                    d0.store(n, Relaxed);
                    d1.store(n.wrapping_mul(3), Relaxed);
                    version.store(v + 2, Release); // data words before even version
                }
            })
        };

        // bounded reader attempts on the model's main thread
        for _ in 0..2 {
            let v1 = version.load(Acquire);
            if v1 & 1 == 1 {
                continue;
            }
            let a = d0.load(Relaxed);
            let b = d1.load(Relaxed);
            fence(Acquire); // data words before version re-check
            let v2 = version.load(Relaxed);
            if v1 == v2 && v1 != 0 {
                assert_eq!(b, a.wrapping_mul(3), "accepted a torn snapshot");
                assert!((1..=2).contains(&a));
            }
        }

        writer.join().unwrap();
    });
}

/// Arena handle-passing causality (D4): the writer completes the page's
/// seqlock write before publishing the handle through a Release store, so a
/// reader that Acquire-loads the handle must find the page at the handle's
/// generation or newer — `Empty` is impossible for a transported handle —
/// and an accepted read is never torn. Two publishes to one page model
/// reuse: a reader holding the older handle may only see `Ok` (exact
/// payload) or `Lapped`.
#[test]
fn arena_handle_transport_never_empty() {
    loom::model(|| {
        // one-page replica: version + two data words; the handle transport
        // is a single atomic holding the newest generation (0 = none yet) —
        // any Release/Acquire transport (SPSC, broadcast, snapshot cell)
        // provides the same edge.
        let version = Arc::new(AtomicU64::new(0));
        let d0 = Arc::new(AtomicU64::new(0));
        let d1 = Arc::new(AtomicU64::new(0));
        let handle = Arc::new(AtomicU64::new(0));

        let writer = {
            let (version, d0, d1, handle) = (version.clone(), d0.clone(), d1.clone(), handle.clone());
            thread::spawn(move || {
                for k in 1..=2u64 {
                    let v = version.load(Relaxed);
                    version.store(v + 1, Relaxed);
                    fence(Release); // odd version before data words
                    d0.store(k, Relaxed);
                    d1.store(k.wrapping_mul(3), Relaxed);
                    version.store(v + 2, Release); // data before even version
                    handle.store(v + 2, Release); // page write before handle
                }
            })
        };

        // bounded reader attempts on the model's main thread
        for _ in 0..2 {
            let h = handle.load(Acquire);
            if h == 0 {
                continue; // no handle published yet
            }
            // read_expected replica at expected = h
            let mut v1 = version.load(Acquire);
            loop {
                assert!(v1 >= h, "Empty: page behind a transported handle");
                if v1 > h {
                    break; // Lapped: page reused, loss reported
                }
                let a = d0.load(Relaxed);
                let b = d1.load(Relaxed);
                fence(Acquire); // data words before version re-check
                let v2 = version.load(Relaxed);
                if v2 == v1 {
                    // accepted: exactly the payload of publish h/2
                    assert_eq!(a, h >> 1, "accepted a torn/foreign payload");
                    assert_eq!(b, (h >> 1).wrapping_mul(3));
                    break;
                }
                v1 = v2; // version moved while copying: reclassify
            }
        }

        writer.join().unwrap();
    });
}

/// SPSC index protocol (capacity 2, slot reuse included): exact sequence,
/// no overwrite of unread slots, no read of unwritten slots.
#[test]
fn spsc_protocol_exact_sequence_with_wrap() {
    loom::model(|| {
        const CAP: u64 = 2;
        let tail = Arc::new(AtomicU64::new(0));
        let head = Arc::new(AtomicU64::new(0));
        let slots = Arc::new([AtomicU64::new(0), AtomicU64::new(0)]);

        let producer = {
            let (tail, head, slots) = (tail.clone(), head.clone(), slots.clone());
            thread::spawn(move || {
                let mut t = 0u64;
                let mut cached_head = 0u64;
                for v in 1..=3u64 {
                    while t - cached_head == CAP {
                        cached_head = head.load(Acquire);
                        if t - cached_head == CAP {
                            thread::yield_now();
                        }
                    }
                    slots[(t & (CAP - 1)) as usize].store(v, Relaxed);
                    t += 1;
                    tail.store(t, Release);
                }
            })
        };

        let mut h = 0u64;
        let mut cached_tail = 0u64;
        for expect in 1..=3u64 {
            loop {
                if h == cached_tail {
                    cached_tail = tail.load(Acquire);
                    if h == cached_tail {
                        thread::yield_now();
                        continue;
                    }
                }
                break;
            }
            let v = slots[(h & (CAP - 1)) as usize].load(Relaxed);
            assert_eq!(v, expect, "lost, duplicated, or reordered message");
            h += 1;
            head.store(h, Release);
        }

        producer.join().unwrap();
    });
}
