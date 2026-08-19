//! Arena integrity + stress: handles reference exactly the payload they
//! were issued for, staleness is always detected, and the production
//! composition — payload in the arena, 16 B handle through a seqlocked
//! transport — never tears and never loses silently.
//!
//! The stress payloads are index-filled: publish `i` writes a page whose
//! every element is `i`, and the handle's `(page, generation)` uniquely
//! encode `i`, so an accepted read is checked for *exact* content, not just
//! self-consistency. Run time is bounded (~300 ms per size); set
//! DRAGON_STRESS_MS for longer soak passes. Under miri the loops are
//! iteration-bounded instead of wall-clock-bounded.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use dragon_icc::{Arena, ArenaHandle, ReadError, Seqlock};

fn stress_ms() -> u64 {
    std::env::var("DRAGON_STRESS_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300)
}

/// Publish index encoded by a handle from an arena with `1 << shift` pages
/// (inverse of the round-robin allocation: generation counts the laps,
/// page position within the lap).
fn publish_index(h: ArenaHandle, shift: u32) -> u64 {
    (((h.generation() >> 1) - 1) << shift) | h.page() as u64
}

#[test]
fn exact_payloads_across_many_laps() {
    const PAGES: usize = 8;
    const SHIFT: u32 = 3;
    let arena = Arena::<[u64; 16]>::new(PAGES);
    let mut w = arena.writer();
    let mut out = [0u64; 16];

    let mut handles: Vec<ArenaHandle> = Vec::new();
    for i in 0..100u64 {
        handles.push(w.publish(&[i; 16]));
        // every outstanding handle is either exactly right or reports lapped
        for (j, h) in handles.iter().enumerate() {
            assert_eq!(publish_index(*h, SHIFT), j as u64);
            match arena.read(*h, &mut out) {
                Ok(()) => {
                    assert!(j + PAGES > i as usize, "handle {j} outlived its lap");
                    assert_eq!(out, [j as u64; 16]);
                }
                Err(ReadError::Lapped) => {
                    assert!(j + PAGES <= i as usize, "handle {j} died early");
                }
                Err(ReadError::Empty) => panic!("Empty for a writer-issued handle"),
            }
        }
    }
}

/// The production shape: bulk payload in the arena, handle through a
/// seqlocked cell (any Release/Acquire transport behaves identically).
/// Readers must never see Empty for a transported handle and every accepted
/// payload must match its publish index exactly.
fn arena_transport_stress<const N: usize>() {
    const PAGES: usize = 8;
    const SHIFT: u32 = 3;

    #[derive(Clone, Copy)]
    struct Bulk<const N: usize>([u64; N]);
    impl<const N: usize> Default for Bulk<N> {
        fn default() -> Self {
            Bulk([0; N])
        }
    }

    let arena = Arena::<Bulk<N>>::new(PAGES);
    let latest = Seqlock::new(ArenaHandle::default());
    let done = AtomicBool::new(false);
    let duration = Duration::from_millis(stress_ms());
    let miri_iters: u64 = 100;

    std::thread::scope(|s| {
        for _ in 0..2 {
            s.spawn(|| {
                let mut h = ArenaHandle::default();
                let mut page = Bulk::<N>::default();
                let mut accepted = 0u64;
                let mut lapped = 0u64;
                // Acquire pairs with the writer's Release store of `done`:
                // once observed, the final publish is visible too, which the
                // post-quiescence pass below relies on. Under miri the storm
                // loop is capped — the assertions live in the final pass, the
                // storm is (bounded) extra coverage.
                let mut trips = 0u64;
                while !done.load(Ordering::Acquire) {
                    if cfg!(miri) {
                        trips += 1;
                        if trips > 500 {
                            break;
                        }
                    }
                    latest.read(&mut h);
                    if h == ArenaHandle::default() {
                        continue; // nothing published yet
                    }
                    match arena.read(h, &mut page) {
                        Ok(()) => {
                            let i = publish_index(h, SHIFT);
                            for (k, v) in page.0.iter().enumerate() {
                                assert_eq!(
                                    *v, i,
                                    "torn/wrong payload: element {k} = {v}, publish index {i} (N={N})"
                                );
                            }
                            accepted += 1;
                        }
                        // the writer overran this handle before we copied:
                        // legal, accounted, and expected under storm
                        Err(ReadError::Lapped) => lapped += 1,
                        Err(ReadError::Empty) => {
                            panic!("Empty for a transported handle (N={N})")
                        }
                    }
                }
                // Post-quiescence pass: wait for the writer to stop (the
                // storm loop may have broken out early under miri), then the
                // final handle is visible (Acquire) and nothing can lap it —
                // this read must succeed even if the storm loop above never
                // won a race.
                while !done.load(Ordering::Acquire) {
                    std::thread::yield_now();
                }
                latest.read(&mut h);
                assert_ne!(h, ArenaHandle::default(), "writer published nothing");
                arena
                    .read(h, &mut page)
                    .expect("final handle unreadable after writer quiescence");
                let i = publish_index(h, SHIFT);
                assert_eq!(page.0, [i; N]);
                accepted += 1;

                assert!(accepted > 0);
                let _ = lapped;
            });
        }
        s.spawn(|| {
            let mut w = arena.writer();
            let start = Instant::now();
            let mut i = 0u64;
            let mut page = Bulk::<N>::default();
            loop {
                let elapsed_done = if cfg!(miri) {
                    i >= miri_iters
                } else {
                    start.elapsed() >= duration
                };
                if elapsed_done {
                    break;
                }
                page.0.fill(i);
                let h = w.publish(&page);
                latest.write(&h);
                i = i.wrapping_add(1);
            }
            done.store(true, Ordering::Release);
        });
    });
}

#[test]
fn transport_stress_512_bytes() {
    // the size at which the blog's fence-less seqlock started failing
    arena_transport_stress::<64>();
}

#[test]
#[cfg_attr(miri, ignore = "same code paths as 512 B at 8x interpreter cost")]
fn transport_stress_4_kib() {
    arena_transport_stress::<512>();
}
