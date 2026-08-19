//! Raw cycle-counter clock.
//!
//! x86_64: `rdtsc` (invariant TSC assumed — check `constant_tsc` in
//! /proc/cpuinfo on the target box). aarch64: `cntvct_el0`, the generic
//! timer, which is architecturally global across cores and constant-rate
//! (24 MHz on Apple Silicon — ~41.7 ns resolution, fine for development,
//! coarse for single-shot hop timing; batch samples there).
//!
//! Two stamping flavors, per architecture doc D6:
//! - [`Clock::raw`] — unserialized, cheapest, for production telemetry.
//! - [`Clock::raw_serialized_start`] / [`Clock::raw_serialized_stop`] — the
//!   benchmark-harness variant that orders surrounding instructions
//!   (lfence/rdtscp on x86, isb on aarch64). Never on the hot path.

/// Calibrated cycle clock. Construction measures/reads the tick rate;
/// stamping is static and free of state.
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    ticks_per_ns: f64,
}

impl Clock {
    /// Calibrate. On aarch64 reads the architected counter frequency
    /// register (exact); on x86_64 measures against the OS monotonic clock
    /// for ~50 ms.
    pub fn new() -> Self {
        Self {
            ticks_per_ns: Self::calibrate(),
        }
    }

    /// Raw counter read: compiler-ordered (the stamp cannot be moved across
    /// other code at compile time) but NOT hardware-serialized — the CPU may
    /// still overlap it with in-flight instructions. Right for telemetry;
    /// wrong for measuring sub-50 ns regions, where the serialized pair
    /// below must be used.
    #[inline(always)]
    pub fn raw() -> u64 {
        #[cfg(target_arch = "x86_64")]
        {
            use core::sync::atomic::{compiler_fence, Ordering};
            compiler_fence(Ordering::SeqCst);
            let t = unsafe { core::arch::x86_64::_rdtsc() };
            compiler_fence(Ordering::SeqCst);
            t
        }
        #[cfg(target_arch = "aarch64")]
        {
            let v: u64;
            // no `nomem`: the asm block is a compiler memory barrier
            unsafe {
                core::arch::asm!("mrs {v}, cntvct_el0", v = out(reg) v,
                                 options(nostack, preserves_flags));
            }
            v
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        {
            compile_error!("dragon-icc clock: unsupported architecture")
        }
    }

    /// Serialized stamp for the *start* of a measured region: nothing that
    /// follows may begin before the stamp is taken.
    #[inline(always)]
    pub fn raw_serialized_start() -> u64 {
        #[cfg(target_arch = "x86_64")]
        unsafe {
            core::arch::x86_64::_mm_lfence();
            let t = core::arch::x86_64::_rdtsc();
            core::arch::x86_64::_mm_lfence();
            t
        }
        #[cfg(target_arch = "aarch64")]
        {
            unsafe { core::arch::asm!("isb", options(nomem, nostack, preserves_flags)) };
            Self::raw()
        }
    }

    /// Serialized stamp for the *end* of a measured region: waits for all
    /// prior instructions to complete before stamping.
    #[inline(always)]
    pub fn raw_serialized_stop() -> u64 {
        #[cfg(target_arch = "x86_64")]
        unsafe {
            let mut aux = 0u32;
            let t = core::arch::x86_64::__rdtscp(&mut aux as *mut u32);
            core::arch::x86_64::_mm_lfence();
            t
        }
        #[cfg(target_arch = "aarch64")]
        {
            unsafe { core::arch::asm!("isb", options(nomem, nostack, preserves_flags)) };
            Self::raw()
        }
    }

    /// Convert a tick delta to nanoseconds.
    #[inline(always)]
    pub fn ns(&self, ticks: u64) -> f64 {
        ticks as f64 / self.ticks_per_ns
    }

    /// One tick in nanoseconds (the clock's *unit*; see
    /// [`Clock::measure_step_ticks`] for the real granularity).
    pub fn resolution_ns(&self) -> f64 {
        1.0 / self.ticks_per_ns
    }

    /// Measure the counter's *effective* step: the smallest nonzero delta
    /// between consecutive reads. Some hosts report fine units but advance
    /// coarsely (e.g. Apple Silicon: 1 GHz units, ~24 MHz stepping — a ~42
    /// tick step). Intervals below one step cannot be judged single-shot.
    pub fn measure_step_ticks() -> u64 {
        let mut step = u64::MAX;
        for _ in 0..10_000 {
            let a = Self::raw();
            let b = Self::raw();
            let d = b.wrapping_sub(a);
            if d > 0 && d < step {
                step = d;
            }
        }
        if step == u64::MAX {
            1
        } else {
            step
        }
    }

    /// Ticks per nanosecond (rate).
    pub fn ticks_per_ns(&self) -> f64 {
        self.ticks_per_ns
    }

    fn calibrate() -> f64 {
        #[cfg(target_arch = "aarch64")]
        {
            let freq: u64;
            unsafe {
                core::arch::asm!("mrs {f}, cntfrq_el0", f = out(reg) freq,
                                 options(nomem, nostack, preserves_flags));
            }
            freq as f64 / 1e9
        }
        #[cfg(target_arch = "x86_64")]
        {
            use std::time::{Duration, Instant};
            let t0 = Instant::now();
            let c0 = Self::raw();
            while t0.elapsed() < Duration::from_millis(50) {
                core::hint::spin_loop();
            }
            let c1 = Self::raw();
            let dt = t0.elapsed();
            (c1.wrapping_sub(c0)) as f64 / dt.as_nanos() as f64
        }
    }
}

impl Default for Clock {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg_attr(miri, ignore = "cycle-counter asm cannot be interpreted")]
    fn monotonic_and_calibrated() {
        let clock = Clock::new();
        assert!(clock.ticks_per_ns() > 0.001, "implausible tick rate");
        let a = Clock::raw();
        std::thread::sleep(std::time::Duration::from_millis(10));
        let b = Clock::raw();
        let ns = clock.ns(b - a);
        assert!((5e6..5e8).contains(&ns), "10ms measured as {ns} ns");
    }
}
