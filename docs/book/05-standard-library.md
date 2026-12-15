# Chapter 5: The Standard Library

`std/` contains 10 modules, each an `.arvel.api` / `.arvel.impl` pair (20 files), written in ARVEL on top of a small C11 platform layer (`runtime/arvel_rt.c`, `runtime/arvel_pal.c`).

## 5.1 Modules

| Module | Main items |
| :--- | :--- |
| `std::vec` | `Vec`; `vec_new`, `vec_with_capacity`, `vec_len`, `vec_is_empty`, `vec_push`, … |
| `std::str` | `String`, `SplitPair`; `str_new`, `str_from_cstr`, `str_from_bytes`, `utf8_is_valid`, … |
| `std::map` | `HashMap`; `map_new`, `map_with_capacity`, `map_len`, `map_insert`, `map_get`, … |
| `std::fmt` | `format_i64`, `format_hex` |
| `std::io` | `print`, `println`, `eprintln`, `stdout_write`, `stderr_write`, `stdin_read` |
| `std::fs` | `fs_read_to_string`, `fs_write_all`, `fs_exists`, `fs_remove_file` |
| `std::env` | `env_argc`, `env_arg`, `env_var` |
| `std::time` | `Instant`; `instant_now`, `instant_elapsed_ns` |
| `std::sync` | `Mutex`, `Channel`; `mutex_*`, cancellable `chan_send` / `chan_recv` |
| `std::net` | `TcpListener`, `TcpStream`; `tcp_bind`, `tcp_accept`, `tcp_connect`, `tcp_read`, `tcp_write_all`, … |

Fallible operations return `Result[i64, i64]` and compose with `?`.

## 5.2 Importing

```arvel
import std::vec::Vec;
import std::map::HashMap;
import std::fmt::format_i64;
```

An `import std::<module>::…` line makes the compiler load that module's `.arvel.api` and `.arvel.impl` from the `std/` directory (located via `ARVEL_STD_DIR`, the current/parent directories, or next to the `arvel` binary). Imports are always explicit — wildcard imports are rejected (`E-SYN-004`).

## 5.3 API Docs

```sh
arvel doc std --out target/std-doc
```

This writes static HTML plus `search-index.json` for all 10 modules. `arvel doc` reads only `.arvel.api` files; its report prints `impl_files_read=0`, and the V3-BATCH-3 test suite asserts it.
