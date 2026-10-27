#!/usr/bin/env bash
set -euo pipefail
[[ $(hostname -s) == spark-a862 ]] || { echo 'Spark 2 only' >&2; exit 1; }
work=${CXX_WORK:-$HOME/Projects/AluminOS-cxx-entry}
export LD_LIBRARY_PATH="$work/host/usr/lib/aarch64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
mkdir -p "$work/logs/native-browser"
probe=$(mktemp "$work/interaction-abi.XXXXXX.c")
trap 'rm -f "$probe"' EXIT
cat > "$probe" <<'EOF'
#include <aluminos/interaction-v1.h>
#ifdef __cplusplus
#define CHECK static_assert
#else
#define CHECK _Static_assert
#endif
CHECK(sizeof(AluminosInteractionSession) == 16, "session layout");
CHECK(sizeof(AluminosInteractionOwnedText) == 32, "owned text layout");
CHECK(sizeof(AluminosInteractionEdit) == 40, "edit layout");
CHECK(offsetof(AluminosInteractionEdit, text) == 24, "edit text offset");
CHECK(sizeof(AluminosInteractionEdits) == 32, "batch layout");
CHECK(sizeof(AluminosInteractionResult) == 40, "result layout");
CHECK(sizeof(AluminosInteractionFocusResult) == 56, "focus layout");
CHECK(sizeof(AluminosInteractionKeyEvent) == 16, "key layout");
CHECK(ALUMINOS_INTERACTION_PASTE == 3, "explicit command tag");
CHECK(ALUMINOS_INTERACTION_CLIPBOARD_REQUEST == 7, "explicit action tag");
EOF
for arch in aarch64 x86_64; do
    flags=()
    if [[ $arch == aarch64 ]]; then flags=(-mabi=aapcs -mtp=el1); else flags=(-mno-red-zone); fi
    for language in c c++; do
        "$work/host/usr/lib/llvm-19/bin/clang" --target="$arch-unknown-aluminos" \
            --sysroot="$work/sysroots/$arch" -ffreestanding -nostdinc \
            -isystem "$work/sysroots/$arch/usr/include" \
            -isystem "$work/host/usr/lib/llvm-19/lib/clang/19/include" \
            -I "$work/recipe/personality/libc/browser/include" \
            "${flags[@]}" -x "$language" -fsyntax-only -Werror "$probe"
        echo "$arch $language: interaction C ABI declarations and layout pass; no runtime claim"
    done
done
