#!/usr/bin/env bash
# Run ONLY in an isolated directory on Spark 2/3. No sudo or global installs.
set -euo pipefail
case $(hostname -s) in spark-a862|spark-acb5) ;; *) echo 'Use Spark 2/3 only' >&2; exit 2;; esac
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
action=${1:-bootstrap}
[[ "$action" == bootstrap ]] || { echo "Engine builds use toolchains/cxx/current; entry.sh only bootstraps the SDK" >&2; exit 2; }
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
