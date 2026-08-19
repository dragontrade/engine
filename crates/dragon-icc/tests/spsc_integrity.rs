//! SPSC sequence integrity under real thread contention: every message
//! arrives exactly once, in order — no loss, no duplication, no tearing —
//! via both the single-message and the batch APIs.

use dragon_icc::spsc;

#[derive(Clone, Copy)]
#[repr(C)]
struct Msg {
    seq: u64,
    fill: [u64; 3], // catches tearing: fill must equal seq
}

const TOTAL: u64 = if cfg!(miri) { 2_000 } else { 2_000_000 };

#[test]
fn single_push_pop_exact_sequence() {
    let (mut tx, mut rx) = spsc::channel::<Msg>(1024);
    std::thread::scope(|s| {
        s.spawn(move || {
            for seq in 0..TOTAL {
                let m = Msg { seq, fill: [seq; 3] };
                while tx.try_push(m).is_err() {
                    core::hint::spin_loop();
                }
            }
        });
        s.spawn(move || {
            let mut expect = 0u64;
            while expect < TOTAL {
                match rx.try_pop() {
                    Some(m) => {
                        assert_eq!(m.seq, expect, "out of order or lost");
                        assert_eq!(m.fill, [expect; 3], "torn message");
                        expect += 1;
                    }
                    None => core::hint::spin_loop(),
                }
            }
            assert!(rx.try_pop().is_none());
        });
    });
}

#[test]
fn batched_push_drain_exact_sequence() {
    let (mut tx, mut rx) = spsc::channel::<Msg>(1024);
    std::thread::scope(|s| {
        s.spawn(move || {
            let mut seq = 0u64;
            let mut batch = [Msg { seq: 0, fill: [0; 3] }; 64];
            while seq < TOTAL {
                let n = (TOTAL - seq).min(64) as usize;
                for slot in batch.iter_mut().take(n) {
                    *slot = Msg { seq, fill: [seq; 3] };
                    seq += 1;
                }
                let mut sent = 0;
                while sent < n {
                    sent += tx.push_slice(&batch[sent..n]);
                    core::hint::spin_loop();
                }
            }
        });
        s.spawn(move || {
            let mut expect = 0u64;
            while expect < TOTAL {
                let n = rx.drain(|m| {
                    assert_eq!(m.seq, expect, "out of order or lost");
                    assert_eq!(m.fill, [expect; 3], "torn message");
                    expect += 1;
                });
                if n == 0 {
                    core::hint::spin_loop();
                }
            }
        });
    });
}
