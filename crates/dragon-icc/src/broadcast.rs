//! Single-writer broadcast ring — the market-data fan-out plane
//! (architecture D1/D2; Mantra/flux/Optiver shape).
//!
//! A ring of [`Seqlock`] slots plus a published message count. Subscribers
//! share *nothing* with the publisher or each other: each keeps a private
//! position and derives the version every slot must have from that position
//! alone. A slow subscriber gets lapped, detects it from the slot version,
//! resynchronizes to the newest data, and reports how much it lost — loss is
//! accounted, never silent (architecture: "no silent caps").
//!
//! Deliberately SPMC-only. Where Mantra offers an MPMC mode with a
//! documented "never happens in reality" wrap race, Dragon shards upstream
//! or fans in over SPSC rings instead (D2).

use core::sync::atomic::AtomicBool;
use core::sync::atomic::AtomicU64;
use core::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::Arc;

use crate::pad::Padded;
use crate::seqlock::{ReadError, Seqlock};

/// Result of a [`Subscriber::try_recv`] that did not yield a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecvError {
    /// No new message yet.
    Empty,
    /// The publisher overwrote messages this subscriber never saw. The
    /// subscriber has already resynchronized to the newest position;
    /// `skipped` messages are gone (approximate under a mid-lap publisher).
    Lapped { skipped: u64 },
}

/// Summary of a [`Subscriber::drain`] call.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DrainReport {
    pub consumed: u64,
    pub skipped: u64,
}

#[repr(C)]
struct Shared<T> {
    /// Number of fully published messages. Written only by the publisher,
    /// used by subscribers to attach and to resync after a lap.
    count: Padded<AtomicU64>,
    publisher_taken: AtomicBool,
    mask: u64,
    shift: u32, // log2(capacity)
    slots: Box<[Seqlock<T>]>,
}

/// Handle to a broadcast ring. Cheap to clone; clone it to hand out
/// subscription capability to other threads.
pub struct Bus<T> {
    sh: Arc<Shared<T>>,
}

impl<T> Clone for Bus<T> {
    fn clone(&self) -> Self {
        Self { sh: self.sh.clone() }
    }
}

/// The unique writing half. Obtained exactly once per bus.
pub struct Publisher<T> {
    sh: Arc<Shared<T>>,
    count: u64, // local mirror of sh.count
}

/// A reading half. Any number may exist; laps are detected per subscriber.
pub struct Subscriber<T> {
    sh: Arc<Shared<T>>,
    pos: u64,      // next message index to consume (monotonic)
    expected: u64, // seqlock version that slot (pos & mask) must show
}

impl<T: Copy + Default> Bus<T> {
    /// Create a broadcast ring. `capacity` is rounded up to a power of two
    /// (minimum 2). Sizing note: capacity is the lap distance — slower
    /// consumers need bigger rings, and persistence consumers size for the
    /// worst stall they must survive.
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(2).next_power_of_two();
        let slots = (0..cap)
            .map(|_| Seqlock::new(T::default()))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Self {
            sh: Arc::new(Shared {
                count: Padded(AtomicU64::new(0)),
                publisher_taken: AtomicBool::new(false),
                mask: cap as u64 - 1,
                shift: cap.trailing_zeros(),
                slots,
            }),
        }
    }

    /// Take the unique publisher. Panics on a second call — single-writer
    /// discipline is structural, not conventional.
    pub fn publisher(&self) -> Publisher<T> {
        assert!(
            !self.sh.publisher_taken.swap(true, Relaxed),
            "Bus::publisher: broadcast rings have exactly one writer (architecture D2)"
        );
        Publisher {
            count: self.sh.count.load(Acquire),
            sh: self.sh.clone(),
        }
    }

    /// Attach a subscriber at the current head (it sees only messages
    /// published after this call).
    pub fn subscribe(&self) -> Subscriber<T> {
        let c = self.sh.count.load(Acquire);
        Subscriber {
            pos: c,
            expected: expected_version(c, self.sh.shift),
            sh: self.sh.clone(),
        }
    }

    pub fn capacity(&self) -> usize {
        (self.sh.mask + 1) as usize
    }
}

