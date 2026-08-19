//! Single-writer seqlock — the audited unsafe module (architecture D1/D2 +
//! "UB elephant" note).
//!
//! # Why this is sound (and Mantra's/Rigtorp's technically isn't)
//!
//! A classic seqlock reader copies `data` non-atomically while a writer may
//! be mutating it — a data race, i.e. UB, even though the torn copy is
//! discarded on version mismatch (Boehm, MSPC 2012). This implementation
//! copies through *relaxed atomic words* instead (the P1478 "byte-wise
//! atomic memcpy" construction), so every concurrent access is atomic and
//! the program has no data race. On x86 and aarch64 a relaxed `AtomicU64`
//! load/store compiles to a plain `mov`/`ldr`/`str` — the soundness is free.
//! The one real cost: LLVM won't auto-vectorize an atomic word loop, so very
//! large payloads copy slower than `memcpy` would. Hot messages are ≤64 B by
//! design (architecture D4), so this does not matter where speed matters.
//!
//! # Ordering protocol (Linux seqcount semantics, portable to weak memory)
//!
//! ```text
//! writer                                reader
//! ------                                ------
//! v = version (Relaxed)                 v1 = version (Acquire)
//! version = v+1 (Relaxed)               copy data out (Relaxed words)
//! fence(Release)   // ≈ smp_wmb         fence(Acquire) // ≈ smp_rmb
//! copy data in (Relaxed words)          v2 = version (Relaxed)
//! version = v+2 (Release)               ok iff v1 == v2 && v1 even
//! ```
//!
//! On x86-TSO both fences compile to compiler barriers only (zero
//! instructions) — identical hot-path code to Mantra's. On aarch64 they
//! become `dmb ishld`/`dmb ish`, which Mantra's compiler-fence-only version
//! would *need* and lacks. Verified by `tests/torn_read.rs` at ≥512 B
//! payloads (the size where the blog showed naive code actually failing)
//! and by the loom protocol model in `tests/loom_models.rs`.

use core::cell::UnsafeCell;
use core::mem::size_of;
use core::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use core::sync::atomic::{fence, AtomicU64, AtomicU8};

/// Errors for version-aware reads ([`Seqlock::read_expected`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    /// The slot has not yet been written at the expected version.
    Empty,
    /// The writer has already overwritten this slot with a newer message —
    /// the reader was lapped.
    Lapped,
}

/// A single-writer seqlock protecting a `Copy` value.
///
/// - `write` may be called by **one thread at a time** (enforced by
///   convention + debug assertion; Dragon's single-writer discipline makes
///   this structural — see architecture D2).
/// - `read`/`read_expected` may be called by any number of threads and
///   never write shared state.
///
/// # Payload contract: no padding bytes
///
/// `T` must have every byte initialized — the word copies read the payload
/// as whole `u64`s, and implicit padding is uninitialized memory, which an
/// (atomic) load may not read (UB; miri enforces this in the test suite).
/// Dragon message types are `#[repr(C)]` with explicit always-zero padding
/// fields where layout would otherwise pad (D4); [`crate::arena::ArenaHandle`]
/// is the in-crate example.
#[repr(C, align(64))]
pub struct Seqlock<T> {
    version: AtomicU64,
    data: UnsafeCell<T>,
}

// SAFETY: T is Copy (no drop, no references into it are handed out) and all
// concurrent access to `data` goes through the atomic word copies below.
unsafe impl<T: Copy + Send> Send for Seqlock<T> {}
unsafe impl<T: Copy + Send> Sync for Seqlock<T> {}

impl<T: Copy> Seqlock<T> {
    pub const fn new(value: T) -> Self {
        Self {
            version: AtomicU64::new(0),
            data: UnsafeCell::new(value),
        }
    }

    /// Current version. Even = stable, odd = write in flight.
    #[inline(always)]
    pub fn version(&self) -> u64 {
        self.version.load(Acquire)
    }

    /// Publish a new value. Single writer only.
    #[inline]
    pub fn write(&self, value: &T) {
        let v = self.version.load(Relaxed);
        debug_assert!(v & 1 == 0, "Seqlock::write: concurrent writer detected");
        self.version.store(v.wrapping_add(1), Relaxed);
        fence(Release); // odd version visible before any data word
        unsafe { atomic_copy_in(self.data.get(), value) };
        self.version.store(v.wrapping_add(2), Release); // data before even version
    }

    /// Read the latest stable value, spinning while a write is in flight.
    ///
    /// Retry is unbounded under a continuous writer storm to this one slot —
    /// acceptable for conflating snapshot cells, wrong for queue slots (the
    /// queue path uses [`Seqlock::read_expected`], which is bounded).
    #[inline]
    pub fn read(&self, out: &mut T) {
        loop {
            let v1 = self.version.load(Acquire);
            if v1 & 1 == 0 {
                unsafe { atomic_copy_out(out as *mut T, self.data.get()) };
                fence(Acquire); // data words before re-check
                if self.version.load(Relaxed) == v1 {
                    return;
                }
            }
            core::hint::spin_loop();
        }
    }

