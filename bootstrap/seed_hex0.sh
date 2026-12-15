#!/bin/sh
# Trivial 10-line POSIX hex0 seed materializer (zero gcc/clang/rustc/ld/python/libc).
# Strips '#' and ';' comments and whitespace from a .hex0 file and emits raw bytes.
set -eu
sed 's/[#;].*//' "$1" | tr -cd '0-9A-Fa-f' | fold -w2 | while IFS= read -r byte || [ -n "$byte" ]; do
    [ -n "$byte" ] || continue
    oct=$(printf '%03o' "0x$byte")
    printf "\\$oct"
done
