#pragma once
#include <stddef.h>
#include <stdint.h>
#include <aluminos/runtime-v1.h>
// No formatting library, heap, lock or callback to an allocator. LibcLog's
// existing native route scans this NUL buffer and writes bytes to the console.
namespace AluminosRetention12 {
class Log {
    char data[1024] {};
    size_t count { 0 };
    void byte(char value) { if (count + 1 < sizeof(data)) data[count++] = value; }
public:
    explicit Log(char const* prefix) { text(prefix); }
    void text(char const* value) { while (*value) byte(*value++); }
    void field(char const* name, uint64_t value) {
        byte(' '); text(name); byte('=');
        char digits[20]; size_t used = 0;
        do { digits[used++] = static_cast<char>('0' + value % 10); value /= 10; } while (value);
        while (used) byte(digits[--used]);
    }
    void emit() { byte('\n'); data[count] = 0; aluminos_libc_v1_LibcLog(data); }
};
}
