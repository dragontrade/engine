//! Generation-stamped bulk-payload arena (architecture D4).
//!
//! Bulk payloads (book snapshots, full depth updates) do not travel through
//! rings — a big `T` would make every queue slot huge and every lap
//! catastrophic. Instead they live here, in a shared arena of
//! seqlock-versioned pages, and the ring message carries a 16-byte
//! [`ArenaHandle`] (page index + generation). The reader copies the page out
//! and validates the generation, exactly like a seqlock read; a page that
//! was reused in the meantime shows a newer generation and the read reports
//! [`ReadError::Lapped`] — wraparound is detected identically to queue
//! lapping, never silently.
//!
//! Structurally this is the broadcast ring minus the subscriber cursor: one
//! writer allocates pages round-robin and derives each page's generation
//! from its position, so pages need no shared allocation state at all — the
//! only cross-core traffic is the payload itself. Capacity is the lap
//! distance: a handle stays readable until the writer has published
//! `capacity` further payloads, so slow observability readers copy out
//! immediately and size the arena for the worst stall they must survive.
//!
//! Causality note (why readers can trust a received handle): `publish`
//! completes the page's seqlock write — whose final version store is
//! `Release` — *before* returning the handle, and every transport a handle
//! legally travels through (SPSC ring, broadcast ring, snapshot cell)
//! publishes with `Release` and receives with `Acquire`. A reader that
//! obtained a handle through one of those therefore always observes the
//! page at the handle's generation or newer — `Empty` is impossible for a
//! transported handle and would indicate a protocol bug (the loom model in
//! `tests/loom_models.rs` checks this chain).

use core::sync::atomic::AtomicBool;
use core::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;

use crate::seqlock::{ReadError, Seqlock};

/// Reference to a published payload: which page, and the seqlock generation
/// the page must still show for the payload to be intact. 16 bytes, `Copy` —
/// embed it in ring messages (within the 64-byte control-line budget, D4).
///
/// The `Default` handle is *null*: generation 0 is never produced by
/// `publish` (the first write of any page yields generation 2), so reading
/// it returns [`ReadError::Empty`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(C)]
pub struct ArenaHandle {
    generation: u64,
    page: u32,
    // Explicit, always-zero: seqlock payloads must have no padding bytes
    // (implicit padding is uninitialized memory, which the atomic word
    // copies may not read — see the Seqlock payload contract).
    _pad: u32,
}

impl ArenaHandle {
    /// Page index this handle points into (diagnostics only).
    pub fn page(&self) -> u32 {
        self.page
    }

    /// Generation the page must show for this handle to be live
    /// (diagnostics only).
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

#[repr(C)]
struct Shared<T> {
    writer_taken: AtomicBool,
    mask: u64,
    shift: u32, // log2(capacity)
    pages: Box<[Seqlock<T>]>,
}

/// Handle to an arena. Cheap to clone; clone it to hand out read capability
/// to other threads.
pub struct Arena<T> {
    sh: Arc<Shared<T>>,
}

impl<T> Clone for Arena<T> {
    fn clone(&self) -> Self {
        Self { sh: self.sh.clone() }
    }
}

/// The unique writing half. Obtained exactly once per arena.
pub struct ArenaWriter<T> {
    sh: Arc<Shared<T>>,
    next: u64, // monotonic publish counter; page = next & mask
}

impl<T: Copy + Default> Arena<T> {
    /// Create an arena. `capacity` (page count) is rounded up to a power of
    /// two (minimum 2). Sizing note: capacity is the lap distance — every
    /// handle outstanding longer than `capacity` publishes reads as lapped.
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(2).next_power_of_two();
        let pages = (0..cap)
            .map(|_| Seqlock::new(T::default()))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Self {
            sh: Arc::new(Shared {
                writer_taken: AtomicBool::new(false),
                mask: cap as u64 - 1,
                shift: cap.trailing_zeros(),
                pages,
            }),
        }
    }

