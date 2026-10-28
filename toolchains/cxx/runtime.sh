#!/usr/bin/env bash
set -euo pipefail
case $(hostname -s) in spark-a862|spark-acb5) ;; *) exit 2;; esac
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
work=${CXX_WORK:-$HOME/Projects/AluminOS-cxx-entry}
stage=${1:?libc|builtins} arch=${2:?aarch64|x86_64}
jobs=${CXX_JOBS:-8}
[[ "$work" = /* && "$work" != *[[:space:]]* && "$jobs" =~ ^[1-8]$ ]] || exit 2
# Explicit guest ISA only; never inherit the Spark host CPU target.
export ALUMINOS_ARM_ISA=${ALUMINOS_ARM_ISA:-armv8-a}
case "$ALUMINOS_ARM_ISA" in
    armv8-a|armv8-a+lse) ;;
    *) echo 'ALUMINOS_ARM_ISA must be armv8-a or armv8-a+lse' >&2; exit 2 ;;
esac
case "$arch" in aarch64) cpu_flags="'-march=$ALUMINOS_ARM_ISA', '-mstrict-align', '-mabi=aapcs', '-mtp=el1', '-mno-outline-atomics', '-mcmodel=small'";; x86_64) cpu_flags="'-mno-red-zone', '-mcmodel=kernel', '-march=x86-64'";; *) exit 2;; esac
case "${ALUMINOS_NORMAL_RAM:-0}" in
    0) ;;
    1) if [[ "$arch" == aarch64 ]]; then cpu_flags=${cpu_flags/-mstrict-align/-mno-strict-align}; fi ;;
    *) echo 'ALUMINOS_NORMAL_RAM must be 0 or 1' >&2; exit 2 ;;
esac
case "${ALUMINOS_LIBC_SECTIONS:-0}" in
    0) ;;
    1) cpu_flags+=", '-ffunction-sections', '-fdata-sections'" ;;
    *) echo 'ALUMINOS_LIBC_SECTIONS must be 0 or 1' >&2; exit 2 ;;
esac
unset CPATH C_INCLUDE_PATH CPLUS_INCLUDE_PATH LIBRARY_PATH CFLAGS CXXFLAGS CPPFLAGS LDFLAGS ALUMINOS_BUILD_RUNTIME
export ALUMINOS_ARCH="$arch" ALUMINOS_SYSROOT="$work/sysroots/$arch" ALUMINOS_LLVM="$work/host/usr/lib/llvm-19/bin"
export LD_LIBRARY_PATH="$work/host/usr/lib/aarch64-linux-gnu" PYTHONPATH="$work/host/python"
mkdir -p "$work/link-driver"
install -m755 "$here/aluminos-gcc-link.py" "$work/link-driver/x86_64-unknown-aluminos-gcc"
install -m755 "$here/aluminos-gcc-link.py" "$work/link-driver/x86_64-unknown-aluminos-g++"
export PATH="$work/link-driver:$work/host/python/bin:$ALUMINOS_LLVM:/usr/bin:/bin"
export PKG_CONFIG_LIBDIR="$ALUMINOS_SYSROOT/usr/lib/pkgconfig" PKG_CONFIG_SYSROOT_DIR="$ALUMINOS_SYSROOT" PKG_CONFIG_PATH=
mkdir -p "$work/logs/runtime/$arch" "$work/build"
exec > >(tee "$work/logs/runtime/$arch/$stage.log") 2>&1
case "$stage" in
libc)
cat > "$work/build/$arch-runtime.ini" <<MESON
[binaries]
c = ['$ALUMINOS_LLVM/clang', '--target=$arch-unknown-aluminos']
cpp = ['$ALUMINOS_LLVM/clang++', '--target=$arch-unknown-aluminos']
ar = '$ALUMINOS_LLVM/llvm-ar'
strip = '$ALUMINOS_LLVM/llvm-strip'
[host_machine]
system = 'aluminos'
cpu_family = '$arch'
cpu = '$arch'
endian = 'little'
[properties]
needs_exe_wrapper = true
[built-in options]
c_args = ['--sysroot=$ALUMINOS_SYSROOT', '-ffreestanding', '-fno-stack-protector', '-fno-pic', '-fno-pie', '-ftls-model=local-exec', '-D__aluminos__=1', '-D_GNU_SOURCE=1', $cpu_flags]
cpp_args = ['--sysroot=$ALUMINOS_SYSROOT', '-ffreestanding', '-fno-stack-protector', '-fno-pic', '-fno-pie', '-ftls-model=local-exec', '-nostdinc++', '-D__aluminos__=1', '-D_GNU_SOURCE=1', $cpu_flags]
c_link_args = ['-nostdlib', '-static', '-fuse-ld=lld']
cpp_link_args = ['-nostdlib', '-static', '-fuse-ld=lld']
MESON
python3 -m mesonbuild.mesonmain setup "$work/build/$arch-libc" "$work/native-source/mlibc" \
    --cross-file "$work/build/$arch-runtime.ini" --wrap-mode=nodownload --prefix=/usr --libdir=lib \
    -Ddefault_library=static -Db_staticpic=false -Dlibgcc_dependency=false -Dbuild_tests=false
ninja -C "$work/build/$arch-libc" -j "$jobs" libc.a
install -m644 "$work/build/$arch-libc/libc.a" "$ALUMINOS_SYSROOT/usr/lib/libc.a"
;;
builtins)
export ALUMINOS_BUILD_RUNTIME=1
cmake -S "$work/native-source/llvm/compiler-rt/lib/builtins" -B "$work/build/$arch-builtins" -G Ninja \
    -DCMAKE_TOOLCHAIN_FILE="$here/cmake/aluminos.cmake" -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_POSITION_INDEPENDENT_CODE=OFF -DCOMPILER_RT_DEFAULT_TARGET_ONLY=ON \
    -DCOMPILER_RT_BAREMETAL_BUILD=ON -DCOMPILER_RT_INCLUDE_TESTS=OFF \
    -DCMAKE_INSTALL_PREFIX=/usr -DCMAKE_EXPORT_COMPILE_COMMANDS=ON
cmake --build "$work/build/$arch-builtins" --parallel "$jobs"
DESTDIR="$ALUMINOS_SYSROOT" cmake --install "$work/build/$arch-builtins"
;;
*) exit 2;;
esac
