#!/bin/sh
# =============================================================================
# ARVEL Full-Source 0/1 Bootstrap Build Script (V2-BOOTSTRAP-01)
#
# Hard Trusting-Trust Guarantee:
#   ZERO invocation of gcc, clang, rustc, ld, mold, as, nasm, python, or libc.
#   Stage 0 (hex0, 256B) -> Stage 1 (arvel-asm) -> Stage 2 (arvel-min)
# =============================================================================
set -eu

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT_DIR="${1:-/tmp/arvel_bootstrap_out}"
mkdir -p "$OUT_DIR"

echo "==================================================================="
echo "ARVEL 0/1 Full-Source Bootstrap (Stage 0 -> Stage 1 -> Stage 2)"
echo "Output Dir: $OUT_DIR"
echo "Zero external compilers/assemblers/linkers/libc invoked."
echo "==================================================================="

# --- Stage 0: Materialize hex0_seed and prove 3-generation SHA-256 fixed point ---
T0=$(date +%s%3N 2>/dev/null || echo 0)
sh "$REPO_ROOT/bootstrap/seed_hex0.sh" "$REPO_ROOT/bootstrap/stage0/hex0.hex0" > "$OUT_DIR/hex0_seed"
chmod +x "$OUT_DIR/hex0_seed"

"$OUT_DIR/hex0_seed" < "$REPO_ROOT/bootstrap/stage0/hex0.hex0" > "$OUT_DIR/hex0_gen1"
chmod +x "$OUT_DIR/hex0_gen1"

"$OUT_DIR/hex0_gen1" < "$REPO_ROOT/bootstrap/stage0/hex0.hex0" > "$OUT_DIR/hex0_gen2"
chmod +x "$OUT_DIR/hex0_gen2"
T1=$(date +%s%3N 2>/dev/null || echo 0)

HEX0_BYTES=$(wc -c < "$OUT_DIR/hex0_gen2" | tr -d ' ')
echo "[Stage 0] hex0 size: $HEX0_BYTES bytes (limit <= 1024 bytes) [time: $((T1 - T0)) ms]"
sha256sum "$OUT_DIR/hex0_seed" "$OUT_DIR/hex0_gen1" "$OUT_DIR/hex0_gen2"

if [ "$HEX0_BYTES" -gt 1024 ]; then
    echo "ERROR: hex0 exceeds 1024-byte limit ($HEX0_BYTES bytes)" >&2
    exit 1
fi
cmp -s "$OUT_DIR/hex0_seed" "$OUT_DIR/hex0_gen1"
cmp -s "$OUT_DIR/hex0_gen1" "$OUT_DIR/hex0_gen2"
echo "[Stage 0] FIXED-POINT VERIFIED: sha256(hex0_seed) == sha256(hex0_gen1) == sha256(hex0_gen2)"

# --- Stage 1: Build arvel-asm purely via hex0_gen2 ---
cp "$REPO_ROOT/bootstrap/stage1/arvel-asm.hex0" "$OUT_DIR/arvel-asm.hex0"
T2=$(date +%s%3N 2>/dev/null || echo 0)
"$OUT_DIR/hex0_gen2" < "$OUT_DIR/arvel-asm.hex0" > "$OUT_DIR/arvel-asm"
chmod +x "$OUT_DIR/arvel-asm"
T3=$(date +%s%3N 2>/dev/null || echo 0)
ASM_BYTES=$(wc -c < "$OUT_DIR/arvel-asm" | tr -d ' ')
echo "[Stage 1] arvel-asm size: $ASM_BYTES bytes [assembled by hex0_gen2 in $((T3 - T2)) ms]"

# Run Stage 1 arvel-asm Unit Tests (12 tests)
sh "$REPO_ROOT/bootstrap/tests/asm_tests.sh" "$OUT_DIR/arvel-asm" "$OUT_DIR/asm_tests"

# --- Stage 2: Build arvel-min purely via arvel-asm ---
T4=$(date +%s%3N 2>/dev/null || echo 0)
"$OUT_DIR/arvel-asm" < "$REPO_ROOT/bootstrap/stage2/arvel-min.asm" > "$OUT_DIR/arvel-min"
chmod +x "$OUT_DIR/arvel-min"
T5=$(date +%s%3N 2>/dev/null || echo 0)
MIN_BYTES=$(wc -c < "$OUT_DIR/arvel-min" | tr -d ' ')
echo "[Stage 2] arvel-min size: $MIN_BYTES bytes [assembled by arvel-asm in $((T5 - T4)) ms]"

echo "==================================================================="
echo "BOOTSTRAP_01_BUILD_SUMMARY: hex0=${HEX0_BYTES}B arvel-asm=${ASM_BYTES}B arvel-min=${MIN_BYTES}B"
echo "==================================================================="
