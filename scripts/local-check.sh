#!/usr/bin/env bash
# Fast desktop edit/check/test loop without SSH/rsync overhead.
# Use scripts/remote.sh for full OS image builds, VMs, and cross-arch verification.
set -euo pipefail
export RUST_MIN_STACK="${RUST_MIN_STACK:-16777216}"
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"

TOOLCHAIN="+nightly-2026-10-26"
X86_TARGET="$root/arch/x86_64/x86_64-unknown-none.json"

DEFAULT_TEST_CRATES=(
    -p aluminos-block
    -p aluminos-nvme
    -p aluminos-filesystem
    -p aluminos-win64
    -p aluminos-scheduler
    -p aluminos-memory
    -p aluminos-virtio
    -p aluminos-network
    -p aluminos-tls
)

DEFAULT_BARE_CRATES=(
    -p aluminos-block
    -p aluminos-nvme
    -p aluminos-filesystem
    -p aluminos-win64
    -p aluminos-scheduler
    -p aluminos-memory
    -p aluminos-virtio
    -p aluminos-usb
    -p aluminos-display
    -p aluminos-network
    -p aluminos-tls
    -p aluminos-hypervisor
)

usage() {
    cat <<'EOF'
Usage: scripts/local-check.sh [action] [args...]

Fast desktop checks (no SSH/rsync, full local CPU concurrency):
  arch                   Run scripts/arch-check.py
  test [cargo-args...]   Run host unit tests locally (defaults to core OS crates)
  bare-check [args...]   Check bare-metal x86_64-unknown-none release codegen
  pipeline               Run Python build-pipeline unit tests locally
  derpl                  Run DerpL checks, sanitizer tests and freestanding builds
  all                    Run arch + pipeline + derpl + default host tests + bare-check

Examples:
  scripts/local-check.sh arch
  scripts/local-check.sh test -p aluminos-block -p aluminos-filesystem
  scripts/local-check.sh test -p aluminos-block -- sched
  scripts/local-check.sh bare-check -p aluminos-block -p aluminos-nvme

Note: `aluminos-ext4` and full `aluminos-kernel` image builds require runner-cached
inputs on Mind / spark-3 — use `scripts/remote.sh` for those and for VM/hardware runs.
EOF
}

