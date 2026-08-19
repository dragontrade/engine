//! Lossless SPSC ring — the order-path workhorse (architecture D1–D3).
//!
//! Rigtorp/rtrb shape: producer and consumer each publish their own index on
//! its own 128-byte-padded line and keep a *cached copy* of the other side's
//! index, re-reading the shared line only when the cache runs out. The naive
//! version pays ~3 coherence misses per push/pop pair; the cached version is
//! ~20× on throughput (rigtorp.se/ringbuffer). Batch APIs (`push_slice`,
//! `drain`) publish indices once per batch — the Disruptor amortization.
//!
//! Semantics: bounded, lossless, backpressure via `Err(Full)`. Never used
//! where lossy-latest-wins is wanted — that's [`crate::broadcast`].

use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
use core::sync::atomic::AtomicU64;
use core::sync::atomic::Ordering::{Acquire, Release};
use std::sync::Arc;

use crate::pad::Padded;

/// The queue is full; the message was not enqueued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Full;

#[repr(C)]
struct Shared<T> {
    /// Next write position (monotonic). Written only by the producer.
    tail: Padded<AtomicU64>,
    /// Next read position (monotonic). Written only by the consumer.
    head: Padded<AtomicU64>,
    mask: u64,
    buf: Box<[UnsafeCell<MaybeUninit<T>>]>,
}

// SAFETY: slot access is partitioned by the head/tail protocol (verified by
// the loom model); T is Copy so no drops of possibly-uninit slots.
unsafe impl<T: Copy + Send> Send for Shared<T> {}
unsafe impl<T: Copy + Send> Sync for Shared<T> {}

/// Sending half. `!Clone` — exactly one producer (architecture D2).
pub struct Producer<T> {
    sh: Arc<Shared<T>>,
    tail: u64,        // local mirror of sh.tail
    cached_head: u64, // last observed consumer position
}

/// Receiving half. `!Clone` — exactly one consumer.
pub struct Consumer<T> {
    sh: Arc<Shared<T>>,
    head: u64,        // local mirror of sh.head
    cached_tail: u64, // last observed producer position
}

/// Create a bounded SPSC ring. `capacity` is rounded up to a power of two
/// (minimum 2).
pub fn channel<T: Copy>(capacity: usize) -> (Producer<T>, Consumer<T>) {
    let cap = capacity.max(2).next_power_of_two();
    let buf = (0..cap)
        .map(|_| UnsafeCell::new(MaybeUninit::uninit()))
        .collect::<Vec<_>>()
        .into_boxed_slice();
    let sh = Arc::new(Shared {
        tail: Padded(AtomicU64::new(0)),
        head: Padded(AtomicU64::new(0)),
        mask: cap as u64 - 1,
        buf,
    });
    (
        Producer {
            sh: sh.clone(),
            tail: 0,
            cached_head: 0,
        },
        Consumer {
            sh,
            head: 0,
            cached_tail: 0,
        },
    )
}

impl<T: Copy> Producer<T> {
    #[inline(always)]
    fn capacity(&self) -> u64 {
        self.sh.mask + 1
    }

    /// Enqueue one message. `Err(Full)` applies backpressure; it never
    /// silently drops.
    #[inline]
    pub fn try_push(&mut self, value: T) -> Result<(), Full> {
        if self.tail.wrapping_sub(self.cached_head) == self.capacity() {
            self.cached_head = self.sh.head.load(Acquire);
            if self.tail.wrapping_sub(self.cached_head) == self.capacity() {
                return Err(Full);
            }
        }
        let idx = (self.tail & self.sh.mask) as usize;
        // SAFETY: slot ownership — indices in [head, head+cap) are exclusive
        // to the producer once the full-check above passes.
        unsafe { (*self.sh.buf[idx].get()).write(value) };
        self.tail = self.tail.wrapping_add(1);
        self.sh.tail.store(self.tail, Release);
        Ok(())
    }

