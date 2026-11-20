/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_DISPLAY_V1_H
#define ALUMINOS_DISPLAY_V1_H
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
typedef struct {
    uint64_t id;
    int32_t x, y;
    uint32_t width, height, refresh_millihz, reserved;
} AluminosDisplayOutput;
/* BrowserOwner only. Index is from shell snapshot's output_count. Zero extent
 * means no such output. Zero rate means unknown (e.g. firmware framebuffer),
 * never an assumed 60 Hz. Identity is stable within this display session. */
uint32_t aluminos_shell_refresh_option_v1(uint32_t output, uint32_t option);
uint32_t aluminos_shell_refresh_select_v1(uint32_t output, uint32_t rate);
AluminosDisplayOutput aluminos_shell_display_v1(uint32_t index);
#ifdef __cplusplus
}
#endif
#endif