    /// Read the value only if the slot is exactly at `expected` version
    /// (queue-consumer protocol; Mantra's `read_with_version` shape).
    ///
    /// Bounded: returns [`ReadError::Empty`] when the message isn't ready,
    /// [`ReadError::Lapped`] when the writer has moved past it.
    #[inline]
    pub fn read_expected(&self, expected: u64, out: &mut T) -> Result<(), ReadError> {
        let mut v1 = self.version.load(Acquire);
        loop {
            if v1 < expected {
                return Err(ReadError::Empty); // includes expected-1: mid-write of our message
            }
            if v1 > expected {
                return Err(ReadError::Lapped);
            }
            unsafe { atomic_copy_out(out as *mut T, self.data.get()) };
            fence(Acquire);
            let v2 = self.version.load(Relaxed);
            if v2 == v1 {
                return Ok(());
            }
            v1 = v2; // version moved while copying: reclassify (⇒ Lapped next loop)
        }
    }
}

/// Copy `*src` into the shared cell at `dst` using relaxed atomic word
/// stores. 8-byte chunks + byte tail.
///
/// SAFETY (caller): `dst` must point into a `Seqlock` data cell (8-aligned —
/// guaranteed by `repr(C)`: the field follows an 8-byte atomic at an offset
/// that is a multiple of 8) and be valid for `size_of::<T>()` bytes; only
/// this module may access it concurrently.
#[inline(always)]
unsafe fn atomic_copy_in<T>(dst: *mut T, src: *const T) {
    let n = size_of::<T>();
    let d = dst.cast::<u8>();
    let s = src.cast::<u8>();
    let mut i = 0;
    while i + 8 <= n {
        // SAFETY: src is a valid T; unaligned read handles align_of::<T>() < 8.
        let w = unsafe { s.add(i).cast::<u64>().read_unaligned() };
        // SAFETY: dst + i is 8-aligned (see fn contract) and in bounds.
        unsafe { &*(d.add(i).cast::<AtomicU64>()) }.store(w, Relaxed);
        i += 8;
    }
    while i < n {
        // SAFETY: in bounds; byte atomics have no alignment requirement.
        let b = unsafe { s.add(i).read() };
        unsafe { &*(d.add(i).cast::<AtomicU8>()) }.store(b, Relaxed);
        i += 1;
    }
}

/// Copy the shared cell at `src` into `*dst` using relaxed atomic word
/// loads. Same contract as [`atomic_copy_in`], mirrored.
#[inline(always)]
unsafe fn atomic_copy_out<T>(dst: *mut T, src: *const T) {
    let n = size_of::<T>();
    let d = dst.cast::<u8>();
    let s = src.cast::<u8>();
    let mut i = 0;
    while i + 8 <= n {
        let w = unsafe { &*(s.add(i).cast::<AtomicU64>()) }.load(Relaxed);
        unsafe { d.add(i).cast::<u64>().write_unaligned(w) };
        i += 8;
    }
    while i < n {
        let b = unsafe { &*(s.add(i).cast::<AtomicU8>()) }.load(Relaxed);
        unsafe { d.add(i).write(b) };
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let lock = Seqlock::new([0u64; 7]); // 56 B: exercises the word-chunk path
        let mut out = [0u64; 7];
        lock.write(&[7u64; 7]);
        lock.read(&mut out);
        assert_eq!(out, [7u64; 7]);
        assert_eq!(lock.version(), 2);
    }

    #[test]
    fn odd_sized_payload_tail_bytes() {
        #[derive(Clone, Copy, PartialEq, Debug)]
        struct Odd([u8; 13]);
        let lock = Seqlock::new(Odd([0; 13]));
        let mut out = Odd([0; 13]);
        lock.write(&Odd([0xAB; 13]));
        lock.read(&mut out);
        assert_eq!(out, Odd([0xAB; 13]));
    }

    #[test]
    fn read_expected_protocol() {
        let lock = Seqlock::new(0u64);
        let mut out = 0u64;
        // nothing written yet: version 0 < expected 2
        assert_eq!(lock.read_expected(2, &mut out), Err(ReadError::Empty));
        lock.write(&41);
        assert_eq!(lock.read_expected(2, &mut out), Ok(()));
        assert_eq!(out, 41);
        // still at version 2: message for lap 2 not there yet
        assert_eq!(lock.read_expected(4, &mut out), Err(ReadError::Empty));
        lock.write(&42);
        // reader still expecting version 2 has been lapped
        assert_eq!(lock.read_expected(2, &mut out), Err(ReadError::Lapped));
        assert_eq!(lock.read_expected(4, &mut out), Ok(()));
        assert_eq!(out, 42);
    }
}
