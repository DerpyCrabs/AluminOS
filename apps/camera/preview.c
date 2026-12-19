// SPDX-License-Identifier: MIT
#include "camera.h"
#include <stdlib.h>
#include <time.h>

bool camera_preview(uint64_t id)
{
    uint32_t best = 0, interval = 0;
    int distance = 0;
    for (uint32_t i = 0;; ++i) {
        CameraMode mode = aluminos_camera_v1_mode(id, i);
        if (!mode.encoding) break;
        if (mode.encoding != CAMERA_YUY2 || !mode.interval_100ns) continue;
        int d = abs((int)mode.width - 800) + abs((int)mode.height - 600);
        if (!interval || mode.interval_100ns < interval || (mode.interval_100ns == interval && d < distance)) {
            best = i;
            interval = mode.interval_100ns;
            distance = d;
        }
    }
    if (!interval) return false;
    uint64_t token = aluminos_camera_v1_open(id, best);
    if (!token) return false;

    Geometry bounds = {0, 0, 800, 600};
    uint64_t window = aluminos_window_v1_create("Camera", &bounds);
    bool ok = window && aluminos_window_v1_visible(window, 1);
    uint32_t ms = interval / 10000;
    struct timespec delay = {0, (ms < 1 ? 1 : ms > 32 ? 32 : ms) * 1000000L};
    while (ok && !camera_stop_requested()) {
        WindowEvent event;
        int status;
        while ((status = aluminos_window_v1_poll(&event)) > 0) {
            if (event.window != window) continue;
            if (event.kind == WINDOW_CLOSE) goto done;
            if (event.kind == WINDOW_GEOMETRY) bounds = event.geometry;
        }
        if (status < 0) { ok = false; break; }
        int result = aluminos_camera_present(token, window, bounds);
        if (result < 0) ok = false;
        if (!result) nanosleep(&delay, NULL);
    }
done:
    if (window) aluminos_window_v1_destroy(window);
    aluminos_camera_v1_close(token);
    return ok;
}
