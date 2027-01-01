#!/usr/bin/env bash
set -euo pipefail
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
clang -std=c11 -O2 runtime/soa_generation_test.c -pthread -lm -o "$tmp/test"
for mode in capacity column growth; do
    expected=103
    if [[ $mode == column ]]; then expected=104; fi
    rc=0
    "$tmp/test" "$mode" || rc=$?
    if [[ $rc != "$expected" ]]; then
        echo "$mode trap expected $expected, got $rc" >&2
        exit 1
    fi
done
