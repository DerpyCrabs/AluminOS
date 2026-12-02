// SPDX-License-Identifier: MIT
#include <SDL3/SDL.h>

// The caller owns SDL initialization and the selected camera ID.
bool camera_preview(SDL_CameraID id)
{
    int count = 0;
    SDL_CameraSpec **modes = SDL_GetCameraSupportedFormats(id, &count);
    SDL_Camera *camera = NULL;
    // Prefer fluid motion, then the resolution closest to the preview window.
    const SDL_CameraSpec *best = NULL;
    Sint64 best_distance = 0;
    for (int i = 0; i < count; ++i) {
        const SDL_CameraSpec *m = modes[i];
        if (m->format != SDL_PIXELFORMAT_YUY2 || m->framerate_denominator <= 0) continue;
        Sint64 distance = SDL_abs(m->width - 800) + SDL_abs(m->height - 600);
        Sint64 rate_delta = best ? (Sint64)m->framerate_numerator * best->framerate_denominator -
            (Sint64)best->framerate_numerator * m->framerate_denominator : 0;
        if (!best || rate_delta > 0 || (rate_delta == 0 && distance < best_distance)) {
            best = m;
            best_distance = distance;
        }
    }
    Uint64 frame_interval_ms = 16;
    if (best) {
        if (best->framerate_numerator > 0)
            frame_interval_ms = SDL_max(1, (Uint64)1000 * best->framerate_denominator / best->framerate_numerator);
        camera = SDL_OpenCamera(id, best);
    }
    SDL_free(modes);
    if (!camera)
        return SDL_SetError("Could not open a YUY2 camera stream");

    SDL_Window *window = SDL_CreateWindow("Camera", 800, 600, SDL_WINDOW_RESIZABLE | SDL_WINDOW_VULKAN);
    SDL_Renderer *renderer = window ? SDL_CreateRenderer(window, "vulkan") : NULL;
    SDL_Texture *texture = NULL;
    bool ok = renderer != NULL;
    bool first_frame = true;
    while (ok) {
#ifdef __aluminos__
        extern bool camera_stop_requested(void);
        if (camera_stop_requested()) break;
#endif
        SDL_Event event;
        while (SDL_PollEvent(&event)) {
            if (event.type == SDL_EVENT_QUIT || (event.type == SDL_EVENT_WINDOW_CLOSE_REQUESTED &&
                event.window.windowID == SDL_GetWindowID(window)))
                goto done;
            if ((event.type == SDL_EVENT_CAMERA_DEVICE_REMOVED || event.type == SDL_EVENT_CAMERA_DEVICE_DENIED) &&
                event.cdevice.which == id) {
                ok = SDL_SetError("Camera disconnected or access denied");
                goto done;
            }
        }
        SDL_Surface *frame = SDL_AcquireCameraFrame(camera, NULL);
        if (!frame) {
            // Leave events queued for the handlers above. Shutdown also sets an atomic flag.
            SDL_WaitEventTimeout(NULL, (Sint32)SDL_min(frame_interval_ms, 32));
            continue;
        }
        if (!texture) {
            texture = SDL_CreateTexture(renderer, frame->format, SDL_TEXTUREACCESS_STREAMING, frame->w, frame->h);
            ok = texture && SDL_SetRenderLogicalPresentation(renderer, frame->w, frame->h,
                                                              SDL_LOGICAL_PRESENTATION_LETTERBOX);
        }
        ok = ok && SDL_UpdateTexture(texture, NULL, frame->pixels, frame->pitch);
        SDL_ReleaseCameraFrame(camera, frame);
        ok = ok && SDL_RenderClear(renderer) && SDL_RenderTexture(renderer, texture, NULL, NULL) &&
             SDL_RenderPresent(renderer);
        if (ok && first_frame) {
            SDL_Log("Camera preview started on %s", SDL_GetRendererName(renderer));
            first_frame = false;
        }
    }
done: ;
    char error[256];
    if (!ok) SDL_strlcpy(error, SDL_GetError(), sizeof(error));
    if (texture) SDL_DestroyTexture(texture);
    if (renderer) SDL_DestroyRenderer(renderer);
    if (window) SDL_DestroyWindow(window);
    SDL_CloseCamera(camera);
    return ok || SDL_SetError("%s", error);
}
