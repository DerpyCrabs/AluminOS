#!/usr/bin/env python3
"""Configure/build the current native engine; target architecture is independent of the build host."""
import argparse
import json
import os
import platform
from pathlib import Path
from target import architecture
import shutil
import subprocess
import time

def parse_args(argv=None):
    parser = argparse.ArgumentParser()
    for name in ("sources", "sdk", "work", "rust-work"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--graphics", action="store_true")
    parser.add_argument("--web", action="store_true")
    parser.add_argument("--page", action="store_true")
    parser.add_argument("--skia-build", type=Path)
    parser.add_argument("--gpu-page", action="store_true")
    parser.add_argument("--browser", action="store_true")
    parser.add_argument("--desktop", action="store_true", help="Use the dedicated native GPU owner in the browser entry")
    parser.add_argument("--target", default="AluminOSCurrentJSProbe")
    parser.add_argument("--jobs", type=int, default=os.cpu_count() or 8, metavar="1..256")
    args = parser.parse_args(argv)
    if not 1 <= args.jobs <= 256:
        parser.error("--jobs must be between 1 and 256")
    if args.desktop and not (args.browser and args.gpu_page):
        parser.error("--desktop requires --browser and --gpu-page")
    if args.gpu_page and not (args.skia_build and args.page and args.web and args.graphics):
        parser.error("--gpu-page requires --graphics --web --page --skia-build")
    return args


if __name__ == "__main__":
    args = parse_args()
    recipe = Path(__file__).resolve().parent
    sources, sdk, work, rust_work = (p.resolve() for p in (args.sources, args.sdk, args.work, args.rust_work))
    work.mkdir(parents=True, exist_ok=True)
    llvm = sdk / "host/usr/lib/llvm-19/bin"
    sysroot = sdk / f"sysroots/{architecture()}"
    env = dict(os.environ, ALUMINOS_ARCH=architecture(), ALUMINOS_SYSROOT=str(sysroot), ALUMINOS_LLVM=str(llvm),
        PATH=str(sdk / 'host/python/bin') + os.pathsep + os.environ.get('PATH', ''),
        PYTHONPATH=str(sdk / "host/python"), LD_LIBRARY_PATH=str(sdk / ('host/usr/lib/' + platform.machine() + '-linux-gnu')),
        PKG_CONFIG_SYSROOT_DIR=str(sysroot), PKG_CONFIG_LIBDIR=str(sysroot / "usr/lib/pkgconfig"), PKG_CONFIG_PATH="")
    for key in ("CPATH", "C_INCLUDE_PATH", "CPLUS_INCLUDE_PATH", "LIBRARY_PATH", "CFLAGS", "CXXFLAGS", "CPPFLAGS", "LDFLAGS"):
        env.pop(key, None)
    cmake = str(sdk / "host/python/bin/cmake")
    commands = [[cmake, "-G", "Ninja", "-S", str(recipe), "-B", str(work),
        "-DCMAKE_TOOLCHAIN_FILE=" + str(recipe.parent / "cmake/aluminos.cmake"), "-DCMAKE_BUILD_TYPE=Release",
        "-DLADYBIRD_SOURCE_DIR=" + str(sources / "ladybird"), "-DALUMINOS_CURRENT_SDK=" + str(sdk),
        "-DALUMINOS_CURRENT_DEPS=" + str(sources), "-DALUMINOS_RUST_WORK=" + str(rust_work),
        "-DALUMINOS_CURRENT_GRAPHICS=" + ("ON" if args.graphics else "OFF"),
        "-DALUMINOS_CURRENT_WEB=" + ("ON" if args.web else "OFF"),
        "-DALUMINOS_CURRENT_PAGE=" + ("ON" if args.page else "OFF"),
        "-DALUMINOS_CURRENT_GPU_PAGE=" + ("ON" if args.gpu_page else "OFF"),
        "-DALUMINOS_CURRENT_BROWSER=" + ("ON" if args.browser or args.skia_build else "OFF"),
        "-DALUMINOS_CURRENT_DESKTOP=" + ("ON" if args.desktop else "OFF"),
        "-DCMAKE_PREFIX_PATH=" + str(sysroot / "usr")],
        [cmake, "--build", str(work), "--target", args.target, "--parallel", str(args.jobs)]]
    ccache = shutil.which("ccache") if env.get("ALUMINOS_DISABLE_CCACHE") != "1" else None
    if ccache:
        env.setdefault("CCACHE_SLOPPINESS", "pch_defines,time_macros")
        env.setdefault("CCACHE_COMPILERCHECK", "content")
    # Clear stale launcher settings when reconfiguring without ccache.
    for language in ("C", "CXX"):
        commands[0].append(f"-DCMAKE_{language}_COMPILER_LAUNCHER={ccache or ''}")
    runtime_command = ["python3", str(recipe / "build-rust.py"), "--source", str(sources / "ladybird"),
        "--sdk", str(sdk), "--work", str(rust_work), "--package", "aluminos_native_runtime", "--receipt", str(work / "native-runtime.json")]
    if args.web:
        runtime_command += ["--features", "web"]
        runtime_command = [cmake, "-E", "env", "LIBWEB_RUST_BINDINGS=" + str(work / "Libraries/LibWeb/Bindings/RustBindings.rs"), *runtime_command]
    elif args.graphics:
        runtime_command += ["--features", "graphics"]
    commands.append(runtime_command)
    if args.skia_build:
        commands[0].append("-DALUMINOS_CURRENT_SKIA_BUILD=" + str(args.skia_build.resolve()))
    else:
        commands[0].append("-DALUMINOS_CURRENT_SKIA_BUILD=")
    stamp = str(time.time_ns())
    receipt = {"commands": commands, "target": args.target, "source": str(sources / "ladybird"), "steps": []}
    result = 0
    for index, command in enumerate(commands):
        log = work / (stamp + "-" + str(index) + ".log")
        with log.open("w") as output:
            result = subprocess.run(command, env=env, stdout=output, stderr=subprocess.STDOUT).returncode
        receipt["steps"].append({"exit_code": result, "log": str(log)})
        if result: break
    receipt["exit_code"] = result
    output = work / (stamp + ".json")
    output.write_text(json.dumps(receipt, indent=2) + "\n")
    print(json.dumps({"exit_code": result, "receipt": str(output)}), flush=True)
    raise SystemExit(result)
