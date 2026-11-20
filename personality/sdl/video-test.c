/* SPDX-License-Identifier: MIT */
#include <SDL3/SDL.h>
#include <SDL3/SDL_vulkan.h>
#include <vulkan/vulkan.h>
#include "window-v1.h"
#include <assert.h>
#include <string.h>
#include <stdio.h>

static uint64_t live, next_token=40;
static unsigned destroyed;
static AluminosWindowGeometry geometry;
static AluminosWindowEvent events[16];
static unsigned read_event, write_event;
static int relative, visible;
int aluminos_window_v1_output(uint32_t index, AluminosWindowOutput *out) {
    if (index > 1) return 0;
    *out = index ? (AluminosWindowOutput){1920,0,1280,720,120000} : (AluminosWindowOutput){0,0,1920,1080,60000};
    return 1;
}
uint64_t aluminos_window_v1_create(const char *title, AluminosWindowGeometry *g) {
    assert(title && !live && g->width==640 && g->height==480);
    geometry=*g; geometry.x=100; geometry.y=120; *g=geometry; live=++next_token; return live;
}
int aluminos_window_v1_geometry(uint64_t token, AluminosWindowGeometry *g) {
    assert(token==live); geometry=*g; return 1;
}
int aluminos_window_v1_fullscreen(uint64_t token, uint32_t output, int enabled, AluminosWindowGeometry *g) {
    assert(token==live); AluminosWindowOutput o; assert(aluminos_window_v1_output(output,&o));
    geometry=enabled ? (AluminosWindowGeometry){o.x,o.y,o.width,o.height} : (AluminosWindowGeometry){100,120,640,480};
    *g=geometry; return 1;
}
int aluminos_window_v1_visible(uint64_t token, int value) { assert(token==live); visible=value; return 1; }
int aluminos_window_v1_title(uint64_t token, const char *title) { assert(token==live && title); return 1; }
int aluminos_window_v1_relative(uint64_t token, int value) { assert(token==live); relative=value; return 1; }
void aluminos_window_v1_destroy(uint64_t token) { assert(token==live); live=0; destroyed++; }
int aluminos_window_v1_poll(AluminosWindowEvent *event) {
    if (read_event==write_event) return 0;
    *event=events[read_event++]; return 1;
}
static VkResult VKAPI_CALL extensions(const char *layer, uint32_t *count, VkExtensionProperties *out) {
    (void)layer;
    if (out && *count) { strcpy(out[0].extensionName,VK_KHR_SURFACE_EXTENSION_NAME); out[0].specVersion=25; }
    *count=1; return VK_SUCCESS;
}
PFN_vkVoidFunction aluminos_window_v1_vulkan_proc(VkInstance instance, const char *name) {
    (void)instance;
    if (!strcmp(name,"vkEnumerateInstanceExtensionProperties")) return (PFN_vkVoidFunction)extensions;
    return NULL;
}
VkResult aluminos_window_v1_vulkan_surface(uint64_t token, VkInstance instance, const VkAllocationCallbacks *a, VkSurfaceKHR *surface) {
    (void)token; (void)instance; (void)a; (void)surface; return VK_ERROR_INITIALIZATION_FAILED;
}
VkBool32 aluminos_window_v1_vulkan_support(VkInstance instance, VkPhysicalDevice physical, uint32_t family) {
    (void)instance; (void)physical; (void)family; return VK_FALSE;
}
static void queue(uint32_t kind, uint32_t code, uint32_t flags) {
    events[write_event++]=(AluminosWindowEvent){.window=live,.timestamp_ns=SDL_GetTicksNS(),.kind=kind,.code=code,.flags=flags};
}
int main(void) {
    extern void test_camera_lifecycle(void);
    test_camera_lifecycle();
    assert(SDL_SetHint(SDL_HINT_VIDEO_DRIVER,"aluminos"));
    if (!SDL_Init(SDL_INIT_VIDEO)) { fprintf(stderr,"SDL_Init: %s\n",SDL_GetError()); return 1; }
    assert(!strcmp(SDL_GetCurrentVideoDriver(),"aluminos"));
    int count; SDL_DisplayID *displays=SDL_GetDisplays(&count); assert(displays && count==2);
    const SDL_DisplayMode *mode=SDL_GetDesktopDisplayMode(displays[1]);
    assert(mode && mode->w==1280 && mode->h==720 && mode->refresh_rate==120.0f);
    SDL_Rect bounds; assert(SDL_GetDisplayBounds(displays[1],&bounds)); assert(bounds.x==1920);
    SDL_free(displays);
    SDL_Window *window=SDL_CreateWindow("native test",640,480,SDL_WINDOW_VULKAN|SDL_WINDOW_HIDDEN);
    if (!window) { fprintf(stderr,"SDL_CreateWindow: %s\n",SDL_GetError()); return 1; }
    assert(live && SDL_ShowWindow(window) && visible);
    assert(SDL_SetWindowPosition(window,200,180)); assert(geometry.x==200 && geometry.y==180);
    assert(SDL_SetWindowSize(window,800,600)); assert(geometry.width==800 && geometry.height==600);
    queue(ALUMINOS_WINDOW_FOCUS,0,1); queue(ALUMINOS_WINDOW_KEY,SDL_SCANCODE_W,1);
    queue(ALUMINOS_WINDOW_KEY,SDL_SCANCODE_W,0); queue(ALUMINOS_WINDOW_CLOSE,0,0);
    SDL_Event event; unsigned down=0,up=0,close=0;
    while (SDL_PollEvent(&event)) {
        if (event.type==SDL_EVENT_KEY_DOWN) { assert(event.key.scancode==SDL_SCANCODE_W); down++; }
        if (event.type==SDL_EVENT_KEY_UP) { assert(event.key.scancode==SDL_SCANCODE_W); up++; }
        if (event.type==SDL_EVENT_WINDOW_CLOSE_REQUESTED) close++;
    }
    assert(down==1 && up==1 && close==1);
    assert(SDL_StartTextInput(window));
    queue(ALUMINOS_WINDOW_KEY,SDL_SCANCODE_Q,1);
    queue(ALUMINOS_WINDOW_KEY,SDL_SCANCODE_Q,0);
    queue(ALUMINOS_WINDOW_KEY,SDL_SCANCODE_LSHIFT,1);
    queue(ALUMINOS_WINDOW_KEY,SDL_SCANCODE_A,1);
    queue(ALUMINOS_WINDOW_KEY,SDL_SCANCODE_A,0);
    queue(ALUMINOS_WINDOW_KEY,SDL_SCANCODE_LSHIFT,0);
    unsigned text_count=0;
    while (SDL_PollEvent(&event)) {
        if (event.type==SDL_EVENT_TEXT_INPUT) {
            assert(text_count<2);
            assert(!strcmp(event.text.text,text_count++ ? "A" : "q"));
        }
    }
    assert(text_count==2);
    assert(SDL_StopTextInput(window));
    assert(SDL_SetWindowRelativeMouseMode(window,true)); assert(relative);
    assert(SDL_SetWindowRelativeMouseMode(window,false)); assert(!relative);
    assert(SDL_SetWindowFullscreen(window,true)); assert(geometry.width==1920 && geometry.height==1080);
    assert(SDL_SetWindowFullscreen(window,false));
    SDL_DestroyWindow(window); assert(!live && destroyed==1);
    SDL_Quit();
    puts("SDL public API: outputs, geometry, keyboard, relative mouse, fullscreen and destruction verified");
}
