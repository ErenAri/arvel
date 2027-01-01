#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(realpath "$here/../..")
arvel=${ARVEL:-"$root/target/release/arvel"}
out=$(mktemp -d)
trap 'rm -rf -- "$out"' EXIT
mkdir "$out/src"
cp "$here/src/limits.arvel.impl" "$out/src/"
import_api() {
    python3 "$root/tools/import_c_api.py" "$1" limit_value --module migration::limits
}
import_api "$here/legacy.h" > "$out/src/limits.arvel.api"
for arg in 'int32_t x' 'int64_t *x' 'int64_t x, ...'; do
    printf '#include <stdint.h>\nint64_t limit_value(%s);\n' "$arg" > "$out/unsupported.h"
    if import_api "$out/unsupported.h" > /dev/null 2>"$out/error"; then exit 1; fi
    grep -Eq 'unsupported ABI|plain external prototype' "$out/error"
done
for kind in cdylib staticlib; do
    ext=so
    if [[ $kind == staticlib ]]; then ext=a; fi
    ARVEL_BUILD_DIR="$out/$kind" "$arvel" build "$out/src" --release --lib --no-alloc --no-block \
        --crate-type="$kind" --emit-c-header "$out/generated.h" --out "$out/liblimits.$ext"
done
# An incompatible consumer declaration must be caught before linking.
printf '#include <generated.h>\nint32_t limit_value(int64_t,int64_t,int64_t);\n' > "$out/bad.c"
if clang -fsyntax-only -I"$out" "$out/bad.c" 2>"$out/error"; then exit 1; fi
grep -q 'conflicting types' "$out/error"
for mode in legacy shared static rollback; do
    lib=
    case "$mode" in
        shared) lib="$out/liblimits.so";;
        static) lib="$out/liblimits.a";;
    esac
    echo "Testing $mode"
    cmake -S "$here" -B "$out/cmake" -G Ninja -DARVEL_LIBRARY="$lib"
    cmake --build "$out/cmake"
    ctest --test-dir "$out/cmake" --output-on-failure
    if [[ $mode == shared ]]; then
        # Keep the consumers unchanged and replace only the library.
        readelf -d "$out/cmake/host_c" | grep 'NEEDED.*liblimits.so'
        cp "$out/liblimits.so" "$out/original.so"
        sed 's/if value < low/if low > value/;s/if value > high/if high < value/' \
            "$here/src/limits.arvel.impl" > "$out/src/limits.arvel.impl"
        ARVEL_BUILD_DIR="$out/upgrade" "$arvel" build "$out/src" --lib --crate-type=cdylib \
            --emit-c-header "$out/upgrade.h" --out "$out/liblimits.so"
        cmp "$out/generated.h" "$out/upgrade.h"
        if cmp -s "$out/original.so" "$out/liblimits.so"; then exit 1; fi
        ctest --test-dir "$out/cmake" --output-on-failure
        cp "$out/original.so" "$out/liblimits.so"
        ctest --test-dir "$out/cmake" --output-on-failure
    fi
    meson setup "$out/meson-$mode" "$here" -Darvel_library="$lib"
    meson test -C "$out/meson-$mode" --print-errorlogs
done
