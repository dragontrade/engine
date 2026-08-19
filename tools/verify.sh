#!/usr/bin/env bash
# Dragon M0 verification gate — "all model checks green" (architecture.org,
# Verification rig + roadmap M0). One command, everything that must pass
# before benchmark numbers mean anything. CI will eventually run exactly
# this.
#
# Usage:
#   tools/verify.sh          # full gate (~2 min native + miri interpretation)
#   tools/verify.sh --quick  # skip miri (slowest stage) for inner-loop use
#   DRAGON_STRESS_MS=5000 tools/verify.sh   # longer torn-read/arena soaks
set -euo pipefail

cd "$(dirname "$0")/.."
QUICK="${1:-}"

step() { printf '\n=== %s ===\n' "$1"; }

step "unit + integration suites (release)"
cargo test --workspace --release

step "loom protocol models"
RUSTFLAGS="--cfg loom" cargo test -p dragon-icc --test loom_models --release

step "asm snapshots (hot-path instruction streams)"
crates/dragon-icc/tools/check-asm.sh

if [ "$QUICK" = "--quick" ]; then
    printf '\n--quick: skipping miri\n'
else
    step "miri (UB: aliasing, uninit reads, data races)"
    # Weak-memory (store-buffer) emulation is disabled: miri's is documented
    # to produce executions the C++ model forbids around fences (miri#2301,
    # partially fixed in miri#4057) and falsely "tears" the seqlock, whose
    # protocol is Boehm's fence construction. Ordering exploration is loom's
    # job (faithful fence semantics, exhaustive); miri's job here is
    # provenance/aliasing, uninit reads, and the vector-clock data-race
    # detector — all still active under this flag.
    MIRIFLAGS="-Zmiri-disable-weak-memory-emulation" cargo +nightly miri test -p dragon-icc
fi

printf '\nall model checks green\n'
