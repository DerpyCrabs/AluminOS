#!/usr/bin/env python3
"""Build current Ladybird Rust crates with the isolated AluminOS standard library."""
import argparse
import filecmp
import hashlib
import json
import os
import platform
from pathlib import Path
import re
import shlex
import shutil
import socket
import subprocess
import time
import tempfile

TOOLCHAIN = "nightly-2026-10-26"

def publish_archive(source, destination):
    if destination.is_file() and filecmp.cmp(source, destination, shallow=False):
        return
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=destination.parent, delete=False) as stream:
        temporary = Path(stream.name)
    try:
        shutil.copyfile(source, temporary)
        temporary.replace(destination)
    finally:
        temporary.unlink(missing_ok=True)

def write_generated(path, text, mode=0o644):
    data = text.encode()
    if path.is_file() and path.read_bytes() == data and path.stat().st_mode & 0o777 == mode:
        return
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as stream:
        temporary = Path(stream.name)
        stream.write(data)
    try:
        temporary.chmod(mode)
        temporary.replace(path)
    finally:
        temporary.unlink(missing_ok=True)


def build(args):
    if socket.gethostname().split(".")[0] != "lunarempire":
        raise RuntimeError("Build on Mind only")
    recipe = Path(__file__).resolve().parent
    root = recipe.parents[2]
    source, sdk, work = (p.resolve() for p in (args.source, args.sdk, args.work))
    if not re.fullmatch(r"[a-z_][a-z0-9_]*", args.package):
        raise ValueError("Invalid crate name")
    expected = (recipe / "source.lock").read_text().split()[0]
    if (source / ".aluminos-source-sha256").read_text().strip() != expected:
        raise ValueError("Use the source tree from current/prepare.py")
    rustup = shutil.which("rustup")
    if rustup is None:
        raise RuntimeError("rustup is required to select the pinned Rust toolchain")
    rustc = Path(subprocess.check_output([rustup, "which", "--toolchain", TOOLCHAIN, "rustc"], text=True).strip())
    cargo = subprocess.check_output([rustup, "which", "--toolchain", TOOLCHAIN, "cargo"], text=True).strip()
    original = rustc.parent.parent
    digest = hashlib.sha256()
    for path in sorted((recipe / "rust-platform").glob("*")):
        if path.is_file():
            digest.update(path.name.encode()); digest.update(path.read_bytes())
    target = json.loads((root / "arch/x86_64/x86_64-unknown-none.json").read_text())
    target.update(os="aluminos", **{"has-thread-local": True})
    target_bytes = (json.dumps(target, sort_keys=True, indent=2) + "\n").encode()
    digest.update(target_bytes)
    digest.update(subprocess.check_output([rustc, "-vV"]))
    directory = work / digest.hexdigest()[:20]
    directory.mkdir(parents=True, exist_ok=True)
    sysroot = directory / "sysroot"
    if not (sysroot / ".ready").exists():
        staging = directory / ("sysroot-" + str(os.getpid()))
        lib = staging / "lib"; lib.mkdir(parents=True)
        for entry in (original / "lib").iterdir():
            if entry.name != "rustlib": (lib / entry.name).symlink_to(entry)
        rustlib = lib / "rustlib"; rustlib.mkdir()
        for entry in (original / "lib/rustlib").iterdir():
            if entry.name != "src": (rustlib / entry.name).symlink_to(entry)
        library = rustlib / "src/rust/library"
        shutil.copytree(original / "lib/rustlib/src/rust/library", library)
        subprocess.run(["python3", recipe / "rust-platform/apply.py", library], check=True)
        (staging / ".ready").write_text(digest.hexdigest() + "\n")
        staging.rename(sysroot)
    wrapper = directory / "rustc"
    write_generated(wrapper, "#!/bin/sh\nexec " + shlex.quote(str(rustc)) + " --sysroot " + shlex.quote(str(sysroot)) + ' "$@"\n', 0o755)
    spec = directory / "x86_64-aluminos.json"; write_generated(spec, target_bytes.decode())
    llvm = sdk / "host/usr/lib/llvm-19/bin"
    flags = f"--target=x86_64-unknown-aluminos --sysroot={sdk}/sysroots/x86_64 -D__aluminos__=1 -mno-red-zone -mcmodel=kernel -fno-pic -fno-pie -ftls-model=local-exec"
    env = dict(os.environ, LADYBIRD_LINKS_AK="1", RUSTUP_TOOLCHAIN=TOOLCHAIN,
        CARGO_TARGET_X86_64_ALUMINOS_RUSTFLAGS='--cfg getrandom_backend="custom" -Ztls-model=local-exec -Crelocation-model=static',
        RUSTC=str(wrapper), CARGO_TARGET_DIR=str(directory / "target"),
        CC_x86_64_aluminos=str(llvm / "clang"), CXX_x86_64_aluminos=str(llvm / "clang++"),
        CFLAGS_x86_64_aluminos=flags, CXXFLAGS_x86_64_aluminos=flags + f" -nostdinc++ -isystem {sdk}/sysroots/x86_64/usr/include/c++/v1",
        AR_x86_64_aluminos=str(llvm / "llvm-ar"), LD_LIBRARY_PATH=str(sdk / ('host/usr/lib/' + platform.machine() + '-linux-gnu')))
    command = [cargo, "build", "--locked", "--release", "--lib", "-p", args.package,
        "--no-default-features", "--message-format=json-render-diagnostics", "-Zbuild-std=std,panic_abort", "-Zbuild-std-features=", "-Zjson-target-spec", "--target", str(spec)]
    if args.features: command += ["--features", args.features]
    log = directory / f"{args.package}-{time.time_ns()}.log"
    with log.open("w") as output:
        result = subprocess.run(command, cwd=source, env=env, stdout=output, stderr=subprocess.STDOUT)
    receipt = {"exit_code": result.returncode, "log": str(log), "target": str(directory / "target"), "runtime_fingerprint": digest.hexdigest(), "artifacts": {}, "build_scripts": {}}
    if result.returncode == 0:
        metadata = json.loads(subprocess.check_output([command[0], "metadata", "--locked", "--no-deps", "--format-version=1"], cwd=source, env=env))
        names = {package["id"]: package["name"] for package in metadata["packages"]}
        for line in log.read_text().splitlines():
            if not line.startswith("{"): continue
            event = json.loads(line)
            if event.get("reason") == "compiler-artifact":
                receipt["artifacts"][event["target"]["name"]] = event["filenames"]
            elif event.get("reason") == "build-script-executed" and event["package_id"] in names:
                receipt["build_scripts"][names[event["package_id"]]] = event["out_dir"]
    if result.returncode == 0 and args.ffi_header:
        if not args.ffi_output: raise ValueError("FFI headers require --ffi-output")
        generated = Path(receipt["build_scripts"][args.package])
        for name in args.ffi_header:
            relative = Path(name)
            if relative.is_absolute() or ".." in relative.parts: raise ValueError("Invalid FFI header path")
            destination = args.ffi_output.resolve() / relative
            data = (generated / relative).read_bytes()
            destination.parent.mkdir(parents=True, exist_ok=True)
            if not destination.exists() or destination.read_bytes() != data: destination.write_bytes(data)
    receipt_path = args.receipt.resolve() if args.receipt else log.with_suffix(".json")
    if result.returncode == 0 and args.archive_output:
        archives = [Path(p) for p in receipt['artifacts'][args.package] if p.endswith('.a')]
        if len(archives) != 1:
            raise ValueError('Expected one static archive for ' + args.package)
        publish_archive(archives[0], args.archive_output)
    receipt_path.parent.mkdir(parents=True, exist_ok=True)
    receipt_path.write_text(json.dumps(receipt, indent=2) + "\n")
    print(json.dumps({"exit_code": result.returncode, "log": str(log), "receipt": str(receipt_path)}), flush=True)
    return result.returncode

if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    for name in ("source", "sdk", "work"): parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--package", required=True)
    parser.add_argument("--features", default="")
    parser.add_argument("--receipt", type=Path)
    parser.add_argument("--ffi-output", type=Path)
    parser.add_argument("--ffi-header", action="append", default=[])
    parser.add_argument("--archive-output", type=Path)
    raise SystemExit(build(parser.parse_args()))
