//! Minimized regression tests for bugs discovered during V0.5 real-world & fuzz testing.

use std::process::Command;

#[test]
fn fuzz_smoke_50_programs_zero_divergences() {
    let exe = env!("CARGO_BIN_EXE_arvel-fuzz");
    let out = Command::new(exe)
        .args(["--count", "50", "--traps", "6", "--seed", "12345"])
        .output()
        .expect("run arvel-fuzz");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "arvel-fuzz failed:\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(stdout.contains("divergences=0"), "stdout={stdout}");
    assert!(stdout.contains("total_verified=56"), "stdout={stdout}");
}
