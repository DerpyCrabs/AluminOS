#!/usr/bin/env python3
"""Build a Linux client and exercise it against the desktop's Wayland library."""
import os
import shutil
import subprocess
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
OUT = ROOT / "target/derpl-verify/wave9b-derpbird-audit"
SERVER = ROOT / "ui/desktop/derpl/wayland_server"
DERP = os.environ.get("ALUMINOS_DERPL_BIN", Path.home() / "Projects/DerpL/bin/derp")
FLAGS = ["-std=c11", "-Os", "-Wall", "-Wextra", "-Werror", "-static", "-s"]


def run(*args, cwd=OUT, **kwargs):
    subprocess.run(args, cwd=cwd, check=True, **kwargs)


def client(cc, name, machine):
    binary = OUT / name
    run(*cc, *FLAGS, HERE / "client.c", "-o", binary)
    header = binary.read_bytes()[:20]
    if header[:6] != b"\x7fELF\x02\x01" or int.from_bytes(header[18:20], "little") != machine:
        raise RuntimeError(f"wrong ELF type for {name}")
    segments = subprocess.check_output(["readelf", "-lW", binary])
    if b"INTERP" in segments or b"DYNAMIC" in segments:
        raise RuntimeError(f"dynamic ELF: {name}")
    print(f"{name} static ELF64 {binary.stat().st_size} bytes", flush=True)


def build_clients():
    zig = shutil.which("zig") or OUT / "cc-tools/ziglang/zig"
    host = [shutil.which("cc") or "clang"]
    if Path(zig).is_file():
        host = [zig, "cc", "-target", "x86_64-linux-musl"]
    client(host, "client", 62)
    if shutil.which("aarch64-linux-gnu-gcc"):
        arm = ["aarch64-linux-gnu-gcc"]
    elif Path(zig).is_file():
        arm = [zig, "cc", "-target", "aarch64-linux-musl"]
    elif shutil.which("clang"):
        arm = ["clang", "--target=aarch64-linux-gnu"]
        probe = subprocess.run([*arm, "-static", "-x", "c", "-", "-o", OUT / "probe"],
                               cwd=OUT, input=b"#include <sys/socket.h>\nint main(void){return 0;}",
                               stderr=subprocess.PIPE)
        if probe.returncode:
            (OUT / "clang-probe.log").write_bytes(probe.stderr)
            arm = None
    else:
        arm = None
    if arm:
        client(arm, "client-arm64", 183)
    else:
        print("SKIP AArch64: no Linux compiler with a static sysroot")


def build_host():
    for args, dest in [(["build", ".", "--lib", "--release"], "libwayland_server.a"),
                       (["emit-rust-ffi", ".", "--module"], "bindings.rs")]:
        run(DERP, *args, "--target-dir", OUT / "derp", "-o", OUT / dest, cwd=SERVER)
    (OUT / "Cargo.toml").write_text(f"""
[workspace]
[package]
name = "wayland-host"
version = "0.1.0"
edition = "2024"
[[bin]]
name = "wayland-host"
path = "{HERE / 'host.rs'}"
[dependencies]
rustix = {{ version = "1.1", features = ["fs", "net"] }}
""")
    run("cargo", "rustc", "--target-dir", OUT / "cargo", "--",
        "-L", f"native={OUT}", "-l", "static=wayland_server")


if __name__ == "__main__":
    OUT.mkdir(parents=True, exist_ok=True)
    os.environ.update(TMPDIR=str(OUT), ZIG_GLOBAL_CACHE_DIR=str(OUT / "zig-cache"),
                      ZIG_LOCAL_CACHE_DIR=str(OUT / "zig-local"))
    build_clients()
    build_host()
    run(OUT / "cargo/debug/wayland-host", timeout=15)
