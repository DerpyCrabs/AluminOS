#pragma once
#include "../../toolchains/cxx/libc-memory-latency/retention-log.h"

namespace AluminOSShell::Diagnostics {
// The borrowed Error/StringView remain live throughout this stack-only report.
// A sign bit plus magnitude preserves even INT_MIN without signed negation.
template<class Error>
inline void theme_load_failure(uint64_t view, uint32_t width, uint32_t height, uint64_t last_view, Error const& error)
{
    auto code = static_cast<int64_t>(error.code());
    auto magnitude = code < 0 ? uint64_t(-(code + 1)) + 1 : uint64_t(code);
    auto literal = error.string_literal();
    uint64_t hash = 14695981039346656037ULL;
    for (size_t i = 0; i < literal.length(); ++i)
        hash = (hash ^ static_cast<unsigned char>(literal[i])) * 1099511628211ULL;
    AluminosRetention12::Log log("AluminOS-shell-theme-load-error");
    log.field("view", view);
    log.field("width", width);
    log.field("height", height);
    log.field("last-view", last_view);
    log.field("kind", static_cast<uint64_t>(error.kind()));
    log.field("is-errno", error.is_errno());
    log.field("code", magnitude);
    log.field("code-negative", code < 0);
    log.field("literal-length", literal.length());
    log.field("literal-hash", hash);
    log.emit();
}
}