    /// Take the unique writer. Panics on a second call — single-writer
    /// discipline is structural, not conventional (architecture D2).
    pub fn writer(&self) -> ArenaWriter<T> {
        assert!(
            !self.sh.writer_taken.swap(true, Relaxed),
            "Arena::writer: arenas have exactly one writer (architecture D2)"
        );
        ArenaWriter {
            sh: self.sh.clone(),
            next: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        (self.sh.mask + 1) as usize
    }
}

impl<T: Copy> Arena<T> {
    /// Copy the payload `handle` refers to into `out`, validating the
    /// generation after copy-out.
    ///
    /// - `Ok(())` — `out` holds exactly the payload that was published with
    ///   this handle.
    /// - `Err(Lapped)` — the writer has since reused the page; the payload
    ///   is gone and `out` is unspecified. Loss is reported, never silent.
    /// - `Err(Empty)` — the page has not reached this generation: a null
    ///   ([`ArenaHandle::default`]) or forged handle. Cannot occur for a
    ///   handle received through a `Release`/`Acquire` transport (see module
    ///   docs).
    ///
    /// Panics if `handle.page` is out of range (a corrupt handle — pages are
    /// never removed, so a writer-produced handle always indexes in range).
    #[inline]
    pub fn read(&self, handle: ArenaHandle, out: &mut T) -> Result<(), ReadError> {
        // Generation 0 is the null handle. Without this guard it would
        // "succeed" against a never-written page (whose seqlock version
        // really is 0) and hand back the default payload as if published.
        if handle.generation == 0 {
            return Err(ReadError::Empty);
        }
        self.sh.pages[handle.page as usize].read_expected(handle.generation, out)
    }
}

/// Generation page `(pos & mask)` carries once payload `pos` is published:
/// two per completed lap, and the first lap leaves generation 2 (same
/// derivation as the broadcast ring's slot version).
#[inline(always)]
fn generation(pos: u64, shift: u32) -> u64 {
    ((pos >> shift) + 1) << 1
}

impl<T: Copy> ArenaWriter<T> {
    /// Publish a payload into the next page and return its handle. The page
    /// write completes before the handle exists, so the handle may be sent
    /// over any ring immediately. Never blocks: old payloads are overwritten
    /// and their handles invalidated (detectably) instead.
    #[inline]
    pub fn publish(&mut self, value: &T) -> ArenaHandle {
        let idx = (self.next & self.sh.mask) as usize;
        self.sh.pages[idx].write(value);
        let h = ArenaHandle {
            generation: generation(self.next, self.sh.shift),
            page: idx as u32,
            _pad: 0,
        };
        self.next += 1;
        h
    }

    /// Payloads published so far.
    pub fn count(&self) -> u64 {
        self.next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publish_read_roundtrip() {
        let arena = Arena::<[u64; 16]>::new(4); // 128 B pages
        let mut w = arena.writer();
        let h = w.publish(&[7u64; 16]);
        assert_eq!(h.page(), 0);
        assert_eq!(h.generation(), 2);
        let mut out = [0u64; 16];
        arena.read(h, &mut out).unwrap();
        assert_eq!(out, [7u64; 16]);
    }

    #[test]
    fn null_handle_reads_empty() {
        let arena = Arena::<u64>::new(4);
        let _w = arena.writer();
        let mut out = 0u64;
        assert_eq!(
            arena.read(ArenaHandle::default(), &mut out),
            Err(ReadError::Empty)
        );
    }

    #[test]
    fn handles_live_until_lapped() {
        let arena = Arena::<u64>::new(4);
        let mut w = arena.writer();
        let handles: Vec<_> = (0..4).map(|i| w.publish(&i)).collect();
        let mut out = 0u64;
        for (i, h) in handles.iter().enumerate() {
            arena.read(*h, &mut out).unwrap();
            assert_eq!(out, i as u64);
        }
        // fifth publish reuses page 0: exactly the oldest handle dies
        let h4 = w.publish(&4);
        assert_eq!(h4.page(), 0);
        assert_eq!(h4.generation(), 4); // second lap of page 0
        assert_eq!(arena.read(handles[0], &mut out), Err(ReadError::Lapped));
        for (i, h) in handles.iter().enumerate().skip(1) {
            arena.read(*h, &mut out).unwrap();
            assert_eq!(out, i as u64);
        }
        arena.read(h4, &mut out).unwrap();
        assert_eq!(out, 4);
    }

    #[test]
    fn capacity_rounds_to_power_of_two() {
        assert_eq!(Arena::<u8>::new(0).capacity(), 2);
        assert_eq!(Arena::<u8>::new(5).capacity(), 8);
    }

    #[test]
    #[should_panic(expected = "exactly one writer")]
    fn second_writer_panics() {
        let arena = Arena::<u64>::new(2);
        let _w1 = arena.writer();
        let _w2 = arena.writer();
    }
}
