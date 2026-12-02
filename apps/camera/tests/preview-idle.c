// SPDX-License-Identifier: MIT
// Build with cc preview-idle.c $(pkg-config --cflags --libs sdl3).
#include <SDL3/SDL.h>
#include <assert.h>

static SDL_CameraSpec mode = { .format = SDL_PIXELFORMAT_YUY2, .width = 800, .height = 600 };
static SDL_EventType termination;
static int expected_ms, waits;
static SDL_Window *preview_window;

static SDL_CameraSpec **formats(SDL_CameraID id, int *count)
{
    assert(id == 1);
    SDL_CameraSpec **result = SDL_malloc(sizeof(*result));
    assert(result);
    result[0] = &mode;
    *count = 1;
    return result;
}

static bool wait_for_event(SDL_Event *event, Sint32 timeout)
{
    assert(!event && timeout == expected_ms && ++waits == 1);
    if (!termination) return false;
    SDL_Event queued = { .type = termination };
    if (termination == SDL_EVENT_WINDOW_CLOSE_REQUESTED)
        queued.window.windowID = SDL_GetWindowID(preview_window);
    else
        queued.cdevice.which = 1;
    assert(SDL_PushEvent(&queued));
    return true;
}

static bool camera_stop_requested(void) { return !termination && waits; }

#define __aluminos__ 1
#define SDL_GetCameraSupportedFormats formats
#define SDL_OpenCamera(id, spec) ((SDL_Camera *)(spec))
#define SDL_CreateWindow(title, w, h, flags) (preview_window = SDL_CreateWindow(title, w, h, SDL_WINDOW_HIDDEN))
#define SDL_CreateRenderer(window, name) SDL_CreateRenderer(window, "software")
#define SDL_AcquireCameraFrame(camera, timestamp) NULL
#define SDL_CloseCamera(camera) ((void)(camera))
#define SDL_WaitEventTimeout wait_for_event
#include "../preview.c"

static void check(int numerator, int denominator, int timeout, SDL_EventType event, bool success)
{
    mode.framerate_numerator = numerator;
    mode.framerate_denominator = denominator;
    expected_ms = timeout;
    termination = event;
    waits = 0;
    assert(camera_preview(1) == success);
    assert(waits == 1);
}

int main(void)
{
    SDL_SetHint(SDL_HINT_VIDEO_DRIVER, "dummy");
    assert(SDL_Init(SDL_INIT_VIDEO));
    check(60000, 1001, 16, SDL_EVENT_WINDOW_CLOSE_REQUESTED, true);
    check(30, 1, 32, SDL_EVENT_CAMERA_DEVICE_REMOVED, false);
    check(1, 1, 32, 0, true);
    check(0, 1, 16, SDL_EVENT_CAMERA_DEVICE_DENIED, false);
    check(2000, 1, 1, SDL_EVENT_QUIT, true);
    SDL_Quit();
}
