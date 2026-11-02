#pragma once
#include <stddef.h>

namespace AluminOSShell {
// Evict the oldest stored responses first. Entry count also bounds header-only
// and unfinished responses; body size alone would not bound cache ownership.
template<typename Map>
void trim_http_cache(Map& entries, size_t byte_limit, size_t entry_limit)
{
    size_t bytes = 0, count = 0;
    for (auto const& bucket : entries) {
        count += bucket.value.size();
        for (auto const& entry : bucket.value)
            bytes += entry.response_body.size();
    }
    while (bytes > byte_limit || count > entry_limit) {
        auto key = entries.begin()->key;
        size_t index = 0;
        auto oldest = entries.begin()->value[0].response_time;
        for (auto const& bucket : entries) {
            for (size_t i = 0; i < bucket.value.size(); ++i) {
                if (bucket.value[i].response_time < oldest) {
                    oldest = bucket.value[i].response_time;
                    key = bucket.key;
                    index = i;
                }
            }
        }
        auto& bucket = entries.get(key).value();
        bytes -= bucket[index].response_body.size();
        --count;
        bucket.remove(index);
        if (bucket.is_empty()) entries.remove(key);
    }
}
}
