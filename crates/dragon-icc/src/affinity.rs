//! Thread-to-core pinning (architecture D10).
//!
//! Real on Linux (`sched_setaffinity`); a reported no-op elsewhere so dev
//! machines (macOS) run the same binaries unpinned. The engine treats core
//! placement as configuration — benches read `DRAGON_PIN`, the runtime will
//! read its deployment map.

/// Pin the calling thread to one core.
#[cfg(target_os = "linux")]
pub fn pin_to_core(core: usize) -> std::io::Result<()> {
    // SAFETY: plain libc calls on a zeroed cpu_set_t; no aliasing.
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        libc::CPU_ZERO(&mut set);
        libc::CPU_SET(core, &mut set);
        if libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set) != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Pinning is unsupported on this OS; callers decide whether that is fatal.
#[cfg(not(target_os = "linux"))]
pub fn pin_to_core(_core: usize) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "thread pinning is only implemented on Linux",
    ))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn pin_to_core_zero_succeeds() {
        super::pin_to_core(0).unwrap();
    }
}
