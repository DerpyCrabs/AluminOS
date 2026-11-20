// SPDX-License-Identifier: MIT
#include <SDL3/SDL.h>

bool camera_preview(SDL_CameraID id);

int main(void)
{
    if (!SDL_Init(SDL_INIT_CAMERA | SDL_INIT_VIDEO)) {
        SDL_Log("Camera initialization failed: %s", SDL_GetError());
        return 1;
    }
    int count = 0;
    SDL_CameraID *ids = SDL_GetCameras(&count);
    bool success = false;
    if (count && ids)
        success = camera_preview(ids[0]);
    if (!success)
        SDL_Log("Camera preview unavailable: %s", count ? SDL_GetError() : "no camera detected");
    SDL_free(ids);
    SDL_QuitSubSystem(SDL_INIT_CAMERA | SDL_INIT_VIDEO);
    return success ? 0 : 1;
}
