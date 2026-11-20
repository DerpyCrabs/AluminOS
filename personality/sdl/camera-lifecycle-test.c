// SPDX-License-Identifier: MIT
#include <SDL3/SDL.h>
#include <assert.h>
#include "camera-v1.h"

static unsigned open_count, close_count;
uint64_t aluminos_camera_v1_next(uint64_t previous) { return previous ? 0 : 1; }
AluminOSCameraMode aluminos_camera_v1_mode(uint64_t id, uint32_t index)
{
    assert(id == 1);
    return index ? (AluminOSCameraMode){0} : (AluminOSCameraMode){2, 640, 480, 333333};
}
uint64_t aluminos_camera_v1_open(uint64_t id, uint32_t index)
{
    assert(id == 1 && index == 0 && open_count == close_count);
    return ++open_count;
}
void aluminos_camera_v1_close(uint64_t token) { assert(token == ++close_count); }
AluminOSCameraFrame aluminos_camera_v1_acquire(uint64_t token)
{
    assert(token == open_count);
    return (AluminOSCameraFrame){0};
}
void aluminos_camera_v1_release(void *lease) { assert(!lease); }

void test_camera_lifecycle(void)
{
    assert(SDL_SetHint(SDL_HINT_CAMERA_DRIVER, "aluminos"));
    for (int i = 0; i < 2; ++i) {
        assert(SDL_InitSubSystem(SDL_INIT_CAMERA));
        int count;
        SDL_CameraID *devices = SDL_GetCameras(&count);
        assert(devices && count == 1);
        SDL_Camera *camera = SDL_OpenCamera(devices[0], NULL);
        assert(camera);
        SDL_free(devices);
        SDL_CloseCamera(camera);
        SDL_QuitSubSystem(SDL_INIT_CAMERA);
        assert(close_count == (unsigned)i + 1);
    }
}
