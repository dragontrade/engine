#!/usr/bin/env bash
# Asm snapshot check (architecture.org, Verification rig): disassemble the
# hot-path entry points at representative payload sizes (examples/asm_probe.rs)
# and diff against blessed snapshots, so a toolchain upgrade that reorders
# the seqlock protocol or de-optimizes the word copies fails loudly.
#
# Usage:
#   tools/check-asm.sh          # check against blessed snapshots (CI mode)
#   tools/check-asm.sh bless    # (re)bless snapshots for this host's target
#
# Snapshots are per-target-triple (asm/<triple>/<fn>.s): bless aarch64 on the
# dev Mac, x86_64 on the homelab (see docs/homelab-bench.org).
set -euo pipefail

MODE="${1:-check}"
CRATE_DIR="$(cd "$(dirname "$0")/.." && pwd)"
REPO_DIR="$(cd "$CRATE_DIR/../.." && pwd)"
TRIPLE="$(rustc -vV | sed -n 's/^host: //p')"
SNAP_DIR="$CRATE_DIR/asm/$TRIPLE"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

FNS="dragon_asm_seqlock_write_64 dragon_asm_seqlock_read_64 \
dragon_asm_seqlock_read_expected_64 dragon_asm_seqlock_write_512 \
dragon_asm_seqlock_read_512 dragon_asm_spsc_push_64 dragon_asm_spsc_drain_64"

# One codegen unit so every shim lands in a single .s file.
cd "$REPO_DIR"
# debuginfo=0: .loc directives embed source line numbers, which would make
# every unrelated edit a snapshot diff.
cargo rustc --release -p dragon-icc --example asm_probe --quiet -- \
    --emit "asm=$WORK_DIR/asm_probe.s" -C codegen-units=1 -C debuginfo=0

# Extract each shim body and normalize: drop cfi/debug directives and
# whole-line comments (`; %bb.0:` etc — never strip trailing text: on
# aarch64 `#` prefixes immediates, not comments), canonicalize
# compiler-numbered local labels (they shift when unrelated code is added;
# the instruction stream is the contract).
extract() { # $1 = function name
    awk -v fn="$1" '
        $0 ~ "^_?"fn":$" { grab = 1; next }
        grab && /\.cfi_endproc/ { exit }
        grab && /^[[:space:]]*\.(cfi|loc|file|p2align|globl|section|size|type)/ { next }
        grab { print }
    ' "$WORK_DIR/asm_probe.s" \
    | sed -E '/^[[:space:]]*([;#]|\/\/)/d; s/\.?LBB[0-9_]+/LBB/g; s/Lloh[0-9]+/Lloh/g; s/Ltmp[0-9]+/Ltmp/g; s/Lfunc_(begin|end)[0-9]+/Lfunc_\1/g; s/[[:space:]]+$//' \
    | sed '/^$/d'
}

status=0
for fn in $FNS; do
    extract "$fn" > "$WORK_DIR/$fn.s"
    if ! [ -s "$WORK_DIR/$fn.s" ]; then
        echo "FAIL  $fn: symbol not found in emitted asm" >&2
        status=1
        continue
    fi
    case "$MODE" in
        bless)
            mkdir -p "$SNAP_DIR"
            cp "$WORK_DIR/$fn.s" "$SNAP_DIR/$fn.s"
            echo "BLESSED  $fn ($(wc -l < "$SNAP_DIR/$fn.s" | tr -d ' ') lines, $TRIPLE)"
            ;;
        check)
            if ! [ -f "$SNAP_DIR/$fn.s" ]; then
                echo "FAIL  $fn: no blessed snapshot for $TRIPLE (run: tools/check-asm.sh bless)" >&2
                status=1
            elif diff -u "$SNAP_DIR/$fn.s" "$WORK_DIR/$fn.s" > "$WORK_DIR/$fn.diff"; then
                echo "PASS  $fn"
            else
                echo "FAIL  $fn: generated asm departed from blessed snapshot:" >&2
                cat "$WORK_DIR/$fn.diff" >&2
                status=1
            fi
            ;;
        *)
            echo "usage: $0 [check|bless]" >&2
            exit 2
            ;;
    esac
done
exit $status