    /// Enqueue up to `items.len()` messages with one index publication.
    /// Returns how many were enqueued (0 when full). Two straight-line
    /// copies handle ring wrap.
    #[inline]
    pub fn push_slice(&mut self, items: &[T]) -> usize {
        let cap = self.capacity();
        let mut free = cap - self.tail.wrapping_sub(self.cached_head);
        if (free as usize) < items.len() {
            self.cached_head = self.sh.head.load(Acquire);
            free = cap - self.tail.wrapping_sub(self.cached_head);
        }
        let n = items.len().min(free as usize);
        if n == 0 {
            return 0;
        }
        let idx = (self.tail & self.sh.mask) as usize;
        let first = n.min(cap as usize - idx);
        // SAFETY: same slot-ownership argument as try_push; the two segments
        // [idx, idx+first) and [0, n-first) are within the free region.
        // The cast (not element `.get()`) is deliberate: it keeps the
        // pointer's provenance spanning the whole buffer, which a
        // multi-element copy needs — dereferencing one slot first would
        // shrink provenance to that slot (UB, caught by miri). UnsafeCell
        // and MaybeUninit are both repr(transparent), so the cast is exactly
        // what UnsafeCell::get performs.
        unsafe {
            let base = self.sh.buf.as_ptr() as *mut T;
            core::ptr::copy_nonoverlapping(items.as_ptr(), base.add(idx), first);
            core::ptr::copy_nonoverlapping(items.as_ptr().add(first), base, n - first);
        }
        self.tail = self.tail.wrapping_add(n as u64);
        self.sh.tail.store(self.tail, Release);
        n
    }

    /// Messages currently in flight (approximate from the producer's view).
    pub fn len(&self) -> usize {
        (self.tail - self.sh.head.load(Acquire)) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<T: Copy> Consumer<T> {
    /// Dequeue one message.
    #[inline]
    pub fn try_pop(&mut self) -> Option<T> {
        if self.head == self.cached_tail {
            self.cached_tail = self.sh.tail.load(Acquire);
            if self.head == self.cached_tail {
                return None;
            }
        }
        let idx = (self.head & self.sh.mask) as usize;
        // SAFETY: slots in [head, tail) were fully written before tail was
        // published (Release/Acquire pair).
        let value = unsafe { (*self.sh.buf[idx].get()).assume_init() };
        self.head = self.head.wrapping_add(1);
        self.sh.head.store(self.head, Release);
        Some(value)
    }

    /// Drain everything currently visible with **one** index re-read and
    /// **one** index publication. Returns the number consumed.
    #[inline]
    pub fn drain(&mut self, mut f: impl FnMut(&T)) -> usize {
        if self.head == self.cached_tail {
            self.cached_tail = self.sh.tail.load(Acquire);
            if self.head == self.cached_tail {
                return 0;
            }
        }
        let n = self.cached_tail - self.head;
        for i in 0..n {
            let idx = ((self.head + i) & self.sh.mask) as usize;
            // SAFETY: as in try_pop; the producer cannot reuse these slots
            // until we publish head below.
            let v = unsafe { (*self.sh.buf[idx].get()).assume_init_ref() };
            f(v);
        }
        self.head = self.head.wrapping_add(n);
        self.sh.head.store(self.head, Release);
        n as usize
    }

    /// Messages currently visible to the consumer.
    pub fn len(&self) -> usize {
        (self.sh.tail.load(Acquire) - self.head) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fifo_and_full() {
        let (mut tx, mut rx) = channel::<u64>(4);
        for i in 0..4 {
            tx.try_push(i).unwrap();
        }
        assert_eq!(tx.try_push(99), Err(Full));
        for i in 0..4 {
            assert_eq!(rx.try_pop(), Some(i));
        }
        assert_eq!(rx.try_pop(), None);
    }

    #[test]
    fn wraparound_slices() {
        let (mut tx, mut rx) = channel::<u32>(8);
        // advance positions so pushes wrap the ring boundary
        for i in 0..6 {
            tx.try_push(i).unwrap();
        }
        for _ in 0..6 {
            rx.try_pop().unwrap();
        }
        assert_eq!(tx.push_slice(&[10, 11, 12, 13, 14]), 5); // wraps at idx 6
        let mut got = Vec::new();
        assert_eq!(rx.drain(|v| got.push(*v)), 5);
        assert_eq!(got, vec![10, 11, 12, 13, 14]);
    }

    #[test]
    fn push_slice_partial_when_nearly_full() {
        let (mut tx, _rx) = channel::<u8>(4);
        tx.try_push(0).unwrap();
        assert_eq!(tx.push_slice(&[1, 2, 3, 4, 5]), 3);
        assert_eq!(tx.push_slice(&[9]), 0);
    }
}
