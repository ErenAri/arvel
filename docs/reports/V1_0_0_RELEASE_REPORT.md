# ARVEL `v1.0.0` Official Release Report (`V1.0.0-RELEASE-CUT`)

- **Gate:** `V1.0.0-RELEASE-CUT` (Official ARVEL `v1.0.0` Version Stamp, Annotated Git Tag `v1.0.0`, Native Linux & Windows Release Bundles, 0/1 Bootstrap Source Kit, `SHA256SUMS.txt` & Public GitHub Release)
- **Release Commit SHA (`origin/main`):** `75ef47cc1a0d4fdde49409b00477429ce574abc5` (`75ef47c`)
- **Annotated Git Tag `v1.0.0` SHA:** `a6700fb64495aebc34533eecc419cbeb7e00f1d7` (pointing to `75ef47cc1a0d4fdde49409b00477429ce574abc5`)
- **Live Public GitHub Release URL:** `https://github.com/ErenAri/arvel/releases/tag/v1.0.0` (`draft: false`, `prerelease: false`, published `2026-12-22T18:42:41Z`)
- **Pre-Tag CI Verification Run (ALL 3/3 JOBS GREEN):** [`51136432345`](https://github.com/ErenAri/arvel/actions/runs/51136432345)
  - `Linux ELF (x86-64, Live C++20 TPDE-LLVM Tier-1 + LLVM -O3 Tier-2 + mold + Split DWARF)`: **GREEN (`11m34s`, Job `157920425642`)**
  - `Windows (x86-64 COFF, LLVM FastISel Tier-1 + LLVM -O3 Tier-2 + lld-link)`: **GREEN (`4m11s`, Job `157920425234`)**
  - `Linux ELF 0/1 Full Bootstrap (hex0 -> arvel-asm -> arvel-min -> arvel-self Gen1==Gen2 + Wheeler DDC + 46 Tests)`: **GREEN (`1m34s`, Job `157920424750`)**
- **Release Packaging Workflow Run (ALL 4/4 JOBS GREEN):** [`51139038074`](https://github.com/ErenAri/arvel/actions/runs/51139038074)
  - `Linux x86_64 Bundle (LLVM 22 + TPDE-LLVM + mold + Smoke Test)`: **GREEN (`1m06s`, Job `157929499914`)**
  - `Windows x86_64 Bundle (MSVC + FastISel + lld-link + Smoke Test)`: **GREEN (`1m17s`, Job `157929500626`)**
  - `0/1 Bootstrap Source Kit (Pure hex0 -> arvel_self Fixed-Point Verified)`: **GREEN (`7s`, Job `157929500408`)**
  - `Generate SHA256SUMS & Publish GitHub Release`: **GREEN (`13s`, Job `157930475052`)**

---

## 1. Zero-Churn Release Freeze Verification

Per `TURN-059` strict freeze rules, **zero** compiler optimizer passes, language semantics, runtime invariants (`INV-01`..`INV-15`, `P-01`..`P-15`), or benchmark kernels were modified. Commit `75ef47c` strictly touched:

- `Cargo.toml` & `Cargo.lock` (workspace package version `0.1.0` -> `1.0.0`)
- `crates/arvel-cli/src/main.rs` (`arvel --version` / `-V` / `version` printing `arvel 1.0.0`)
- `crates/arvel-lsp/src/main.rs` (`arvel-lsp --version` / `-V` printing `arvel-lsp 1.0.0`, `serverInfo.version` from `CARGO_PKG_VERSION`)
- `editors/vscode/package.json` (`"version": "1.0.0"`)
- `LICENSE` (dual `Apache-2.0 OR MIT` matching `Cargo.toml`)
- `CHANGELOG.md` (official `[1.0.0] — 2026-12-22` section with verified V9 CI Run `51052536497` metrics and Wheeler DDC digests)
- `README.md` (`v1.0.0` install & quick-start section referencing official GitHub Release bundles)
- `.github/workflows/release.yml` (reproducible native Linux, Windows, 0/1 Bootstrap packaging + smoke tests + `SHA256SUMS.txt` + GitHub Release publication)

---

## 2. Verbatim `gh release view v1.0.0` Asset List

| Asset | Size | Download URL |
| :--- | :---: | :--- |
| `arvel-v1.0.0-x86_64-unknown-linux-gnu.tar.gz` | `1,481,591` bytes | `https://github.com/ErenAri/arvel/releases/download/v1.0.0/arvel-v1.0.0-x86_64-unknown-linux-gnu.tar.gz` |
| `arvel-v1.0.0-x86_64-pc-windows-msvc.zip` | `1,305,966` bytes | `https://github.com/ErenAri/arvel/releases/download/v1.0.0/arvel-v1.0.0-x86_64-pc-windows-msvc.zip` |
| `arvel-v1.0.0-bootstrap-01-source.tar.gz` | `63,874` bytes | `https://github.com/ErenAri/arvel/releases/download/v1.0.0/arvel-v1.0.0-bootstrap-01-source.tar.gz` |
| `SHA256SUMS.txt` | `323` bytes | `https://github.com/ErenAri/arvel/releases/download/v1.0.0/SHA256SUMS.txt` |

```text
title:      ARVEL v1.0.0
tag:        v1.0.0
draft:      false
prerelease: false
author:     github-actions[bot]
created:    2026-12-22T18:41:03Z
published:  2026-12-22T18:42:41Z
url:        https://github.com/ErenAri/arvel/releases/tag/v1.0.0
asset:      arvel-v1.0.0-bootstrap-01-source.tar.gz
asset:      arvel-v1.0.0-x86_64-pc-windows-msvc.zip
asset:      arvel-v1.0.0-x86_64-unknown-linux-gnu.tar.gz
asset:      SHA256SUMS.txt
```

---

## 3. Verbatim `SHA256SUMS.txt` (Downloaded Live from `v1.0.0` Release)

```text
71199f37fde6b7c3ec199b0844d1b15d96ed6dc2dcdad3fe1a1a8c7b07bfad15  arvel-v1.0.0-x86_64-unknown-linux-gnu.tar.gz
bb925e1392143f58a1cb08d03754c8e602403dc20fc4c27697f7ae2fd3e68cb8  arvel-v1.0.0-x86_64-pc-windows-msvc.zip
9df6107821649e4424fbec9cc2318b289666ae6861686c3ec29b28cb92ef5579  arvel-v1.0.0-bootstrap-01-source.tar.gz
```

### 0/1 Trusting-Trust Bootstrap & Wheeler DDC Cryptographic Digests

- `hex0` (256 B fixed-point): `e4782a058855395070f016730b675432771983743dbfd7aebad951517bb09be4`
- `arvel_self` (101,213 B direct ELF64, `Gen1 == Gen2 == Wheeler DDC`): `990bd14ec87686e27095d52d08073477a21989ca98a4b35d40f85c8f3ffe829b`

---

## 4. Verbatim Extracted-Bundle Smoke-Test Logs (Run `51139038074`)

### Linux `x86_64` Extracted Tarball (`Job 157929499914`)

```text
LINUX_SMOKE_ARVEL_VERSION: arvel 1.0.0
LINUX_SMOKE_LSP_VERSION: arvel-lsp 1.0.0
Created binary package `hello` at /tmp/smoke-linux/hello
arvel fmt --check: all 2 file(s) formatted cleanly
arvel doc: generated 1 module(s), 2 item(s) (impl_files_read=0) -> /tmp/smoke-linux/hello/target/doc
LINUX_SMOKE_HELLO_RUN: 0x0000000000000000
LINUX_RELEASE_BUNDLE_SMOKE: OK
```

### Windows `x86_64` Extracted Zip (`Job 157929500626`)

```text
WINDOWS_SMOKE_ARVEL_VERSION: arvel 1.0.0
WINDOWS_SMOKE_LSP_VERSION: arvel-lsp 1.0.0
Created binary package `hello` at D:\a\_temp\smoke-win\hello
arvel fmt --check: all 2 file(s) formatted cleanly
arvel doc: generated 1 module(s), 2 item(s) (impl_files_read=0) -> D:\a\_temp\smoke-win\hello\target\doc
WINDOWS_SMOKE_HELLO_RUN: 0x0000000000000000
WINDOWS_RELEASE_BUNDLE_SMOKE: OK
```

---

## 5. Quality & Program Closure Summary

- **All 25/25 Engineering Gates (`V0 -> V9`) + `V1.0.0-RELEASE-CUT` Complete.**
- **Test Suite:** `777` workspace tests (Linux & Windows) + `46` Stage 3 bootstrap tests = **`823` total passing tests**, `0` clippy warnings, `1,030/1,030` differential fuzzer `0` divergences, `8/8` Linux TSan 0-race gates GREEN.
- **Public Release Live:** [`https://github.com/ErenAri/arvel/releases/tag/v1.0.0`](https://github.com/ErenAri/arvel/releases/tag/v1.0.0) with all 4 verified assets and cryptographic `SHA256SUMS.txt`.
