//! Broadcast-plane integrity: every subscriber sees a strictly increasing,
//! untorn subsequence, and consumed + skipped accounts for every published
//! message — loss is possible (by design), silent loss is not.

use dragon_icc::{Bus, RecvError};

#[derive(Clone, Copy, Default)]
#[repr(C)]
struct Md {
    seq: u64,
    fill: [u64; 7], // 64-byte message; fill must equal seq or the read tore
}

const TOTAL: u64 = if cfg!(miri) { 1_000 } else { 1_000_000 };

fn run(capacity: usize, subscribers: usize, expect_laps: bool) {
    let bus = Bus::<Md>::new(capacity);
    let mut publisher = bus.publisher();

    std::thread::scope(|s| {
        for _ in 0..subscribers {
            let mut sub = bus.subscribe();
            s.spawn(move || {
                let mut last: Option<u64> = None;
                let mut consumed = 0u64;
                let mut skipped = 0u64;
                let mut out = Md::default();
                // Invariant: consumed + skipped == subscriber position, so
                // "all published messages accounted" is the exit condition
                // (a lap resync may jump past the final message, so waiting
                // to *see* it could hang).
                while consumed + skipped < TOTAL {
                    match sub.try_recv(&mut out) {
                        Ok(()) => {
                            assert_eq!(out.fill, [out.seq; 7], "torn broadcast read");
                            if let Some(prev) = last {
                                assert!(out.seq > prev, "regressed: {} after {prev}", out.seq);
                            }
                            last = Some(out.seq);
                            consumed += 1;
                        }
                        Err(RecvError::Empty) => core::hint::spin_loop(),
                        Err(RecvError::Lapped { skipped: n }) => skipped += n,
                    }
                }
                assert_eq!(consumed + skipped, TOTAL, "overshot the published count");
                if expect_laps {
                    // A storm on a tiny ring laps under real parallelism, but
                    // it is scheduler dynamics, not a protocol invariant —
                    // miri's arbitrary scheduler may let a subscriber keep
                    // pace, so only native runs insist on it.
                    if !cfg!(miri) {
                        assert!(skipped > 0, "tiny ring should have lapped");
                    }
                } else {
                    assert_eq!(skipped, 0, "large ring should not lap");
                }
            });
        }

        s.spawn(move || {
            for seq in 1..=TOTAL {
                publisher.publish(&Md { seq, fill: [seq; 7] });
                if !expect_laps {
                    // pace the publisher so slower CI subscribers keep up
                    // with a large ring: a few spins per message
                    for _ in 0..16 {
                        core::hint::spin_loop();
                    }
                }
            }
        });
    });
}

#[test]
fn three_subscribers_large_ring_no_loss() {
    // still >= TOTAL under miri, so the no-laps invariant is unchanged
    run(if cfg!(miri) { 1 << 11 } else { 1 << 16 }, 3, false);
}

#[test]
fn tiny_ring_laps_are_detected_and_accounted() {
    run(8, 2, true);
}
