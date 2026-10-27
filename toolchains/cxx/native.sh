#!/usr/bin/env bash
set -euo pipefail
case $(hostname -s) in spark-a862|spark-acb5) ;; *) echo 'Use Spark 2/3 only' >&2; exit 2;; esac
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
work=${CXX_WORK:-$HOME/Projects/AluminOS-cxx-entry}
jobs=${CXX_JOBS:-8}
[[ "$work" = /* && "$work" != *[[:space:]]* && "$jobs" =~ ^[1-8]$ ]] || exit 2
port="$here/../../personality/libc"
stage=${1:?headers|runtimes|deps|archives}
arch=${2:?aarch64|x86_64}
case "$arch" in aarch64|x86_64) ;; *) exit 2;; esac
unset ALUMINOS_BUILD_RUNTIME CPATH C_INCLUDE_PATH CPLUS_INCLUDE_PATH OBJC_INCLUDE_PATH LIBRARY_PATH CFLAGS CXXFLAGS CPPFLAGS LDFLAGS CMAKE_PREFIX_PATH
export ALUMINOS_LLVM="$work/host/usr/lib/llvm-19/bin" ALUMINOS_ARCH="$arch" ALUMINOS_SYSROOT="$work/sysroots/$arch"
export LD_LIBRARY_PATH="$work/host/usr/lib/aarch64-linux-gnu" PYTHONPATH="$work/host/python"
export PATH="$work/host/python/bin:$ALUMINOS_LLVM:/usr/bin:/bin"
export PKG_CONFIG_SYSROOT_DIR="$ALUMINOS_SYSROOT" PKG_CONFIG_LIBDIR="$ALUMINOS_SYSROOT/usr/lib/pkgconfig:$ALUMINOS_SYSROOT/usr/share/pkgconfig" PKG_CONFIG_PATH=
mkdir -p "$work/build" "$work/logs/native/$arch" "$ALUMINOS_SYSROOT"
exec > >(tee "$work/logs/native/$arch/$stage.log") 2>&1
common=(-G Ninja -DCMAKE_TOOLCHAIN_FILE="$here/cmake/aluminos.cmake" -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX=/usr -DCMAKE_POSITION_INDEPENDENT_CODE=OFF -DCMAKE_EXPORT_COMPILE_COMMANDS=ON)
case "$stage" in
headers)
    cat > "$work/build/$arch-headers.ini" <<MESON
[host_machine]
system = 'aluminos'
cpu_family = '$arch'
cpu = '$arch'
endian = 'little'
MESON
    python3 -m mesonbuild.mesonmain setup "$work/build/$arch-headers" "$work/native-source/mlibc" --cross-file "$work/build/$arch-headers.ini" --wrap-mode=nodownload -Dheaders_only=true --prefix=/usr
    DESTDIR="$ALUMINOS_SYSROOT" python3 -m mesonbuild.mesonmain install -C "$work/build/$arch-headers"
    cp -a "$port/include/." "$ALUMINOS_SYSROOT/usr/include/"
    ;;
runtimes)
    export ALUMINOS_BUILD_RUNTIME=1
    cmake --fresh -S "$work/native-source/llvm/runtimes" -B "$work/build/$arch-runtimes" "${common[@]}" \
        -DLLVM_ENABLE_RUNTIMES='libcxx;libcxxabi' -DLLVM_DEFAULT_TARGET_TRIPLE="$arch-unknown-aluminos" \
        -DLLVM_INCLUDE_TESTS=OFF -DLIBCXX_INCLUDE_TESTS=OFF -DLIBCXX_INCLUDE_BENCHMARKS=OFF -DLIBCXXABI_INCLUDE_TESTS=OFF \
        -DLIBCXX_ENABLE_SHARED=OFF -DLIBCXXABI_ENABLE_SHARED=OFF \
        -DLIBCXX_ENABLE_EXCEPTIONS=OFF -DLIBCXXABI_ENABLE_EXCEPTIONS=OFF -DLIBCXXABI_USE_LLVM_UNWINDER=OFF \
        -DLIBCXX_HAS_PTHREAD_API=ON -DLIBCXXABI_HAS_PTHREAD_API=ON \
        -DLIBCXX_HAS_PTHREAD_LIB=OFF -DLIBCXX_HAS_RT_LIB=OFF -DLIBCXX_HAS_ATOMIC_LIB=OFF \
        -DLIBCXX_HAS_GCC_LIB=OFF -DLIBCXX_HAS_GCC_S_LIB=OFF \
        -DLIBCXXABI_HAS_PTHREAD_LIB=OFF -DLIBCXXABI_HAS_DL_LIB=OFF -DLIBCXXABI_HAS_C_LIB=OFF \
        -DLIBCXXABI_HAS_GCC_LIB=OFF -DLIBCXXABI_HAS_GCC_S_LIB=OFF -DLIBCXXABI_HAS_CXA_THREAD_ATEXIT_IMPL=OFF \
        -DLIBCXX_ENABLE_LOCALIZATION="${CXX_LOCALIZATION:-OFF}" -DLIBCXX_ENABLE_FILESYSTEM=OFF -DLIBCXX_ENABLE_RANDOM_DEVICE=OFF
    cmake --build "$work/build/$arch-runtimes" --target cxx cxxabi cxx_experimental --parallel "$jobs"
    DESTDIR="$ALUMINOS_SYSROOT" cmake --install "$work/build/$arch-runtimes"
    ;;
deps)
    for dep in simdutf fastfloat; do
        cmake --fresh -S "$work/native-source/$dep" -B "$work/build/$arch-$dep" "${common[@]}" \
            -DSIMDUTF_TESTS=OFF -DSIMDUTF_TOOLS=OFF -DSIMDUTF_BENCHMARKS=OFF -DSIMDUTF_ICONV=OFF \
            -DFASTFLOAT_TEST=OFF -DFASTFLOAT_BENCHMARKS=OFF
        cmake --build "$work/build/$arch-$dep" --parallel "$jobs"
        DESTDIR="$ALUMINOS_SYSROOT" cmake --install "$work/build/$arch-$dep"
    done
    ;;
archives)
    cmake --fresh -S "$work/native-source/ladybird/Meta/Lagom" -B "$work/build/$arch-native-lagom" "${common[@]}" \
        -DCMAKE_PREFIX_PATH="$ALUMINOS_SYSROOT/usr" -DALUMINOS_ARCHIVES_ONLY=ON -DLAGOM_TOOLS_ONLY=ON \
        -DBUILD_SHARED_LIBS=OFF -DENABLE_SWIFT=OFF -DENABLE_LTO_FOR_RELEASE=OFF -DBUILD_TESTING=OFF \
        -DCMAKE_DISABLE_FIND_PACKAGE_Backtrace=ON -DCMAKE_DISABLE_FIND_PACKAGE_cpptrace=ON
    cmake --build "$work/build/$arch-native-lagom" --target AK LibCoreMinimal --parallel "$jobs"
    ;;
*) exit 2;;
esac
