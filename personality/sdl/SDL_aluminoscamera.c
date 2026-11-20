// SPDX-License-Identifier: MIT
#include "SDL_internal.h"
#include "../SDL_syscamera.h"
#include "camera-v1.h"

struct SDL_PrivateCameraData {
    uint64_t token;
    AluminOSCameraFrame next;
};

static SDL_PixelFormat pixel_format(uint32_t encoding)
{
    return encoding == 1 ? SDL_PIXELFORMAT_MJPG :
           encoding == 2 ? SDL_PIXELFORMAT_YUY2 : SDL_PIXELFORMAT_UNKNOWN;
}

static void detect(void)
{
    for (uint64_t id = aluminos_camera_v1_next(0); id; id = aluminos_camera_v1_next(id)) {
        CameraFormatAddData formats = {0};
        for (uint32_t i = 0;; ++i) {
            AluminOSCameraMode mode = aluminos_camera_v1_mode(id, i);
            if (!mode.encoding) break;
            SDL_PixelFormat format = pixel_format(mode.encoding);
            if (format && mode.interval_100ns && mode.interval_100ns <= SDL_MAX_SINT32)
                SDL_AddCameraFormat(&formats, format,
                    format == SDL_PIXELFORMAT_MJPG ? SDL_COLORSPACE_SRGB : SDL_COLORSPACE_BT709_LIMITED,
                    mode.width, mode.height, 10000000, mode.interval_100ns);
        }
        if (formats.num_specs)
            SDL_AddCamera("USB camera", SDL_CAMERA_POSITION_UNKNOWN, formats.num_specs, formats.specs, (void *)(uintptr_t)id);
        SDL_free(formats.specs);
    }
}

static bool open_camera(SDL_Camera *camera, const SDL_CameraSpec *spec)
{
    uint64_t id = (uintptr_t)camera->handle;
    for (uint32_t i = 0;; ++i) {
        AluminOSCameraMode m = aluminos_camera_v1_mode(id, i);
        if (!m.encoding) break;
        if (pixel_format(m.encoding) != spec->format || m.width != (uint32_t)spec->width ||
            m.height != (uint32_t)spec->height ||
            (uint64_t)m.interval_100ns * spec->framerate_numerator != UINT64_C(10000000) * spec->framerate_denominator)
            continue;
        camera->hidden = SDL_calloc(1, sizeof(*camera->hidden));
        if (!camera->hidden) return false;
        camera->hidden->token = aluminos_camera_v1_open(id, i);
        if (camera->hidden->token) {
            SDL_CameraPermissionOutcome(camera, true);
            return true;
        }
        SDL_free(camera->hidden);
        camera->hidden = NULL;
        break;
    }
    return SDL_SetError("Camera or capture mode unavailable");
}

static bool wait_camera(SDL_Camera *camera)
{
    while (!SDL_GetAtomicInt(&camera->shutdown)) {
        camera->hidden->next = aluminos_camera_v1_acquire(camera->hidden->token);
        if (camera->hidden->next.status) return true;
        SDL_Delay(2);
    }
    return true;
}

static SDL_CameraFrameResult acquire(SDL_Camera *camera, SDL_Surface *surface, Uint64 *stamp)
{
    AluminOSCameraFrame f = camera->hidden->next;
    SDL_zero(camera->hidden->next);
    if (!f.status) return SDL_CAMERA_FRAME_SKIP;
    if (f.status != 1) return SDL_CAMERA_FRAME_ERROR;
    surface->pixels = f.bytes <= SDL_MAX_SINT32 ? SDL_malloc(f.bytes) : NULL;
    if (surface->pixels) {
        SDL_memcpy(surface->pixels, f.pixels, f.bytes);
        surface->pitch = surface->format == SDL_PIXELFORMAT_MJPG ? (int)f.bytes : surface->w * 2;
        *stamp = f.stamp_ns;
    }
    aluminos_camera_v1_release(f.lease);
    return surface->pixels ? SDL_CAMERA_FRAME_READY : SDL_CAMERA_FRAME_ERROR;
}

static void release(SDL_Camera *camera, SDL_Surface *surface)
{
    (void)camera;
    SDL_free(surface->pixels);
    surface->pixels = NULL;
}
static void close_camera(SDL_Camera *camera)
{
    if (!camera->hidden) return;
    aluminos_camera_v1_release(camera->hidden->next.lease);
    aluminos_camera_v1_close(camera->hidden->token);
    SDL_free(camera->hidden);
    camera->hidden = NULL;
}
// SDL calls both hooks unconditionally. The handle is a catalog identity;
// the catalog itself belongs to the USB service for the lifetime of the OS.
static void free_device_handle(SDL_Camera *camera)
{
    camera->handle = NULL;
}
static void deinitialize(void)
{
}
static bool init(SDL_CameraDriverImpl *impl)
{
    impl->DetectDevices = detect;
    impl->OpenDevice = open_camera;
    impl->WaitDevice = wait_camera;
    impl->AcquireFrame = acquire;
    impl->ReleaseFrame = release;
    impl->CloseDevice = close_camera;
    impl->FreeDeviceHandle = free_device_handle;
    impl->Deinitialize = deinitialize;
    return true;
}
CameraBootStrap ALUMINOSCAMERA_bootstrap = { "aluminos", "AluminOS camera", init, false };
