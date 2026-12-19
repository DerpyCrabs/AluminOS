// SPDX-License-Identifier: MIT
#include "../camera.h"
#include <assert.h>
#include <time.h>

static int waits, frames, closed, destroyed, scenario;

uint64_t aluminos_camera_v1_next(uint64_t previous) { assert(!previous); return 42; }
CameraMode aluminos_camera_v1_mode(uint64_t id, uint32_t i)
{
    assert(id == 42);
    const CameraMode modes[] = {
        {1, 800, 600, 100000}, {2, 800, 600, 1000000},
        {2, 640, 480, 400000}, {2, 800, 600, 400000}, {0}
    };
    return modes[i];
}
uint64_t aluminos_camera_v1_open(uint64_t id, uint32_t i) { assert(id == 42 && i == 3); return 9; }
void aluminos_camera_v1_close(uint64_t token) { assert(token == 9); ++closed; }
uint64_t aluminos_window_v1_create(const char *title, Geometry *g)
{
    assert(title && g->width == 800 && g->height == 600);
    return 17;
}
int aluminos_window_v1_visible(uint64_t id, int visible) { assert(id == 17 && visible); return 1; }
void aluminos_window_v1_destroy(uint64_t id) { assert(id == 17); ++destroyed; }
int aluminos_window_v1_poll(WindowEvent *event)
{
    static bool resized;
    if (!resized) {
        resized = true;
        *event = (WindowEvent){.window = 17, .kind = WINDOW_GEOMETRY, .geometry = {0, 0, 640, 480}};
        return 1;
    }
    if (waits && scenario == 0) {
        *event = (WindowEvent){.window = 17, .kind = WINDOW_CLOSE};
        return 1;
    }
    return 0;
}
int aluminos_camera_present(uint64_t token, uint64_t window, Geometry g)
{
    assert(token == 9 && window == 17 && (scenario || g.width == 640));
    assert(++frames <= 2);
    return scenario == 1 ? -1 : frames == 1;
}
bool camera_stop_requested(void) { return scenario == 2 && waits; }
int nanosleep(const struct timespec *delay, struct timespec *left)
{
    assert(!left && delay->tv_sec == 0 && delay->tv_nsec == 32000000);
    ++waits;
    return 0;
}
int main(void)
{
    for (; scenario < 3; ++scenario) {
        waits = frames = 0;
        assert(camera_main() == (scenario == 1));
        assert(waits == (scenario != 1));
        assert(closed == scenario + 1 && destroyed == closed);
    }
}
