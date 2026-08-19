# Dragon

A low-latency trading engine in Rust — a from-scratch redesign that studies
[Mantra](https://louisponet.github.io/blog), takes what its architecture got
right, and targets the gaps with 2026 known-better practice. Software-only
tier by choice: standard kernel networking; kernel-bypass and FPGA are out
of scope.

## Lineage and attribution

Dragon exists because of **Louis Ponet**'s blog series on Mantra, his HFT
engine — the best public walkthrough of a production-grade inter-core
communication layer we know of:

- The blog: <https://louisponet.github.io/blog> (start with *Hello World,
  this is Mantra* and the two *Inter Core Communication* posts)
- His companion code: [ma_ipc](https://github.com/louisponet/ma_ipc),
  [ma_timing](https://github.com/louisponet/ma_timing),
  [blog source](https://github.com/louisponet/blog)
- The production descendant:
  [gattaca-com/flux](https://github.com/gattaca-com/flux) (Ponet is the top
  contributor)

The blog posts themselves are **not** redistributed in this repository —
read them at the source.

## Layout

| Path | What |
|------|------|
| `docs/architecture.org` | The design: Mantra assessment, decisions D1–D10, M0–M5 roadmap with exit benchmarks |
| `crates/dragon-icc` | M0: the inter-core communication layer (see its README) |
| `docs/homelab-bench.org` | Runbook for the pinned-Linux M0 exit-criteria benchmark run |
| `tools/verify.sh` | The one-command verification gate |

## Status

M0 (ICC layer) is code-complete; `tools/verify.sh` is green — unit and
integration suites, loom protocol models, miri, and asm snapshot checks.
Remaining for M0 exit: the pinned Linux benchmark run
(`docs/homelab-bench.org`).

## Verifying

```sh
tools/verify.sh            # full gate: tests + loom + asm snapshots + miri
tools/verify.sh --quick    # skip miri (slowest stage)
DRAGON_STRESS_MS=5000 cargo test --release --test torn_read --test arena_integrity
```
