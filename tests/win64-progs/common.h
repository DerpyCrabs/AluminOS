#pragma once
#include <windows.h>

static inline DWORD str_len(const char *s)
{
    DWORD n = 0;
    while (s[n]) ++n;
    return n;
}

static inline int mem_eq(const void *a, const void *b, SIZE_T n)
{
    const unsigned char *left = a, *right = b;
    for (SIZE_T i = 0; i < n; ++i)
        if (left[i] != right[i]) return 0;
    return 1;
}

static inline void write_str(const char *s)
{
    DWORD n = str_len(s), written;
    HANDLE output = GetStdHandle(STD_OUTPUT_HANDLE);
    while (n) {
        if (!WriteFile(output, s, n, &written, NULL) || !written)
            ExitProcess(254);
        s += written;
        n -= written;
    }
}

static inline void write_hex(unsigned long long v)
{
    char buf[19] = "0x";
    for (int i = 17; i >= 2; --i) {
        buf[i] = "0123456789abcdef"[v & 15];
        v >>= 4;
    }
    write_str(buf);
}

static inline _Noreturn void fail(const char *msg, unsigned int code)
{
    write_str(msg);
    write_str(" (");
    write_hex(code);
    write_str(")\n");
    ExitProcess(code);
}

static inline void write_u64(ULONGLONG value)
{
    char digits[21];
    char *p = digits + sizeof(digits) - 1;
    *p = 0;
    do {
        *--p = '0' + value % 10;
        value /= 10;
    } while (value);
    write_str(p);
}

static inline LONGLONG clock_ticks(void)
{
    LARGE_INTEGER ticks;
    if (!QueryPerformanceCounter(&ticks)) fail("Clock unavailable", 1);
    return ticks.QuadPart;
}

static inline LONGLONG clock_frequency(void)
{
    LARGE_INTEGER frequency;
    if (!QueryPerformanceFrequency(&frequency) || frequency.QuadPart <= 0)
        fail("Clock frequency unavailable", 1);
    return frequency.QuadPart;
}
