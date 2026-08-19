//! Latest-value snapshot store (architecture D1) — Dragon's equivalent of
//! Mantra's `SeqlockVector`: an indexed array of seqlocked cells where only
//! the newest value per cell matters (ideal positions, config, health).
//!
//! Conflation is the point: a writer may overwrite a cell many times between
//! reads, and readers always get the freshest coherent value. Each cell is
//! padded to 128 B because *different* cells are written by different cores
//! (unlike ring slots, which one producer writes sequentially).

use crate::pad::Padded;
use crate::seqlock::Seqlock;

/// Fixed-size array of independently seqlocked values.
///
/// Writer discipline: one writer **per cell** (different cells may have
/// different writers). Readers are unrestricted.
pub struct SnapshotStore<T> {
    cells: Box<[Padded<Seqlock<T>>]>,
}

impl<T: Copy + Default> SnapshotStore<T> {
    pub fn new(len: usize) -> Self {
        Self {
            cells: (0..len)
                .map(|_| Padded(Seqlock::new(T::default())))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        }
    }
}

impl<T: Copy> SnapshotStore<T> {
    /// Publish a new value for cell `i`. Single writer per cell.
    #[inline]
    pub fn write(&self, i: usize, value: &T) {
        self.cells[i].0.write(value);
    }

    /// Read the latest coherent value of cell `i`. Spins only while a write
    /// to that same cell is in flight.
    #[inline]
    pub fn read(&self, i: usize, out: &mut T) {
        self.cells[i].0.read(out);
    }

    /// Version of cell `i` — even, and monotonically increasing with every
    /// write. Lets readers skip work when nothing changed.
    #[inline]
    pub fn version(&self, i: usize) -> u64 {
        self.cells[i].0.version()
    }

    pub fn len(&self) -> usize {
        self.cells.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflates_to_latest() {
        let store = SnapshotStore::<[i64; 4]>::new(8);
        let mut out = [0i64; 4];
        store.write(3, &[1, 2, 3, 4]);
        store.write(3, &[5, 6, 7, 8]);
        store.read(3, &mut out);
        assert_eq!(out, [5, 6, 7, 8]);
        assert_eq!(store.version(3), 4);
        assert_eq!(store.version(0), 0);
    }
}
