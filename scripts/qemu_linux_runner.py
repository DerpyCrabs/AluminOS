#!/usr/bin/env python3
"""Reusable QEMU KVM runner for AluminOS Linux-personality workloads on NVMe disk images."""
import argparse
import importlib.util
import os
import signal
import socket
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))

KVM_CPU = "host,migratable=off,invtsc=on,vmware-cpuid-freq=on,tsc-deadline=on,enforce"
QEMU_MACHINE = "q35"
OVMF_CODE = "/usr/share/edk2/x64/OVMF_CODE.4m.fd"
ESP_OFFSET_BYTES = 1048576


def resolve_runner_inputs() -> dict[str, Path | None]:
    vfio_path = ROOT / "scripts/vfio-gpu.py"
    if vfio_path.is_file():
        spec = importlib.util.spec_from_file_location("vfio_gpu_mod", vfio_path)
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        qemu = Path(mod.BROWSER_QEMU)
        slirp = Path(mod.BROWSER_SLIRP)
        code = Path(mod.BROWSER_CODE)
        if qemu.is_file() and slirp.is_file() and code.is_file():
            return {"qemu": qemu, "slirp": slirp, "code": code}
    return {"qemu": Path("qemu-system-x86_64"), "slirp": None, "code": Path(OVMF_CODE)}

PRESETS = {
    "selfhost-kernel": (
        "--cwd", "/native/linux/work/AluminOS",
        "--env", "RUSTC=/native/linux/rust/bin/rustc",
        "--env", "ALUMINOS_BROWSER_INPUTS=/native/linux/work/AluminOS-inputs/browser-inputs",
        "--env", "ALUMINOS_MESA_WORK=/native/linux/work/AluminOS-inputs/mesa",
        "--env", "CC=/native/linux/bin/clang",
        "--env", "AR=/native/linux/bin/llvm-ar",
        "--env", "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=/native/linux/bin/clang",
        "--env", "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS=-Clink-arg=-fuse-ld=/native/linux/rust/lib/rustlib/x86_64-unknown-linux-gnu/bin/gcc-ld/ld.lld",
        "/native/linux/rust/bin/cargo",
        "rustc", "-j16", "-Zbuild-std=core,alloc", "-Zbuild-std-features=",
        "--offline", "--locked", "-p=aluminos-kernel", "--bin=aluminos-kernel",
        "--release", "--target=arch/x86_64/x86_64-unknown-none.json",
        "-Zjson-target-spec", "--target-dir=/tmp/selfhost-kernel-target",
    ),
}


def read_guest_control_port(work_dir: Path, default: int = 48162) -> int:
    peer_file = work_dir / "esp/journal-peer"
    if peer_file.exists():
        raw = peer_file.read_bytes()
        if len(raw) == 6:
            return int.from_bytes(raw[4:6], "big")
    return default


def build_qemu_argv(
    work_dir: Path,
    *,
    cpus: int = 16,
    memory: str = "16G",
    host_port: int = 48262,
    guest_port: int | None = None,
    qemu_bin: str = "qemu-system-x86_64",
    ovmf_code: str = OVMF_CODE,
    snapshot: bool = True,
) -> list[str]:
    if guest_port is None:
        guest_port = read_guest_control_port(work_dir)
    disk = work_dir / "boot-disk.raw"
    vars_fd = work_dir / "VARS.fd"
    spcr = work_dir / "spcr.bin"
    roms_dir = work_dir / "roms"
    serial_log = work_dir / "serial.log"
    mon_sock = work_dir / "mon.sock"
    drive_opt = f"if=none,id=nvme0,format=raw,file={disk}"
    if snapshot:
        drive_opt += ",snapshot=on"
    argv = [
        qemu_bin,
        "-machine", QEMU_MACHINE,
        "-accel", "kvm",
        "-cpu", KVM_CPU,
        "-smp", str(cpus),
        "-m", memory,
        "-display", "none",
        "-vga", "none",
        "-no-reboot",
        "-drive", f"if=pflash,format=raw,readonly=on,file={ovmf_code}",
        "-drive", f"if=pflash,format=raw,file={vars_fd}",
        "-drive", drive_opt,
        "-device", "nvme,serial=selfhost0,drive=nvme0",
        "-device", "virtio-gpu-pci,id=gpu,disable-legacy=on,disable-modern=off,xres=1024,yres=768",
        "-device", "virtio-keyboard-pci,disable-legacy=on,disable-modern=off",
        "-device", "virtio-tablet-pci,disable-legacy=on,disable-modern=off",
        "-netdev", f"user,id=net0,hostfwd=tcp:127.0.0.1:{host_port}-:{guest_port}",
        "-device", "virtio-net-pci,disable-legacy=on,disable-modern=off,netdev=net0,mac=52:54:00:12:34:56,romfile=",
        "-serial", "none",
        "-chardev", f"file,id=uart,path={serial_log}",
        "-device", "isa-serial,chardev=uart,iobase=0x3f8,irq=4",
        "-acpitable", f"file={spcr}",
        "-monitor", f"unix:{mon_sock},server,nowait",
    ]
    if roms_dir.is_dir():
        argv.extend(["-L", str(roms_dir)])
    return argv


