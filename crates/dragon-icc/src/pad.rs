//! Cache-line padding.

/// Pads and aligns `T` to 128 bytes — two cache lines, not one, because
/// Intel's adjacent-line prefetcher pulls 64-byte lines in pairs, so
/// 64-byte-padded neighbors still false-share (same reasoning as
/// `crossbeam_utils::CachePadded` on x86-64/aarch64).
///
/// Use for index/counter fields written by different cores. Do NOT wrap
/// sequentially-accessed ring slots in this: for those, the adjacent-line
/// prefetcher helps.
#[derive(Debug, Default)]
#[repr(align(128))]
pub struct Padded<T>(pub T);

impl<T> core::ops::Deref for Padded<T> {
    type Target = T;
    #[inline(always)]
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> core::ops::DerefMut for Padded<T> {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padded_is_two_lines() {
        assert_eq!(core::mem::align_of::<Padded<u64>>(), 128);
        assert_eq!(core::mem::size_of::<Padded<u64>>(), 128);
    }
}
