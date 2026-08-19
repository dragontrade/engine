//! dragon-icc — the Dragon engine's inter-core communication layer (M0).
//!
//! Design rationale lives in `docs/architecture.org` (D1–D3, D6). The short
//! version:
//!
//! - [`seqlock::Seqlock`] — single-writer seqlock whose data copies are
//!   byte-wise-atomic (P1478-style), so the primitive is sound under the Rust
//!   memory model, not just "works on x86-TSO". Fences follow the Linux
//!   kernel seqcount protocol and compile to nothing on x86.
//! - [`spsc`] — lossless point-to-point ring with cached indices and batch
//!   drain; the workhorse of the order path. Backpressure, never loss.
//! - [`broadcast`] — single-writer fan-out ring of seqlocks (Mantra/flux
//!   shape); consumers share nothing, can be lapped, and detect it. The
//!   market-data plane. Lossy by design, loss is *accounted*.
//! - [`snapshot::SnapshotStore`] — latest-value slots (SeqlockVector
//!   equivalent) for conflating state like ideal positions.
//! - [`arena::Arena`] — generation-stamped pages for bulk payloads (book
//!   snapshots, depth updates); rings carry 16 B handles, readers validate
//!   the generation after copy-out, reuse is detected as lapping (D4).
//! - [`clock`] — raw cycle counter (rdtsc / cntvct_el0) + calibration.
//!
//! Single-writer discipline (architecture D2) is enforced by API shape:
//! producers/publishers are owned handles obtained exactly once.

#![deny(unsafe_op_in_unsafe_fn)]

pub mod affinity;
pub mod arena;
pub mod broadcast;
pub mod clock;
pub mod pad;
pub mod seqlock;
pub mod snapshot;
pub mod spsc;

pub use arena::{Arena, ArenaHandle, ArenaWriter};
pub use broadcast::{Bus, DrainReport, Publisher, RecvError, Subscriber};
pub use clock::Clock;
pub use pad::Padded;
pub use seqlock::{ReadError, Seqlock};
pub use snapshot::SnapshotStore;
pub use spsc::{channel, Consumer, Producer};
