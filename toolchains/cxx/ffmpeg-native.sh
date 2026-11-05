# Sourced by browser.sh; native codecs, no OS network/device discovery.
[[ "$arch" != host ]] || exit 2
video_options=()
if [[ -n "${ALUMINOS_FFMPEG_VULKAN_HEADERS:-}" ]]; then
    # The application supplies its owned VkDevice and proc-address callback.
    # Do not find a host Vulkan SDK or enable Linux hardware-device backends.
    [[ "$ALUMINOS_FFMPEG_VULKAN_HEADERS" = /* && "$ALUMINOS_FFMPEG_VULKAN_HEADERS" != *[[:space:]]* && -f "$ALUMINOS_FFMPEG_VULKAN_HEADERS/vulkan/vulkan.h" ]] || {
        echo 'ALUMINOS_FFMPEG_VULKAN_HEADERS must name an absolute Vulkan include directory' >&2
        exit 2
    }
    target_flags+=" -I$ALUMINOS_FFMPEG_VULKAN_HEADERS"
    video_options=(--enable-vulkan --enable-hwaccel=h264_vulkan)
    video_patch="$(dirname -- "${BASH_SOURCE[0]}")/ffmpeg-native-vulkan.patch"
    video_patch=$(realpath "$video_patch")
    # --force prevents patch from silently changing -R back to forward mode.
    if ! patch --force --fuzz=0 -d "$src/ffmpeg" -p1 -i "$video_patch" --reverse --dry-run >/dev/null 2>&1; then
        patch --batch --fuzz=0 -d "$src/ffmpeg" -p1 -i "$video_patch" --forward
    fi
fi
mkdir -p "$work/build/$arch-ffmpeg"
cd "$work/build/$arch-ffmpeg"
# A kernel component has no ELF process auxiliary vector/startup stack.
# Exclude that LSB API even though mlibc exports a loader-dependent definition.
export ALUMINOS_LIBC_SYMBOLS="$PWD/libc-functions.txt"
"$ALUMINOS_LLVM/llvm-nm" --defined-only --format=posix "$prefix/lib/libc.a" | awk '($2 == "T" || $2 == "W") && $1 != "getauxval" {print $1}' | sort -u > "$ALUMINOS_LIBC_SYMBOLS"
"$src/ffmpeg/configure" --prefix=/usr --libdir=/usr/lib --target-os=aluminos --arch="$arch" \
    --enable-cross-compile --cc="$ALUMINOS_LLVM/clang $target_flags" \
    --cxx="$ALUMINOS_LLVM/clang++ $target_cxx_flags" --ar="$ALUMINOS_LLVM/llvm-ar" \
    --nm="$ALUMINOS_LLVM/llvm-nm" --ranlib="$ALUMINOS_LLVM/llvm-ranlib" \
    --extra-ldflags='-fuse-ld=lld -nostdlib -static -Wl,-e,main' \
    --disable-shared --enable-static --disable-asm --disable-autodetect --disable-programs \
    --disable-doc --disable-network --disable-avdevice --disable-avfilter --disable-swscale \
    --disable-everything --enable-avcodec --enable-avformat --enable-swresample \
    --enable-decoder=aac,flac,mp3,opus,pcm_s16le,vorbis,vp8,vp9,h264 \
    --enable-demuxer=matroska,mov,ogg,wav,flac,mp3,aac \
    --enable-parser=aac,flac,mpegaudio,opus,vorbis,vp8,vp9,h264 "${video_options[@]}"
if (( ${#video_options[@]} )); then
    # Configure may silently disable an accelerator when a dependency is absent.
    grep -qx '#define CONFIG_H264_VULKAN_HWACCEL 1' config_components.h || {
        echo 'FFmpeg did not enable the requested Vulkan H264 decoder' >&2
        exit 1
    }
fi
make -j "$jobs"
make DESTDIR="$ALUMINOS_SYSROOT" install-libs install-headers
