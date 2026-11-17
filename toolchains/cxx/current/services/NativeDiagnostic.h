// SPDX-License-Identifier: MIT
#pragma once
#include <errno.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

namespace AluminOS {
// stderr's unbuffered formatter can issue several writes for one fprintf.
// Assemble the record first: the native console holds its lock for one write.
__attribute__((format(printf, 1, 2)))
inline bool native_diagnostic(char const* format, ...)
{
    char local[512];
    va_list args;
    va_start(args, format);
    int length = vsnprintf(local, sizeof(local), format, args);
    va_end(args);
    if (length < 0)
        return false;
    char* record = local;
    if (static_cast<size_t>(length) >= sizeof(local)) {
        record = static_cast<char*>(malloc(static_cast<size_t>(length) + 1));
        if (!record)
            return false;
        va_start(args, format);
        int repeated = vsnprintf(record, static_cast<size_t>(length) + 1, format, args);
        va_end(args);
        if (repeated != length) {
            free(record);
            return false;
        }
    }
    ssize_t written;
    do {
        written = write(STDERR_FILENO, record, static_cast<size_t>(length));
    } while (written < 0 && errno == EINTR);
    if (record != local)
        free(record);
    // A partial record must not be completed through another unlocked write.
    return written == length;
}
}
