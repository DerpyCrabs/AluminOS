/* Bounded, unpublished evdev reports. The caller owns the transport entries.
 * Kept independent of QEMU types so the real policy can be regression tested. */
#ifndef ALUMINOS_INPUT_REPORTS_H
#define ALUMINOS_INPUT_REPORTS_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#define INPUT_PENDING_LIMIT 4096
static bool input_report_room(size_t count) { return count < INPUT_PENDING_LIMIT; }
static uint16_t input_report_word(const void *queue, size_t stride, size_t index, size_t offset)
{
    const uint8_t *p = (const uint8_t *)queue + stride * index + offset;
    return (uint16_t)p[0] | (uint16_t)p[1] << 8;
}
static bool input_report_sync(const void *queue, size_t stride, size_t index)
{
    return input_report_word(queue, stride, index, 0) == 0 &&
           input_report_word(queue, stride, index, 2) == 0;
}
static bool input_report_motion(const void *queue, size_t stride, size_t begin)
{
    uint16_t x = input_report_word(queue, stride, begin, 2);
    uint16_t y = input_report_word(queue, stride, begin + 1, 2);
    return input_report_word(queue, stride, begin, 0) == 3 &&
           input_report_word(queue, stride, begin + 1, 0) == 3 &&
           x <= 1 && y <= 1 && x != y && input_report_sync(queue, stride, begin + 2);
}
static size_t input_report_compact(void *queue, size_t stride, size_t count)
{
    if (count >= 6 && input_report_motion(queue, stride, count - 3) &&
        input_report_motion(queue, stride, count - 6) &&
        (count == 6 || input_report_sync(queue, stride, count - 7))) {
        memmove((uint8_t *)queue + stride * (count - 6),
                (uint8_t *)queue + stride * (count - 3), 3 * stride);
        return count - 3;
    }
    return count;
}
static size_t input_report_front(const void *queue, size_t stride, size_t count)
{
    for (size_t i = 0; i < count; i++) {
        if (input_report_sync(queue, stride, i)) { return i + 1; }
    }
    return 0; /* Never publish an incomplete report. */
}
#endif