def query_monitor_registers(mon_sock: Path) -> str:
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(3.0)
    s.connect(str(mon_sock))
    time.sleep(0.2)
    try:
        s.recv(4096)
    except OSError:
        pass
    s.sendall(b"info registers -a\n")
    time.sleep(0.5)
    out = bytearray()
    while True:
        try:
            chunk = s.recv(65536)
            if not chunk:
                break
            out.extend(chunk)
        except OSError:
            break
    s.close()
    return out.decode(errors="replace")


def run_vm(args: argparse.Namespace) -> int:
    import remote_control as rc

    work_dir = Path(args.work_dir).resolve()
    disk = work_dir / "boot-disk.raw"
    serial_log = work_dir / "serial.log"
    stderr_log = work_dir / "qemu.stderr.log"
    mon_sock = work_dir / "mon.sock"

    if args.kernel:
        subprocess.run(
            ["mcopy", "-o", "-i", f"{disk}@@{ESP_OFFSET_BYTES}", str(args.kernel), "::/EFI/AluminOS/kernel"],
            check=True,
        )

    for p in (serial_log, stderr_log, mon_sock):
        if p.exists():
            p.unlink()

    if args.preset:
        linux_args = list(PRESETS[args.preset])
    else:
        linux_args = list(args.linux_arg)
    if not linux_args:
        raise ValueError("specify --preset or --linux-arg")

    inputs = resolve_runner_inputs()
    argv = build_qemu_argv(
        work_dir,
        cpus=args.cpus,
        memory=args.memory,
        host_port=args.port,
        qemu_bin=str(inputs["qemu"]),
        ovmf_code=str(inputs["code"]),
        snapshot=not args.no_snapshot,
    )
    env = dict(os.environ)
    if inputs["slirp"] is not None:
        env["LD_LIBRARY_PATH"] = str(inputs["slirp"].parent)

    with stderr_log.open("wb") as err_f:
        proc = subprocess.Popen(argv, cwd=work_dir, env=env, stderr=err_f, start_new_session=True)

    try:
        key = (work_dir / "esp/journal-key").read_bytes()
        peer = ("127.0.0.1", args.port)
        t0 = time.monotonic()
        ready = False
        last_err = None
        while time.monotonic() - t0 < args.boot_timeout:
            if proc.poll() is not None:
                break
            try:
                st = rc.query_peer(peer, key, "status", timeout=1.0)
                if st:
                    print(f"[+{time.monotonic()-t0:.1f}s] VM READY: {st.decode(errors='replace').strip()}", flush=True)
                    ready = True
                    break
            except Exception as exc:
                last_err = f"{type(exc).__name__}: {exc}"
            time.sleep(0.5)

        if not ready:
            print(f"VM NOT READY (rc={proc.poll()}, last_err={last_err})! Tail serial:", flush=True)
            if serial_log.exists():
                print(serial_log.read_text(errors="replace")[-4000:], flush=True)
            if stderr_log.exists():
                err_txt = stderr_log.read_text(errors="replace").strip()
                if err_txt:
                    print("QEMU stderr:", err_txt[-2000:], flush=True)
            return 1

        print(f"Launching linux ({len(linux_args)} args)...", flush=True)
        rep = rc.query_peer(peer, key, "launch", application="linux", arguments=tuple(linux_args), timeout=5.0)
        print(f"Launch reply: {rep!r}", flush=True)

        pos = 0
        last_change = time.monotonic()
        deadline = time.monotonic() + args.timeout
        exit_code = None
        while time.monotonic() < deadline:
            if proc.poll() is not None:
                print(f"[+{time.monotonic()-t0:.1f}s] QEMU exited early (rc={proc.returncode})", flush=True)
                break
            if serial_log.exists():
                with serial_log.open("r", errors="replace") as f:
                    f.seek(pos)
                    chunk = f.read()
                if chunk:
                    pos += len(chunk)
                    last_change = time.monotonic()
                    for line in chunk.splitlines():
                        if args.verbose or any(
                            k in line
                            for k in (
                                "linux-", "Compiling", "Finished", "error", "warning",
                                "PANIC", "panic", "FAULT", "oom", "OOM", "exit=", "TEST FAIL",
                            )
                        ):
                            print(f"[+{time.monotonic()-t0:.1f}s] {line}", flush=True)
                        if "AluminOS: linux-run " in line and ("exit=" in line or "error=" in line):
                            for tok in line.split():
                                if tok.startswith("exit="):
                                    exit_code = int(tok.split("=", 1)[1])
                            if exit_code is None:
                                exit_code = 1
                            break
                    if exit_code is not None:
                        break
            if time.monotonic() - last_change > args.stall_timeout:
                print(f"[+{time.monotonic()-t0:.1f}s] STALL >{args.stall_timeout:.0f}s!", flush=True)
                try:
                    st = rc.query_peer(peer, key, "status", timeout=2.0)
                    print(f"status: {st!r}", flush=True)
                except Exception as exc:
                    print(f"status failed: {exc}", flush=True)
                try:
                    regs = query_monitor_registers(mon_sock)
                    for line in regs.splitlines():
                        if line.startswith("CPU#") or "RIP=" in line or "RFL=" in line:
                            print("MON:", line, flush=True)
                except Exception as exc:
                    print(f"monitor failed: {exc}", flush=True)
                return 2
            time.sleep(0.5)

        print(f"[+{time.monotonic()-t0:.1f}s] Done exit_code={exit_code}", flush=True)
        return 0 if exit_code == 0 else 1
    finally:
        if proc.poll() is None:
            try:
                os.killpg(os.getpgid(proc.pid), signal.SIGTERM)
                proc.wait(timeout=5)
            except Exception:
                try:
                    os.killpg(os.getpgid(proc.pid), signal.SIGKILL)
                except Exception:
                    pass


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(description="Boot AluminOS NVMe disk in QEMU KVM and run a Linux workload.")
    p.add_argument("--work-dir", default="/tmp/qemu-selfhost", help="Directory containing boot-disk.raw, VARS.fd, spcr.bin, esp/journal-key")
    p.add_argument("--kernel", default=None, help="Path to kernel binary to mcopy into ESP before boot")
    p.add_argument("--cpus", type=int, default=16)
    p.add_argument("--memory", default="16G")
    p.add_argument("--port", type=int, default=48262)
    p.add_argument("--boot-timeout", type=float, default=45.0)
    p.add_argument("--timeout", type=float, default=300.0)
    p.add_argument("--stall-timeout", type=float, default=30.0)
    p.add_argument("--preset", choices=sorted(PRESETS.keys()))
    p.add_argument("--linux-arg", action="append", default=[], help="Repeatable raw argument for linux launch")
    p.add_argument("--no-snapshot", action="store_true")
    p.add_argument("--verbose", action="store_true")
    return run_vm(p.parse_args(argv))


if __name__ == "__main__":
    sys.exit(main())