action=${1:-all}
if (($#)); then shift; fi

run_arch() {
    python3 -B "$root/scripts/arch-check.py"
}

run_pipeline() {
    python3 -B -m unittest discover -s "$root/tests/build-pipeline"
    python3 -B scripts/test-machine.py
    python3 -B scripts/test-system-vm.py
    python3 -B scripts/test-remote-control.py
    python3 -B toolchains/boot/test_image.py ImageTests.test_desktop_assets_remain_on_ext4
}

# Exercise the generated Rust ABI against the archives the kernel links.
check_desktop_abi() {
    local out="$root/target/derpl-verify"
    OUT_DIR="$out" rustc "$TOOLCHAIN" --edition=2024 --test - -o "$out/derp_ecosystem/desktop-abi" \
        -L "$out/eco_core" -L "$out/derp_ecosystem" -l static=eco_core -l static=derp_ecosystem \
        -l freetype -l harfbuzz -l webp -l png16 -l m \
        -C relocation-model=static -C link-arg=-Wl,--no-undefined <<'RS'
mod clock { include!(concat!(env!("OUT_DIR"), "/eco_core/eco_core_ffi.rs")); }
mod shell { include!(concat!(env!("OUT_DIR"), "/derp_ecosystem/derp_ecosystem_ffi.rs")); }

#[unsafe(no_mangle)]
extern "C" fn derp_trap(_: *const u8, _: usize) -> ! { std::process::abort() }

#[test]
fn desktop_launcher() {
    use shell::*;
    let mut timer = clock::FrameClock::default();
    clock::eco_frame_clock_init(60_000, &mut timer);
    assert_eq!(clock::eco_frame_clock_period_ns(timer), 16_666_666);
    let regular = include_bytes!(concat!(env!("PWD"), "/resources/fonts/Inter-Regular.ttf"));
    let fonts: [&[u8]; 4] = [
        include_bytes!(concat!(env!("PWD"), "/resources/fonts/Inter-Medium.ttf")),
        include_bytes!(concat!(env!("PWD"), "/resources/fonts/Inter-SemiBold.ttf")),
        include_bytes!(concat!(env!("PWD"), "/resources/fonts/Inter-Bold.ttf")),
        include_bytes!(concat!(env!("PWD"), "/resources/fonts/DejaVuSans.ttf")),
    ];
    let wallpaper = include_bytes!(concat!(env!("PWD"), "/resources/wallpapers/forest.webp"));
    let icon = include_bytes!(concat!(env!("PWD"), "/resources/icons/derpbird.svg"));
    // One owner, static fonts, and no render while borrowing panel regions.
    unsafe {
        assert!(eco_shell_init(regular.as_ptr(), regular.len()));
        for (index, font) in fonts.iter().enumerate() {
            assert!(eco_shell_set_font(index as u32 + 1, font.as_ptr(), font.len()));
        }
        assert!(eco_shell_set_wallpaper(wallpaper.as_ptr(), wallpaper.len()));
        assert!(eco_shell_set_app_icon(1, icon.as_ptr(), icon.len()));
        eco_shell_set_viewport(1024, 768);
        assert!(eco_shell_render_panel());
        let regions = eco_shell_panel_regions();
        assert!(!regions.ptr.is_null() && regions.count > 0);
        let launcher = *std::slice::from_raw_parts(regions.ptr, regions.count)
            .iter().find(|r| r.target == 1).unwrap();
        let click = |kind| eco_shell_pointer(2, kind, launcher.x + (launcher.width / 2) as i32,
                                             launcher.y + (launcher.height / 2) as i32, 1);
        click(0);
        let action = click(1);
        assert_eq!((action.kind, action.arg0), (1, 1));
        let kind = action.arg0 as u32;
        let extent = eco_shell_popup_size(kind, 100);
        let (width, height) = ((extent >> 32) as u32, extent as u32);
        assert!(width > 0 && height > 0);
        assert!(eco_shell_open_menu(kind, 3, 0));
        assert!(eco_shell_render_popup(width, height));
        assert_eq!(eco_shell_popup_pixels().stride, width * 4);
        for c in "cam".chars() {
            assert_eq!(eco_shell_key(3, c.to_ascii_uppercase() as u32, true, 0, c as u32).kind, 0);
        }
        assert!(eco_shell_render_popup(width, height));
        let launch = eco_shell_key(3, 13, true, 0, 0);
        assert_eq!((launch.kind, launch.arg0), (3, 4));
        eco_shell_shutdown();
    }
}
RS
    "$out/derp_ecosystem/desktop-abi"
}

check_bridge_abi() {
    local derp="$1" entries="$2" out="$root/target/derpl-verify"
    local dir="$out/bridge"
    mkdir -p "$dir"
    # Exercise IRQ locks with the host runtime in the test process.
    local modules=(boot_tables kernel_heap audio_mixer win64_winhttp win64_gdi intel_dp_aux
                   intel_display_ctrl intel_gpu_exec nvidia_gpu_ctrl win64_crypto win64_dwrite win64_crt_locale)
    local libs=(-L "$dir") name rel mode
    while IFS=$'\t' read -r name rel mode; do
        case "$name" in
            audio_mixer|intel_display_ctrl|intel_gpu_exec|nvidia_gpu_ctrl)
                "$derp" build "$rel" --lib --release --no-alloc \
                    --target-dir "$dir/$name" -o "$dir/lib$name.a"
                ;;
        esac
    done <<< "$entries"
    for name in "${modules[@]}"; do
        libs+=(-L "$out/$name" -l "static=$name")
    done
    python3 - "$entries" "${modules[@]}" >"$dir/tests.rs" <<'PY'
import pathlib, re, sys

bridge = pathlib.Path("kernel/src/derpl_bridge.rs").read_text()
packages = {name: pathlib.Path(path) for name, path, _ in
            (line.split("\t") for line in sys.argv[1].splitlines())}
print('extern crate alloc;')
start = bridge.index("macro_rules! stack_callback {")
print(bridge[start:bridge.index("\n}", start) + 2])
print('#[unsafe(no_mangle)] extern "C" fn derp_trap(_: *const u8, _: usize) -> ! { std::process::abort() }')
for name in sys.argv[2:]:
    start = bridge.index(f"pub(crate) mod {name} {{")
    end = bridge.index("\n}", start) + 2
    print("#[allow(dead_code)]")
    print(bridge[start:end].replace(f'"/{name}_ffi.rs"', f'"/{name}/{name}_ffi.rs"'))
    # Check the package constants that are absent from generated bindings.
    print(f"const _: () = {{ use {name}::*;")
    for path in packages[name].glob("*.derp"):
        for key, ty, value in re.findall(r"^pub const (\w+): (\w+) = (.+);$", path.read_text(), re.M):
            if (name, path.stem, key) == ("win64_dwrite", "style", "TYPOGRAPHY"):
                key = "STYLE_TYPOGRAPHY"
            print(f"let _: {ty} = {key}; assert!({key} == {value});")
    print("};")
PY
    OUT_DIR="$out" rustc "$TOOLCHAIN" --edition=2024 -D warnings --test "$dir/tests.rs" \
        "${libs[@]}" \
        -C relocation-model=static -o "$dir/tests"
    "$dir/tests"
}

run_derpl() {
    local derp="${ALUMINOS_DERPL_BIN:-$HOME/Projects/DerpL/bin/derp}"
    if [[ ! -x "$derp" ]]; then
        echo "DerpL compiler not found at $derp (set ALUMINOS_DERPL_BIN)" >&2
        return 1
    fi
    local entries host_arch
    host_arch=$(uname -m)
    entries=$(python3 -c '
import re, pathlib
txt = pathlib.Path("kernel/build.rs").read_text()
for table, mode in [("DERPL_CRATES", "no-alloc"), ("DERPL_ALLOC_CRATES", "alloc")]:
    m = re.search(r"const " + table + r":\s*&\[\(&str,\s*&str\)\]\s*=\s*&\[(.*?)\];", txt, re.S)
    assert m, f"{table} not found in kernel/build.rs"
    crates = re.findall(r"\(\"([^\"]+)\",\s*\"([^\"]+)\"\)", m.group(1))
    assert crates, f"no crates in {table}"
    for name, rel in crates:
        print(f"{name}\t{rel}\t{mode}")
print("chunked_slab\tkernel/memory/derpl/chunked_slab\tno-alloc")
print("block_sched\tdrivers/block/derpl/block_sched\tno-alloc")
print("block_cache\tdrivers/block/derpl/block_cache\talloc")
print("virtio_queues\tdrivers/virtio/derpl/virtio_queues\tno-alloc")
print("scene_graph\tui/scene/derpl/scene_graph\talloc")
print("desktop_wm\tui/desktop/derpl/desktop_wm\talloc")
print("wayland_server\tui/desktop/derpl/wayland_server\talloc")
print("native_surface_abi\tui/desktop/derpl/native_surface_abi\talloc")
print("http_protocol\tservices/http/derpl/http_protocol\talloc")
print("hypervisor_core\tservices/hypervisor/derpl/hypervisor_core\tno-alloc")
print("vfs_cache\tservices/filesystem/derpl/vfs_cache\talloc")
print("net_protocols\tservices/network/derpl/net_protocols\tno-alloc")
print("usb_protocols\tdrivers/usb/derpl/usb_protocols\tno-alloc")
print("ext4_mux\tservices/ext4/derpl/ext4_mux\talloc")
print("hda_codec\tdrivers/hda/derpl/hda_codec\tno-alloc")
print("input_codecs\tdrivers/input/derpl/input_codecs\tno-alloc")
print("interaction_ime\tservices/interaction/derpl/interaction_ime\talloc")
print("file_cache\tservices/filesystem/derpl/file_cache\talloc")
print("linux_elf_vm\tpersonality/linux/derpl/linux_elf_vm\talloc")
print("linux_proc_threads\tpersonality/linux/derpl/linux_proc_threads\talloc")
print("linux_fd_io\tpersonality/linux/derpl/linux_fd_io\talloc")
print("linux_net_sockets\tpersonality/linux/derpl/linux_net_sockets\talloc")
print("linux_vm_space\tpersonality/linux/derpl/linux_vm_space\talloc")
print("linux_vulkan\tpersonality/linux/derpl/linux_vulkan\talloc")
print("linux_runtime_core\tpersonality/linux/derpl/linux_runtime_core\talloc")
print("linux_audio\tpersonality/linux/derpl/linux_audio\talloc")
print("scheduler_core\tkernel/scheduler/derpl/scheduler_core\tno-alloc")
print("win64_abi_dispatch\tpersonality/win64/derpl/win64_abi_dispatch\tno-alloc")
for name in ("win64_pe_loader", "win64_vm_memory", "win64_process_sync", "win64_fs_sysinfo",
             "win64_winsock_net", "win64_window_desktop", "win64_audio_wasapi",
             "win64_registry_store", "win64_nsis_installer",
             "win64_runtime_core", "win64_api_tables"):
    print(f"{name}\tpersonality/win64/derpl/{name}\talloc")
for rel in ("rune_deps/input", "rune_deps/unicode", "rune_deps/image", "rune_deps/svg", "rune"):
    print(f"{pathlib.Path(rel).name}\tui/desktop/derpl/{rel}\tdependency")
')
    local max_jobs="${LOCAL_DERPL_JOBS:-8}"
    if [[ ! "$max_jobs" =~ ^[1-9][0-9]*$ ]]; then
        echo "Invalid LOCAL_DERPL_JOBS: $max_jobs" >&2
        return 2
    fi
    local logs=() statuses=() names=() rels=() mod rel mode
    while IFS=$'\t' read -r mod rel mode; do
        names+=("$mod")
        rels+=("$rel")
        local dir="$root/$rel"
        local out="$root/target/derpl-verify/$mod"
        local log="$out/local-check.log"
        local status_file="$out/local-check.status"
        mkdir -p "$out"
        rm -f "$status_file"
        logs+=("$log")
        statuses+=("$status_file")
        while (( $(jobs -rp | wc -l) >= max_jobs )); do
            wait -n || :
        done
        (
            set -euo pipefail
            local sub_status_file="$status_file"
            trap 'printf "%s\n" "$?" > "$sub_status_file"' EXIT
            cd "$dir"
            if [[ "$mode" == no-alloc ]]; then
                "$derp" fmt --check *.derp
            else
                shopt -s globstar
                "$derp" fmt --check **/*.derp
            fi
            "$derp" check . --target-dir "$out"
            local flags=(--freestanding) cpu_flags=()
            if [[ "$mode" == no-alloc ]]; then
                flags+=(--no-alloc)
                if [[ "$host_arch" == x86_64 ]]; then cpu_flags+=(--no-sse); fi
                # All crates run concurrently. Avoid starting a full machine's
                # worth of Z3 workers per crate and timing out queued proofs.
                DERP_VERIFY_JOBS="${DERP_VERIFY_JOBS:-2}" "$derp" verify . --target-dir "$out" "${flags[@]}"
                "$derp" build . "${flags[@]}" --lib --release --target "$host_arch-unknown-none-elf" "${cpu_flags[@]}" --target-dir "$out" -o "$out/lib$mod.a"
            elif [[ "$mode" == alloc ]]; then
                if [[ "$host_arch" == x86_64 ]]; then cpu_flags+=(-mcmodel=kernel -mno-red-zone -msse2); fi
                "$derp" build . "${flags[@]}" --target "$host_arch-unknown-none-elf" --emit-c --target-dir "$out" -o "$out/$mod.c"
                clang -std=c23 -O2 -ffreestanding --target="$host_arch-unknown-none-elf" "${cpu_flags[@]}" \
                    -fno-stack-protector -c "$out/$mod.c" -o "$out/$mod.o"
                rm -f "$out/lib$mod.a"
                ar rcs "$out/lib$mod.a" "$out/$mod.o"
            fi
            if [[ "$mode" != dependency ]]; then
                "$derp" emit-rust-ffi . --module "${flags[@]}" --target-dir "$out" -o "$out/${mod}_ffi.rs"
            fi
            "$derp" test . --sanitize --target-dir "$out" -o "$out/suite"
            if [[ -d compile_fail ]]; then
                "$derp" fmt --check compile_fail/*.derp
                python3 - "$derp" "$out" "${flags[@]}" -- compile_fail/*.derp <<'PY'
import pathlib, re, subprocess, sys

derp, out, *args = sys.argv[1:]
separator = args.index("--")
flags, fixtures = args[:separator], args[separator + 1:]
unannotated = {
    ("browser_session", "double_move"): {"DL3102"},
    ("browser_session", "inversion"): {"DL4005"},
    ("browser_session", "leak"): {"DL3101"},
    ("browser_session", "reentry"): {"DL4005"},
    ("scheduler_sync", "locked_park"): {"DL4001", "DL4003"},
}
for package in ("win64_fs_sysinfo", "win64_window_desktop"):
    unannotated[package, "abandon"] = {"DL3101"}
    unannotated[package, "duplicate"] = {"DL3102"}
    unannotated[package, "forge"] = {"DL2001"}
    unannotated[package, "reenter"] = {"DL4005"}
# Skip string literals when collecting expectations from line and block comments.
tokens = re.compile(r'"(?:\\.|[^"\\])*"|//[^\n]*|/\*.*?\*/', re.S)
for path in map(pathlib.Path, fixtures):
    comments = " ".join(t for t in tokens.findall(path.read_text()) if t.startswith("/"))
    expected = set(re.findall(r"\bDL\d{4}\b", comments))
    if not expected:
        expected = unannotated.get((pathlib.Path(out).name, path.stem))
    if not expected:
        sys.exit(f"{path}: missing expected diagnostic")
    verify = "DL5001" in expected
    cmd = [derp, "verify" if verify else "check", path, "-I", ".", "--target-dir", out]
    if verify:
        cmd.extend(flags)
    log = pathlib.Path(out, path.name + ".log")
    with log.open("w") as stream:
        result = subprocess.run(cmd, stdout=stream, stderr=subprocess.STDOUT)
    if result.returncode == 0:
        sys.exit(f"{path}: expected {cmd[1]} to fail")
    output = log.read_text()
    actual = set(re.findall(r"error\[(DL\d{4})\]", output))
    # DL2001 also covers missing types/imports, which cannot prove field privacy.
    unresolved = re.search(r"error\[DL2001\]: (unknown (?:\w+ )?type|symbol not found)", output)
    if result.returncode < 0 or unresolved or expected != actual:
        sys.exit(f"{path}: expected {sorted(expected)}, got\n{output}")
PY
            fi
        ) >"$log" 2>&1 &
    done <<< "$entries"
    wait || :
    local failed=0 i rc
    for i in "${!names[@]}"; do
        echo "==> ${rels[$i]}"
        rc=$(cat "${statuses[$i]}" 2>/dev/null || echo 1)
        if [[ "$rc" != 0 ]]; then
            failed=1
        fi
        cat "${logs[$i]}"
    done
    if ((failed)); then return 1; fi
    check_desktop_abi
    check_bridge_abi "$derp" "$entries"
}

run_test() {
    local has_pkg=0 arg
    for arg in "$@"; do
        case "$arg" in
            -p|--package|--package=*) has_pkg=1; break ;;
        esac
    done
    if ((has_pkg)); then
        cargo "$TOOLCHAIN" test "$@"
    else
        cargo "$TOOLCHAIN" test "${DEFAULT_TEST_CRATES[@]}" "$@"
    fi
}

run_bare_check() {
    local has_pkg=0 arg
    for arg in "$@"; do
        case "$arg" in
            -p|--package|--package=*) has_pkg=1; break ;;
        esac
    done
    local base=(
        cargo "$TOOLCHAIN" check --release
        -Zbuild-std=core,alloc -Zbuild-std-features= -Zjson-target-spec
        --target "$X86_TARGET"
    )
    if ((has_pkg)); then
        "${base[@]}" "$@"
    else
        "${base[@]}" "${DEFAULT_BARE_CRATES[@]}" "$@"
    fi
}

case "$action" in
    -h|--help|help)
        usage
        ;;
    arch|arch-check)
        run_arch
        ;;
    pipeline)
        run_pipeline
        ;;
    derpl)
        run_derpl
        ;;
    test|host-test)
        run_test "$@"
        ;;
    bare-check|check)
        run_bare_check "$@"
        ;;
    all)
        run_arch
        run_pipeline
        run_derpl
        run_test
        run_bare_check
        ;;
    *)
        echo "Unknown action: $action" >&2
        usage >&2
        exit 2
        ;;
esac
