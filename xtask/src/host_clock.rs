//! Explicit host perf-compatible clock; never a guest timestamp or wall clock.
use std::io;

pub fn monotonic_ns() -> io::Result<u64> {
    let mut value = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: valid writable timespec, fixed supported POSIX clock identifier;
    // libc fills the value synchronously and retains no pointer.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut value) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let seconds = u64::try_from(value.tv_sec).map_err(io::Error::other)?;
    let nanos = u64::try_from(value.tv_nsec).map_err(io::Error::other)?;
    if nanos >= 1_000_000_000 { return Err(io::Error::other("invalid monotonic nanoseconds")); }
    seconds.checked_mul(1_000_000_000).and_then(|s| s.checked_add(nanos))
        .ok_or_else(|| io::Error::other("monotonic clock overflow"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn python_monotonic_is_inside_rust_clock_bracket() {
        let before = super::monotonic_ns().unwrap();
        let output = std::process::Command::new("python3").args(["-c", "import time; print(time.monotonic_ns())"])
            .output().unwrap();
        let after = super::monotonic_ns().unwrap();
        assert!(output.status.success());
        let stamp: u64 = std::str::from_utf8(&output.stdout).unwrap().trim().parse().unwrap();
        assert!(before <= stamp && stamp <= after);
    }
}
