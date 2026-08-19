# dragon-icc

Dragon's inter-core communication layer (milestone M0): the primitives every
hot path rides on. No dependencies on the hot path, auditable in one
sitting.

- **`Seqlock`** — single-writer seqlock with byte-wise-atomic word copies
  (P1478-style), sound under the Rust memory model rather than
  "works on x86-TSO". Payloads must have no padding bytes (documented,
  miri-enforced).
- **`spsc`** — lossless bounded SPSC ring with cached indices and batch
  push/drain. Backpressure, never loss: the order path.
- **`broadcast`** — single-writer fan-out ring of seqlocks; subscribers
  share nothing, can be lapped, and detect it. Loss is accounted, never
  silent: the market-data plane.
- **`SnapshotStore`** — latest-value seqlocked cells for conflating state.
- **`arena`** — generation-stamped pages for bulk payloads; rings carry
  16-byte `(page, generation)` handles, readers validate the generation
  after copy-out, page reuse reads as lapping.
- **`Clock`** — raw cycle counter (`rdtsc` / `cntvct_el0`) + calibration.
- **`icc-bench`** — the benchmark rig (`doctor`, `spsc-rtt`, `spsc-tp`,
  `bcast-lat`, `bcast-fanout`, `all`) that prints the M0 exit criteria.

Verification: loom protocol models, torn-read and exact-sequence integrity
suites, miri (aliasing/uninit/races), and asm snapshot checks
(`tools/check-asm.sh`, blessed per target triple in `asm/`). Run everything
via `../../tools/verify.sh`.

## Attribution

The design lineage is **Louis Ponet**'s Mantra engine, documented in his
blog — <https://louisponet.github.io/blog> — particularly the two *Inter
Core Communication* posts, and his published code
([ma_ipc](https://github.com/louisponet/ma_ipc),
[gattaca-com/flux](https://github.com/gattaca-com/flux)). Where Dragon
deviates (sound atomic copies, structural single-writer handles, the bulk
arena, no MPMC), the reasoning is in `../../docs/architecture.org`.
