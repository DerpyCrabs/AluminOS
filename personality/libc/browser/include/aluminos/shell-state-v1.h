/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_SHELL_STATE_V1_H
#define ALUMINOS_SHELL_STATE_V1_H
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
typedef struct {
    uint64_t revision, focused;
    uint32_t output_width, output_height, count, output_count;
    /* Root raster coordinates change on output reconfiguration, not window motion. */
    uint64_t viewport_revision;
} ShellSnapshot;
typedef struct {
    uint64_t id, view;
    int32_t x, y;
    uint32_t width, height, application, closing, workspace, tab_index, third_slot_plus_one, hidden, can_maximize, maximized;
    uint64_t group, active, header_request;
    uint32_t header_width, header_height, output;
} ShellWindow;
/* BrowserOwner only; copy state before posting work to another owner. */
ShellSnapshot aluminos_shell_snapshot_v1(void);
ShellWindow aluminos_shell_window_v1(uint32_t index);
#ifdef __cplusplus
}
#endif
#endif
