/* SPDX-License-Identifier: MIT */
#pragma once
#include <stdint.h>

/* Trusted native window-owner adapter. Tokens are live owner identities, not
 * pointers, SDL IDs or output indices. Calls run on the application's UI task.
 * Geometry and refresh rates come from Display; no monitor defaults here.
 * Zero return denotes failure, except poll: 0 empty, 1 event, -1 failed. */
typedef struct {
    int32_t x, y;
    uint32_t width, height, refresh_millihz;
} AluminosWindowOutput;
typedef struct { int32_t x, y; uint32_t width, height; } AluminosWindowGeometry;
enum AluminosWindowEventKind {
    ALUMINOS_WINDOW_KEY = 1, ALUMINOS_WINDOW_MOTION, ALUMINOS_WINDOW_BUTTON,
    ALUMINOS_WINDOW_WHEEL, ALUMINOS_WINDOW_FOCUS, ALUMINOS_WINDOW_CLOSE,
    ALUMINOS_WINDOW_GEOMETRY
};
typedef struct {
    uint64_t window, timestamp_ns;
    uint32_t kind, code;
    /* Key code is the USB HID keyboard usage (SDL scancode). Button code uses
     * SDL's left=1, middle=2, right=3 order. flags: pressed/focused/relative. */
    uint32_t flags;
    float x, y;
    AluminosWindowGeometry geometry;
} AluminosWindowEvent;
int aluminos_window_v1_output(uint32_t index, AluminosWindowOutput *);
uint64_t aluminos_window_v1_create(const char *title, AluminosWindowGeometry *);
int aluminos_window_v1_geometry(uint64_t, AluminosWindowGeometry *);
int aluminos_window_v1_fullscreen(uint64_t, uint32_t output, int enabled, AluminosWindowGeometry *);
int aluminos_window_v1_visible(uint64_t, int visible);
int aluminos_window_v1_title(uint64_t, const char *);
int aluminos_window_v1_relative(uint64_t, int enabled);
void aluminos_window_v1_destroy(uint64_t);
int aluminos_window_v1_poll(AluminosWindowEvent *);
