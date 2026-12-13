#include "common.h"

/* Runtime arguments are a directory containing ANGLE and a renderer name.
   The probe uses the unmodified application DLLs, never links against them. */
typedef void *(WINAPI *PlatformDisplay)(unsigned, void *, const int *);
typedef int (WINAPI *Initialize)(void *, int *, int *);
typedef int (WINAPI *Terminate)(void *);
typedef int (WINAPI *GetError)(void);
typedef const char *(WINAPI *Query)(void *, int);
typedef void (WINAPI *DebugCallback)(unsigned, const char *, int, void *, void *, const char *);
typedef int (WINAPI *DebugControl)(DebugCallback, const LONG_PTR *);

static void WINAPI diagnostic(unsigned error, const char *command, int type,
                              void *thread, void *object, const char *message)
{
    (void)type; (void)thread; (void)object;
    write_str("EGL debug ");
    write_hex(error);
    write_str(" ");
    if (command) write_str(command);
    write_str(" ");
    if (message) write_str(message);
    write_str("\n");
}

static void *load(const char *dir, const char *dll)
{
    char path[512];
    int i = 0;
    while (*dir && i < 460) path[i++] = *dir++;
    path[i++] = '\\';
    while (*dll) path[i++] = *dll++;
    path[i] = 0;
    HMODULE h = LoadLibraryA(path);
    if (!h) fail(dll, GetLastError());
    return h;
}

static const char *next(const char *args, char *out)
{
    int quoted = 0, n = 0;
    while (*args == ' ') ++args;
    while (*args && (*args != ' ' || quoted)) {
        if (*args == '"') quoted = !quoted;
        else if (n < 458) out[n++] = *args;
        ++args;
    }
    out[n] = 0;
    return args;
}

void mainCRTStartup(void)
{
    char dir[460], mode[460];
    next(next(next(GetCommandLineA(), mode), dir), mode);
    if (!dir[0]) fail("ANGLE directory required", 1);
    load(dir, "d3dcompiler_47.dll");
    load(dir, "libGLESv2.dll");
    HMODULE egl = load(dir, "libEGL.dll");
    PlatformDisplay display = (PlatformDisplay)GetProcAddress(egl, "eglGetPlatformDisplayEXT");
    Initialize init = (Initialize)GetProcAddress(egl, "eglInitialize");
    GetError error = (GetError)GetProcAddress(egl, "eglGetError");
    Query query = (Query)GetProcAddress(egl, "eglQueryString");
    Terminate terminate = (Terminate)GetProcAddress(egl, "eglTerminate");
    DebugControl debug = (DebugControl)GetProcAddress(egl, "eglDebugMessageControlKHR");
    if (!display || !init || !error || !query || !terminate) fail("egl exports", 1);
    if (debug) debug(diagnostic, NULL);
    const char *extensions = query(NULL, 0x3055);
    if (!extensions) fail("eglQueryString", error());
    write_str("EGL client ");
    write_str(extensions);
    write_str("\n");
    int attrs[] = {0x3203, 0x3208, 0x3038, 0, 0x3038};
    if (mem_eq(mode, "vulkan", 7)) attrs[1] = 0x3450;
    else if (mem_eq(mode, "swiftshader", 12)) {
        attrs[1] = 0x3450;
        attrs[2] = 0x3209;
        attrs[3] = 0x3487;
        load(dir, "vk_swiftshader.dll");
    } else if (*mode && !mem_eq(mode, "d3d11", 6)) fail("renderer", 1);
    HDC dc = GetDC(NULL);
    if (!dc) fail("desktop DC unavailable", 1);
    write_str(WindowFromDC(dc) == GetDesktopWindow() ? "EGL desktop DC matched\n" : "EGL desktop DC mismatch\n");
    void *d = display(0x3202, dc, attrs);
    if (!d) fail("eglGetPlatformDisplayEXT", error());
    int major, minor;
    if (!init(d, &major, &minor)) fail("eglInitialize", error());
    write_str("EGL vendor ");
    write_str(query(d, 0x3053));
    write_str("\n");
    if (!terminate(d)) fail("eglTerminate", error());
    if (!ReleaseDC(NULL, dc)) fail("ReleaseDC", 1);
    write_str("WIN64 egl_display PASS\n");
    ExitProcess(0);
}
