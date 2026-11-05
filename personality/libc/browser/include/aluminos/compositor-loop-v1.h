/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_COMPOSITOR_LOOP_V1_H
#define ALUMINOS_COMPOSITOR_LOOP_V1_H
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
void aluminos_compositor_v1_assert_owner(void);
void aluminos_compositor_v1_enter(void);
uint32_t aluminos_compositor_v1_tick(void);
/* Browser owner: call only after renderer services have joined. */
void aluminos_compositor_v1_request_stop(void);
/* GPU owner only. Absolute CLOCK_MONOTONIC nanoseconds; zero clears the timer. */
void aluminos_compositor_v1_set_deadline(uint64_t);
/* Any admitted native task; wakes the dedicated compositor's epoch wait. */
void aluminos_gpu_v1_notify(void);
#ifdef __cplusplus
}
#endif
#endif
