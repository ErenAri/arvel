# ARVEL for Visual Studio Code

Official syntax highlighting and LSP 3.17 language support for **ARVEL** (`.arvel.api` and `.arvel.impl`).

## Features
- TextMate syntax highlighting for `.arvel.api` / `.arvel.impl`, MVS parameter conventions (`let`, `inout`, `sink`, `yield`), `::[T]` generics, `.{ ... }` struct literals, `freeze`, and wrapping/saturating operators (`+%`, `+|`).
- Live incremental diagnostics, hover docs, go-to-definition, completion, document symbols, and canonical formatting via `arvel-lsp`.

## Setup
Ensure `arvel` and `arvel-lsp` are on your `PATH`, or configure `arvel.lsp.path` in VS Code Settings.