/// Version slot `(pos & mask)` carries once message `pos` is published:
/// two per completed lap, and the first lap leaves version 2.
#[inline(always)]
fn expected_version(pos: u64, shift: u32) -> u64 {
    ((pos >> shift) + 1) << 1
}

impl<T: Copy> Publisher<T> {
    /// Publish one message to every subscriber. Never blocks, regardless of
    /// subscriber count or speed.
    #[inline]
    pub fn publish(&mut self, value: &T) {
        let idx = (self.count & self.sh.mask) as usize;
        self.sh.slots[idx].write(value);
        self.count += 1;
        self.sh.count.store(self.count, Release);
    }

    /// Messages published so far.
    pub fn count(&self) -> u64 {
        self.count
    }
}

impl<T: Copy> Subscriber<T> {
    /// Try to receive the next message into `out`.
    #[inline]
    pub fn try_recv(&mut self, out: &mut T) -> Result<(), RecvError> {
        let idx = (self.pos & self.sh.mask) as usize;
        match self.sh.slots[idx].read_expected(self.expected, out) {
            Ok(()) => {
                self.pos += 1;
                if self.pos & self.sh.mask == 0 {
                    self.expected += 2;
                }
                Ok(())
            }
            Err(ReadError::Empty) => Err(RecvError::Empty),
            Err(ReadError::Lapped) => {
                // Jump to the freshest published position. count may lag the
                // slot write we just observed, so force progress by at least
                // one message.
                let c = self.sh.count.load(Acquire).max(self.pos + 1);
                let skipped = c - self.pos;
                self.pos = c;
                self.expected = expected_version(c, self.sh.shift);
                Err(RecvError::Lapped { skipped })
            }
        }
    }

    /// Consume everything currently available, invoking `f` per message.
    /// Laps encountered mid-drain are accumulated into the report and the
    /// drain continues from the resynchronized position.
    #[inline]
    pub fn drain(&mut self, mut f: impl FnMut(&T)) -> DrainReport
    where
        T: Default,
    {
        let mut report = DrainReport::default();
        let mut scratch = T::default();
        loop {
            match self.try_recv(&mut scratch) {
                Ok(()) => {
                    report.consumed += 1;
                    f(&scratch);
                }
                Err(RecvError::Empty) => return report,
                Err(RecvError::Lapped { skipped }) => report.skipped += skipped,
            }
        }
    }

    /// Messages behind the publisher (approximate).
    pub fn lag(&self) -> u64 {
        self.sh.count.load(Acquire).saturating_sub(self.pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broadcast_to_two_subscribers() {
        let bus = Bus::<u64>::new(8);
        let mut p = bus.publisher();
        let mut a = bus.subscribe();
        let mut b = bus.subscribe();
        let mut out = 0u64;

        assert_eq!(a.try_recv(&mut out), Err(RecvError::Empty));
        for i in 1..=5 {
            p.publish(&i);
        }
        for i in 1..=5 {
            a.try_recv(&mut out).unwrap();
            assert_eq!(out, i);
        }
        let r = b.drain(|_| {});
        assert_eq!(r, DrainReport { consumed: 5, skipped: 0 });
    }

    #[test]
    fn lap_detection_and_resync() {
        let bus = Bus::<u64>::new(4);
        let mut p = bus.publisher();
        let mut s = bus.subscribe();
        let mut out = 0u64;

        for i in 1..=9 {
            p.publish(&i); // laps the 4-slot ring twice over
        }
        match s.try_recv(&mut out) {
            Err(RecvError::Lapped { skipped }) => assert_eq!(skipped, 9),
            other => panic!("expected lap, got {other:?}"),
        }
        // resynced to head: next publish is visible
        p.publish(&10);
        s.try_recv(&mut out).unwrap();
        assert_eq!(out, 10);
    }

    #[test]
    #[should_panic(expected = "exactly one writer")]
    fn second_publisher_panics() {
        let bus = Bus::<u64>::new(4);
        let _p1 = bus.publisher();
        let _p2 = bus.publisher();
    }
}
