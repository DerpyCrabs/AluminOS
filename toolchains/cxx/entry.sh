#!/usr/bin/env bash
# Run ONLY in an isolated directory on Spark 2/3. No sudo or global installs.
set -euo pipefail
case $(hostname -s) in spark-a862|spark-acb5) ;; *) echo 'Use Spark 2/3 only' >&2; exit 2;; esac
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
action=${1:-probe}
work=${CXX_WORK:-$HOME/Projects/AluminOS-cxx-entry}
[[ "$work" = /* && "$work" != *[[:space:]]* ]] || { echo 'CXX_WORK must be an absolute path without whitespace' >&2; exit 2; }
jobs=${CXX_JOBS:-8}
[[ "$jobs" =~ ^[1-8]$ ]] || { echo 'CXX_JOBS must be 1..8' >&2; exit 2; }
mkdir -p "$work"/{downloads,host,source,sysroots,build,logs}
# No environment-supplied host include/library paths in target builds.
unset CPATH C_INCLUDE_PATH CPLUS_INCLUDE_PATH OBJC_INCLUDE_PATH LIBRARY_PATH CFLAGS CXXFLAGS CPPFLAGS LDFLAGS CMAKE_PREFIX_PATH
export ALUMINOS_LLVM="$work/host/usr/lib/llvm-19/bin"
export LD_LIBRARY_PATH="$work/host/usr/lib/aarch64-linux-gnu"
export PYTHONPATH="$work/host/python"
export PATH="$work/host/python/bin:$ALUMINOS_LLVM:/usr/bin:/bin"
ladybird="$work/source/ladybird-197c851802f23cf956800d8dfe5083e18a424490"
mlibc="$work/source/mlibc-18b69d3716ae68e56c6868abbed8abde9040b14b"
if [[ "$action" == bootstrap ]]; then
    wheels=()
    while read -r hash kind name url; do
        [[ -z "$hash" || "$hash" == \#* ]] && continue
        file="$work/downloads/$name"
        if [[ ! -f "$file" ]]; then
            curl --fail --location --proto '=https' --proto-redir '=https' --max-time 180 --max-filesize 100000000 "$url" -o "$file.partial"
            mv "$file.partial" "$file"
        fi
        printf '%s  %s\n' "$hash" "$file" | sha256sum --check -
        case "$kind" in
            deb) dpkg-deb -x "$file" "$work/host" ;;
            wheel) wheels+=("$file") ;;
            source) tar --extract --file "$file" --directory "$work/source" --no-same-owner ;;
        esac
    done < "$here/artifacts.lock"
    python3 -m pip install --no-index --no-deps --upgrade --target "$work/host/python" "${wheels[@]}"
    clang --version
    cmake --version
    ninja --version
    exit
fi
[[ $(clang -dumpversion) == 19.1.1 ]] || { echo 'Run bootstrap: LLVM 19.1.1 required' >&2; exit 2; }
case "$action" in probe|archives) ;; *) echo 'Usage: entry.sh bootstrap|probe|archives [aarch64|x86_64|all]' >&2; exit 2;; esac
arch_arg=${2:-all}
case "$arch_arg" in all) arches=(aarch64 x86_64);; aarch64|x86_64) arches=("$arch_arg");; *) exit 2;; esac
status=0
for arch in "${arches[@]}"; do
    export ALUMINOS_ARCH=$arch ALUMINOS_SYSROOT="$work/sysroots/$arch"
    mkdir -p "$ALUMINOS_SYSROOT/usr/include" "$ALUMINOS_SYSROOT/usr/lib" "$work/logs/$arch"
    export PKG_CONFIG_SYSROOT_DIR="$ALUMINOS_SYSROOT"
    export PKG_CONFIG_LIBDIR="$ALUMINOS_SYSROOT/usr/lib/pkgconfig:$ALUMINOS_SYSROOT/usr/share/pkgconfig"
    export PKG_CONFIG_PATH=
    build="$work/build/$arch-entry"
    if [[ "$action" == probe ]]; then
        cmake --fresh -S "$here/probe" -B "$build" -G Ninja \
            -DCMAKE_TOOLCHAIN_FILE="$here/cmake/aluminos.cmake" \
            -DLADYBIRD_SOURCE="$ladybird" 2>&1 | tee "$work/logs/$arch/configure.log"
        for target in abi AK-entry LibCoreMinimal-entry; do
            rc=0
            cmake --build "$build" --target "$target" --parallel "$jobs" --verbose \
                > "$work/logs/$arch/$target.log" 2>&1 || rc=$?
            cat "$work/logs/$arch/$target.log"
            printf '%s\n' "$rc" > "$work/logs/$arch/$target.status"
            ((rc == 0)) || status=1
        done
        llvm-readobj --file-headers "$build/CMakeFiles/abi.dir/abi.c.o" > "$work/logs/$arch/abi-elf.txt"
        llvm-objdump -dr "$build/CMakeFiles/abi.dir/abi.c.o" > "$work/logs/$arch/abi-disassembly.txt"
        # Meson headers-only still requires a real OS ABI selection. No demo/Linux alias.
        cat > "$work/build/$arch-mlibc.ini" <<MESON
[host_machine]
system = 'aluminos'
cpu_family = '$arch'
cpu = '$arch'
endian = 'little'
MESON
        rc=0
        python3 -m mesonbuild.mesonmain setup "$work/build/$arch-mlibc" "$mlibc" \
            --cross-file "$work/build/$arch-mlibc.ini" --wrap-mode=nodownload \
            -Dheaders_only=true > "$work/logs/$arch/mlibc.log" 2>&1 || rc=$?
        cat "$work/logs/$arch/mlibc.log"
        printf '%s\n' "$rc" > "$work/logs/$arch/mlibc.status"
        ((rc == 0)) || status=1
    else
        # Later gate: require actual target runtime and separately built Linux host generators.
        : "${LAGOM_TOOLS_DIR:?Set to a real host LagomTools install/share/LagomTools}"
        for file in usr/include/unistd.h usr/include/pthread.h usr/include/c++/v1/__config usr/lib/libc.a usr/lib/libc++.a usr/lib/libc++abi.a; do
            [[ -f "$ALUMINOS_SYSROOT/$file" ]] || { echo "Missing native sysroot contract: $ALUMINOS_SYSROOT/$file" >&2; exit 1; }
        done
        cmake -S "$ladybird/Meta/Lagom" -B "$work/build/$arch-lagom" -G Ninja \
            -DCMAKE_TOOLCHAIN_FILE="$here/cmake/aluminos.cmake" \
            -DLagomTools_DIR="$LAGOM_TOOLS_DIR" -DCMAKE_PREFIX_PATH="$ALUMINOS_SYSROOT/usr" \
            -DCMAKE_BUILD_TYPE=Release -DLAGOM_TOOLS_ONLY=ON -DBUILD_SHARED_LIBS=OFF \
            -DENABLE_SWIFT=OFF -DENABLE_LTO_FOR_RELEASE=OFF -DBUILD_TESTING=OFF
        cmake --build "$work/build/$arch-lagom" --target AK LibCoreMinimal --parallel "$jobs" --verbose
    fi
done
exit "$status"
