// SPDX-License-Identifier: MIT
#pragma once
#include <stdint.h>

// Start enumeration with zero. Handles expire on removal and are never reused.
uint64_t aluminos_camera_v1_next(uint64_t previous);
typedef struct {
    uint32_t encoding; // 0: end or removed, 1: MJPEG, 2: YUY2
    uint32_t width, height, interval_100ns;
} AluminOSCameraMode;
AluminOSCameraMode aluminos_camera_v1_mode(uint64_t handle, uint32_t index);
uint64_t aluminos_camera_v1_open(uint64_t handle, uint32_t mode_index);
void aluminos_camera_v1_close(uint64_t token);
typedef struct {
    const uint8_t *pixels;
    uintptr_t bytes;
    uint64_t stamp_ns;
    void *lease;
    uint32_t status; // 0 pending, 1 frame, 2 closed or disconnected
} AluminOSCameraFrame;
AluminOSCameraFrame aluminos_camera_v1_acquire(uint64_t token);
void aluminos_camera_v1_release(void *lease);
