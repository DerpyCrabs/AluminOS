// SPDX-License-Identifier: MIT
#pragma once
#include <stdbool.h>
#include <stdint.h>

typedef struct { uint32_t encoding, width, height, interval_100ns; } CameraMode;
typedef struct { int32_t x, y; uint32_t width, height; } Geometry;
typedef struct {
    uint64_t window, timestamp_ns;
    uint32_t kind, code, flags;
    float x, y;
    Geometry geometry;
} WindowEvent;

enum { WINDOW_CLOSE = 6, WINDOW_GEOMETRY = 7, CAMERA_YUY2 = 2 };
uint64_t aluminos_camera_v1_next(uint64_t);
CameraMode aluminos_camera_v1_mode(uint64_t, uint32_t);
uint64_t aluminos_camera_v1_open(uint64_t, uint32_t);
void aluminos_camera_v1_close(uint64_t);
uint64_t aluminos_window_v1_create(const char *, Geometry *);
int aluminos_window_v1_visible(uint64_t, int);
int aluminos_window_v1_poll(WindowEvent *);
void aluminos_window_v1_destroy(uint64_t);
int aluminos_camera_present(uint64_t token, uint64_t window, Geometry);
bool camera_stop_requested(void);
int camera_main(void);
bool camera_preview(uint64_t id);
