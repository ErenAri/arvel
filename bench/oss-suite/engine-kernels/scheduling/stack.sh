#!/usr/bin/env bash
# Inspect a dfast/build_blocks.py output directory without rebuilding the library.
set -euo pipefail
if [[ $# != 1 ]]; then
    echo "usage: bash stack.sh BLOCK_BUILD_DIRECTORY" >&2
    exit 2
fi
build=$1
ir=("$build"/obj/*/block.arvel.impl.ll)
if [[ ${#ir[@]} != 1 || ! -f ${ir[0]} ]]; then
    echo "expected one DoubleFast IR file in $build/obj" >&2
    exit 1
fi
tmp=$(mktemp -d)
trap 'rm -f "$tmp"/block.s "$tmp"/block.o "$tmp"/assembled "$tmp"/original; rmdir "$tmp"' EXIT
clang -O3 -march=x86-64-v3 -fPIC -S -fverbose-asm "${ir[0]}" -o "$tmp/block.s"
clang -march=x86-64-v3 -c "$tmp/block.s" -o "$tmp/block.o"
objcopy -O binary -j .text "$tmp/block.o" "$tmp/assembled"
objcopy -O binary -j .text "$build/Arvel.o" "$tmp/original"
cmp "$tmp/assembled" "$tmp/original"
# Only report annotations if the reassembled instruction bytes match.
awk '
    /^arvel_double_fast:/ { active = 1; found = 1 }
    /^\.Lfunc_end/ { active = 0 }
    active && /subq.*%rsp$/ { print $0 }
    active && /#.*Spill/ { spills++ }
    active && /#.*Reload/ { reloads++ }
    END {
        if (!found) exit 1
        printf "static spills %d, reloads %d\n", spills, reloads
    }
' "$tmp/block.s"
