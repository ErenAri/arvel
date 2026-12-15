# Chapter 4: Colorless Concurrency & Networking

ARVEL has no `async`/`await`, no `Pin`, and no future that can be silently dropped mid-operation (`P-15`). Concurrency is structured and colorless: any function can block, and every blocking operation takes an explicit cancellation token.

## 4.1 `task.scope`

All tasks are spawned inside a lexical scope that joins every child before it exits:

```arvel
task.scope(s) {
    s.spawn(fn() { /* child 1 */ });
    s.spawn(fn() { /* child 2 */ });
}
// Both children have finished here — always.
```

Children cannot outlive the scope, so there is no detached task to leak and no parent-drop that abandons a child halfway through a write (the failure class in Oxide RFD 400).

## 4.2 What May Cross a Spawn Boundary

The checker decides this from signatures and the local body only:

| Data | Allowed into a spawned task? |
| :--- | :--- |
| Value moved with `sink` | Yes — exactly one task owns it |
| Read-only alias from `freeze` | Yes — shared by all siblings, no locks or RC |
| `Shared[T]` | Yes — BRC handles cross-thread counting |
| `inout` place | No — `E-MEM-006` |
| `yield` projection | No — `E-MEM-005` / `E-MEM-007` |

```arvel
fn mutate(inout s: State) {}
fn bad(inout state: State) {
    task.scope(s) {
        s.spawn(fn() { mutate(inout state); });   // E-MEM-006
    }
}
```

## 4.3 Cancellation and Budgets

- Blocking operations take an explicit `cancel` argument and return a typed error (`NET_ERR_CANCELLED`, `CHAN_ERR_CANCELLED`) instead of being torn down from outside.
- The runtime gives each task a cooperative budget of 1024 ticks, so a CPU-bound loop yields and observes cancellation (the DataFusion starvation failure class).
- The reactor uses `epoll` + `eventfd` on Linux and `WSAPoll` + a per-socket loopback wake pair on Windows. Measured cancel-to-wakeup latency in V3-BATCH-2: 0.020 ms (Linux CI) and 0.150 ms (Windows).

## 4.4 `std::net` and `std::sync`

```arvel
pub fn tcp_bind(let port: i64) -> Result[i64, i64];
pub fn tcp_accept(let listener_handle: i64, let cancel: i64) -> Result[i64, i64];
pub fn tcp_read(let stream_handle: i64, let buf_ptr: i64, let cap: i64, let cancel: i64) -> Result[i64, i64];
pub fn tcp_write_all(let stream_handle: i64, let buf_ptr: i64, let len: i64, let cancel: i64) -> Result[i64, i64];

pub fn chan_new(let cap: i64) -> Channel;
pub fn chan_send(let ch: Channel, sink val: i64, let cancel: i64) -> Result[i64, i64];
pub fn chan_recv(let ch: Channel, let cancel: i64) -> Result[i64, i64];
```

`examples/arvel-kv-server/` is a complete HTTP/1.1 key-value server in ARVEL. In the V3-BATCH-2 Linux CI loopback benchmark (10,000 requests, 8 clients) the C harness driving the same runtime measured 346,824 req/s — 91.2% of the Rust `-O3` baseline — with 0 ThreadSanitizer races and 0 leaked sockets.
