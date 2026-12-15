# Chapter 1: Getting Started with ARVEL

ARVEL (*Arenas, Regions, Value Exclusivity, and Leaf-compilation*) is a GC-free, memory-safe systems programming language engineered for massive codebases (1M–10M+ LOC) where compile latency, predictable runtime performance, and cancellation-safe concurrency matter equally.

## 1.1 Installing & Verifying the Toolchain

The unified `arvel` toolchain ships as a single CLI (`arvel`) paired with the language server (`arvel-lsp`), the standard library (`std/`), and the C11 runtime (`runtime/`).

```sh
arvel --help
```

## 1.2 Creating Your First Project

Scaffold a new binary package with `arvel new`:

```sh
arvel new hello
cd hello
```

This creates a standard `.arvel.api` / `.arvel.impl` layout with a `arvel.toml` manifest:

```text
hello/
├── arvel.toml
└── src/
    ├── main.arvel.api
    └── main.arvel.impl
```

`arvel.toml` declares package metadata and local path dependencies:

```toml
[package]
name = "hello"
version = "0.1.0"
edition = "2026"
```

## 1.3 Format, Document, Build, and Run

Every subcommand auto-discovers `arvel.toml` from the current directory or any ancestor:

```sh
arvel fmt --check        # verify canonical 4-space formatting
arvel doc                # generate static HTML docs from .arvel.api only
arvel check              # type-check + MVS exclusivity + arena freeze check
arvel build              # compile via Tier-1 dev backend (TPDE-LLVM on Linux)
arvel run                # compile and execute
arvel build --release    # compile via Tier-2 LLVM -O2/-O3 + ThinLTO
```

Running `arvel build` or `arvel check` inside a manifest workspace automatically writes a deterministic BLAKE3 `arvel.lock`. Pass `--locked` in CI to fail fast if any package or path dependency changed without updating the lockfile.

## 1.4 Debug Info & IDE Setup

- Pass `-g` (or `--debug-info`) to emit Split DWARF (`.dwo` on Linux ELF) or CodeView (Windows MSVC) debug info with full local-variable inspection in `gdb`/`lldb`.
- Pass `--error-format=json` for machine-readable diagnostics.
- Install the VS Code extension from `editors/vscode/` and point `arvel.lsp.path` to `arvel-lsp` for live diagnostics, hover, go-to-definition, completion, document symbols, and format-on-save.
