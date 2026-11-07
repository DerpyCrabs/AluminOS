/* SPDX-License-Identifier: MIT */
#include "SDL_internal.h"
#include "../SDL_sysvideo.h"
#include "../../events/SDL_keyboard_c.h"
#include "../../events/SDL_mouse_c.h"
#include "../../events/SDL_windowevents_c.h"
#include "window-v1.h"
#include <limits.h>
#include "SDL_aluminosvideo.h"

static bool NativeVideoInit(SDL_VideoDevice *device)
{
    (void)device;
    for (uint32_t i=0;;i++) {
        AluminosWindowOutput output;
        if (!aluminos_window_v1_output(i, &output)) {
            return i ? true : SDL_SetError("AluminOS has no display outputs");
        }
        if (!output.width || !output.height || output.width > INT_MAX || output.height > INT_MAX) {
            return SDL_SetError("Invalid AluminOS display extent");
        }
        SDL_DisplayMode mode;
        SDL_zero(mode);
        mode.format = SDL_PIXELFORMAT_XRGB8888;
        mode.w = output.width;
        mode.h = output.height;
        mode.refresh_rate = output.refresh_millihz / 1000.0f;
        mode.refresh_rate_numerator = output.refresh_millihz;
        mode.refresh_rate_denominator = 1000;
        if (!SDL_AddBasicVideoDisplay(&mode)) return false;
    }
}

static bool NativeBounds(SDL_VideoDevice *device, SDL_VideoDisplay *display, SDL_Rect *rect)
{
    (void)device;
    AluminosWindowOutput output;
    if (!aluminos_window_v1_output(SDL_GetDisplayIndex(display->id), &output)) return false;
    *rect = (SDL_Rect){output.x, output.y, output.width, output.height};
    return true;
}

static bool NativeModes(SDL_VideoDevice *device, SDL_VideoDisplay *display)
{
    (void)device;
    return SDL_AddFullscreenDisplayMode(display, &display->desktop_mode);
}

static bool NativeMode(SDL_VideoDevice *device, SDL_VideoDisplay *display, SDL_DisplayMode *mode)
{
    (void)device;
    if (mode->w != display->desktop_mode.w || mode->h != display->desktop_mode.h ||
        mode->refresh_rate != display->desktop_mode.refresh_rate) {
        return SDL_SetError("AluminOS display mode is controlled by the display owner");
    }
    return true;
}

static void ApplyGeometry(SDL_Window *window, const AluminosWindowGeometry *geometry)
{
    SDL_SendWindowEvent(window, SDL_EVENT_WINDOW_MOVED, geometry->x, geometry->y);
    SDL_SendWindowEvent(window, SDL_EVENT_WINDOW_RESIZED, geometry->width, geometry->height);
}

static bool NativeCreateWindow(SDL_VideoDevice *device, SDL_Window *window, SDL_PropertiesID properties)
{
    (void)device; (void)properties;
    if (!(window->flags & SDL_WINDOW_VULKAN)) return SDL_SetError("AluminOS SDL windows require Vulkan");
    SDL_WindowData *data = SDL_calloc(1, sizeof(*data));
    if (!data) return false;
    AluminosWindowGeometry geometry = {window->x, window->y, window->w, window->h};
    data->token = aluminos_window_v1_create(window->title ? window->title : "", &geometry);
    if (!data->token) {
        SDL_free(data);
        return SDL_SetError("AluminOS window creation failed");
    }
    window->internal = data;
    window->x = geometry.x; window->y = geometry.y;
    window->w = geometry.width; window->h = geometry.height;
    return true;
}

static void NativeDestroyWindow(SDL_VideoDevice *device, SDL_Window *window)
{
    (void)device;
    if (window->internal) {
        aluminos_window_v1_destroy(window->internal->token);
        SDL_free(window->internal);
        window->internal = NULL;
    }
}

static void NativeTitle(SDL_VideoDevice *device, SDL_Window *window)
{
    (void)device;
    if (!aluminos_window_v1_title(window->internal->token, window->title)) SDL_SetError("AluminOS window title failed");
}

static bool NativePosition(SDL_VideoDevice *device, SDL_Window *window)
{
    (void)device;
    AluminosWindowGeometry geometry = {window->pending.x, window->pending.y, window->w, window->h};
    if (!aluminos_window_v1_geometry(window->internal->token, &geometry)) return SDL_SetError("AluminOS window move failed");
    ApplyGeometry(window, &geometry);
    return true;
}

static void NativeSize(SDL_VideoDevice *device, SDL_Window *window)
{
    (void)device;
    AluminosWindowGeometry geometry = {window->x, window->y, window->pending.w, window->pending.h};
    if (!aluminos_window_v1_geometry(window->internal->token, &geometry)) {
        SDL_SetError("AluminOS window resize failed");
        return;
    }
    ApplyGeometry(window, &geometry);
}

static void NativeShow(SDL_VideoDevice *device, SDL_Window *window)
{
    (void)device;
    if (aluminos_window_v1_visible(window->internal->token, 1)) SDL_SendWindowEvent(window, SDL_EVENT_WINDOW_SHOWN, 0, 0);
}
static void NativeHide(SDL_VideoDevice *device, SDL_Window *window)
{
    (void)device;
    if (aluminos_window_v1_visible(window->internal->token, 0)) SDL_SendWindowEvent(window, SDL_EVENT_WINDOW_HIDDEN, 0, 0);
}

