//! Monomorphized `#[no_mangle]` shims for the asm snapshot check
//! (`tools/check-asm.sh`; architecture.org, Verification rig).
//!
//! Each function pins one hot-path entry point at one representative
//! payload size so the generated machine code can be extracted by symbol
//! name and diffed against a blessed snapshot. A toolchain upgrade that
//! reorders the seqlock fence protocol or breaks the single-`mov` word
//! copies fails the diff loudly instead of silently costing nanoseconds
//! (or correctness on weak memory).
//!
//! Sizes: 64 B is the D4 control-line budget; 512 B is the size at which
//! the blog showed fence-less seqlocks actually tearing.

use dragon_icc::{spsc, Seqlock};

pub type Msg64 = [u64; 8]; // one cache line: the control-path budget (D4)
pub type Bulk512 = [u64; 64]; // bulk-payload page, the torn-read load-bearing size

#[no_mangle]
pub extern "C" fn dragon_asm_seqlock_write_64(l: &Seqlock<Msg64>, v: &Msg64) {
    l.write(v)
}

#[no_mangle]
pub extern "C" fn dragon_asm_seqlock_read_64(l: &Seqlock<Msg64>, out: &mut Msg64) {
    l.read(out)
}

#[no_mangle]
pub extern "C" fn dragon_asm_seqlock_read_expected_64(
    l: &Seqlock<Msg64>,
    expected: u64,
    out: &mut Msg64,
) -> i32 {
    match l.read_expected(expected, out) {
        Ok(()) => 0,
        Err(dragon_icc::ReadError::Empty) => 1,
        Err(dragon_icc::ReadError::Lapped) => 2,
    }
}

#[no_mangle]
pub extern "C" fn dragon_asm_seqlock_write_512(l: &Seqlock<Bulk512>, v: &Bulk512) {
    l.write(v)
}

#[no_mangle]
pub extern "C" fn dragon_asm_seqlock_read_512(l: &Seqlock<Bulk512>, out: &mut Bulk512) {
    l.read(out)
}

#[no_mangle]
pub extern "C" fn dragon_asm_spsc_push_64(p: &mut spsc::Producer<Msg64>, v: &Msg64) -> bool {
    p.try_push(*v).is_ok()
}

#[no_mangle]
pub extern "C" fn dragon_asm_spsc_drain_64(c: &mut spsc::Consumer<Msg64>) -> u64 {
    let mut acc = 0u64;
    c.drain(|m| acc = acc.wrapping_add(m[0]));
    acc
}

fn main() {
    // Keep the shims from being optimized out of the example binary; the
    // snapshot tool reads the emitted asm, this is never meaningfully run.
    let fns: &[*const ()] = &[
        dragon_asm_seqlock_write_64 as *const (),
        dragon_asm_seqlock_read_64 as *const (),
        dragon_asm_seqlock_read_expected_64 as *const (),
        dragon_asm_seqlock_write_512 as *const (),
        dragon_asm_seqlock_read_512 as *const (),
        dragon_asm_spsc_push_64 as *const (),
        dragon_asm_spsc_drain_64 as *const (),
    ];
    std::process::exit(std::hint::black_box(fns).len() as i32);
}