static SDL_FullscreenResult NativeFullscreen(SDL_VideoDevice *device, SDL_Window *window, SDL_VideoDisplay *display, SDL_FullscreenOp op)
{
    (void)device;
    AluminosWindowGeometry geometry;
    if (!aluminos_window_v1_fullscreen(window->internal->token, SDL_GetDisplayIndex(display->id),
                                      op == SDL_FULLSCREEN_OP_ENTER, &geometry)) return SDL_FULLSCREEN_FAILED;
    ApplyGeometry(window, &geometry);
    return SDL_FULLSCREEN_SUCCEEDED;
}

static bool NativeRelative(bool enabled)
{
    SDL_Window *window = SDL_GetKeyboardFocus();
    if (!window || !window->internal) return !enabled;
    return aluminos_window_v1_relative(window->internal->token, enabled) != 0;
}

static void NativePump(SDL_VideoDevice *device)
{
    AluminosWindowEvent event;
    int result;
    /* Bounded dispatch so a continuously active input source cannot starve a
     * frame. The owner retains undispatched events for the next pump. */
    for (unsigned count=0;count<256;count++) {
        result = aluminos_window_v1_poll(&event);
        if (result <= 0) {
            if (result < 0) SDL_SetError("AluminOS input owner failed");
            return;
        }
        SDL_Window *window;
        for (window=device->windows;window;window=window->next) {
            if (window->internal && window->internal->token == event.window) break;
        }
        if (!window) continue; /* retired window event */
        switch (event.kind) {
        case ALUMINOS_WINDOW_KEY:
            if (SDL_GetKeyboardFocus() == window && event.code < SDL_SCANCODE_COUNT) {
                SDL_SendKeyboardKey(event.timestamp_ns, 0, event.code, (SDL_Scancode)event.code, event.flags != 0);
                /* This input device supplies physical US keys. SDL's keymap
                 * applies Shift/Caps Lock; text is separate from key events. */
                SDL_Keymod modifiers = SDL_GetModState();
                if (event.flags && SDL_TextInputActive(window) &&
                    !(modifiers & (SDL_KMOD_CTRL | SDL_KMOD_ALT | SDL_KMOD_GUI))) {
                    SDL_Keycode key = SDL_GetKeyFromScancode((SDL_Scancode)event.code, modifiers, false);
                    if (key >= 0x20 && key != 0x7f && key <= 0x10ffff) {
                        char text[5];
                        *SDL_UCS4ToUTF8(key, text) = '\0';
                        SDL_SendKeyboardText(text);
                    }
                }
            }
            break;
        case ALUMINOS_WINDOW_MOTION:
            SDL_SendMouseMotion(event.timestamp_ns, window, 0, event.flags != 0, event.x, event.y); break;
        case ALUMINOS_WINDOW_BUTTON:
            SDL_SendMouseButton(event.timestamp_ns, window, 0, event.code, event.flags != 0); break;
        case ALUMINOS_WINDOW_WHEEL:
            SDL_SendMouseWheel(event.timestamp_ns, window, 0, event.x, event.y, SDL_MOUSEWHEEL_NORMAL); break;
        case ALUMINOS_WINDOW_FOCUS:
            if (event.flags) SDL_SetKeyboardFocus(window);
            else if (SDL_GetKeyboardFocus() == window) SDL_SetKeyboardFocus(NULL);
            break;
        case ALUMINOS_WINDOW_CLOSE: SDL_SendWindowEvent(window, SDL_EVENT_WINDOW_CLOSE_REQUESTED, 0, 0); break;
        case ALUMINOS_WINDOW_GEOMETRY: ApplyGeometry(window, &event.geometry); break;
        }
    }
}

static void NativeQuit(SDL_VideoDevice *device) { (void)device; SDL_GetMouse()->SetRelativeMouseMode = NULL; }
static void NativeDelete(SDL_VideoDevice *device) { SDL_free(device); }
/* Vulkan callbacks are provided by the native WSI adapter in this directory. */
void AluminosSDL_InstallVulkan(SDL_VideoDevice *);
static SDL_VideoDevice *NativeDevice(void)
{
    SDL_VideoDevice *device = SDL_calloc(1, sizeof(*device));
    if (!device) return NULL;
    device->VideoInit = NativeVideoInit; device->VideoQuit = NativeQuit;
    device->GetDisplayBounds = NativeBounds; device->GetDisplayModes = NativeModes;
    device->SetDisplayMode = NativeMode; device->CreateSDLWindow = NativeCreateWindow;
    device->DestroyWindow = NativeDestroyWindow; device->SetWindowTitle = NativeTitle;
    device->SetWindowPosition = NativePosition; device->SetWindowSize = NativeSize;
    device->ShowWindow = NativeShow; device->HideWindow = NativeHide;
    device->SetWindowFullscreen = NativeFullscreen; device->PumpEvents = NativePump;
    device->free = NativeDelete;
    SDL_GetMouse()->SetRelativeMouseMode = NativeRelative;
    AluminosSDL_InstallVulkan(device);
    return device;
}
VideoBootStrap ALUMINOSVIDEO_bootstrap = {"aluminos", "AluminOS native windows", NativeDevice, NULL};
