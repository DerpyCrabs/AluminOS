#include "common.h"

/* Exercise an actual window through the compositor, pointer and keyboard. */
static const WCHAR name[] = L"GDI input";
static unsigned stage, shows, sizes;
static HWND input_child;
static int CALLBACK family(const LOGFONTA *lf, const TEXTMETRICA *tm, DWORD type, LPARAM param)
{
    if (!lf->lfFaceName[0] || tm->tmHeight <= 0 || !(type & TRUETYPE_FONTTYPE))
        fail("font metadata", type);
    ++*(int *)param;
    return 0;
}

static void paint(HWND window, COLORREF color)
{
    RECT bounds;
    HDC dc = GetDC(window);
    HBRUSH brush = CreateSolidBrush(color);
    if (!dc || WindowFromDC(dc) != window || !brush || !GetClientRect(window, &bounds) || !FillRect(dc, &bounds, brush) ||
        !ReleaseDC(window, dc))
        fail("GDI draw", GetLastError());
    DeleteObject(brush);
    dc = GetDC(window);
    LOGFONTA filter = {0};
    filter.lfCharSet = DEFAULT_CHARSET;
    int seen = 0;
    EnumFontFamiliesExA(dc, &filter, family, (LPARAM)&seen, 0);
    if (seen != 1) fail("font callback", seen);
    HFONT font = CreateFontW(-19, 0, 0, 0, 400, FALSE, FALSE, FALSE, DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, DEFAULT_QUALITY, DEFAULT_PITCH, L"Arial");
    HGDIOBJ prev = SelectObject(dc, font);
    SIZE size;
    RECT clip = {12, 12, 170, 45};
    if (!dc || !font || !prev || !GetTextExtentPoint32W(dc, L"Window", 6, &size) ||
        size.cx <= 0 || size.cy < 19 || !SetBkMode(dc, TRANSPARENT) ||
        SetTextColor(dc, RGB(255, 255, 255)) == CLR_INVALID ||
        !ExtTextOutW(dc, 12, 12, ETO_CLIPPED, &clip, L"Window", 6, NULL))
        fail("text output", GetLastError());
    unsigned ink = 0;
    for (int y = 12; y < 45 && !ink; ++y)
        for (int x = 12; x < 42; ++x) {
            COLORREF c = GetPixel(dc, x, y);
            if (c != CLR_INVALID && c != color) ++ink;
        }
    if (!ink) fail("text pixels", 0);
    SelectObject(dc, prev);
    DeleteObject(font);
    ReleaseDC(window, dc);
}

static LRESULT CALLBACK receive(HWND window, UINT msg, WPARAM key, LPARAM info)
{
    if (msg == WM_SHOWWINDOW && key) ++shows;
    if (msg == WM_SIZE) ++sizes;
    if (msg == WM_APP + 1) return key + info;
    if (msg == WM_LBUTTONDOWN && stage == 0) {
        POINT p = { LOWORD(info), HIWORD(info) }, cursor;
        if (!ClientToScreen(window, &p) || !GetCursorPos(&cursor) ||
            p.x != cursor.x || p.y != cursor.y || !LOWORD(info) || !HIWORD(info))
            fail("pointer coordinates", 0);
        HWND root = GetAncestor(window, GA_ROOT);
        if (window != input_child || !IsChild(root, window) || WindowFromPoint(cursor) != window)
            fail("pointer target", 1);
        SetFocus(window);
        SetCapture(root);
        if (GetFocus() != window || GetCapture() != root || !ReleaseCapture() || GetCapture())
            fail("capture and focus", 1);
        stage = 1;
        paint(root, RGB(28, 166, 100));
        write_str("WIN64 gdi_input click\n");
        return 0;
    }
    if (msg == WM_KEYDOWN && key == VK_TAB && stage == 1) {
        if (window != input_child) fail("key focus", 2);
        stage = 2;
        return 0;
    }
    return DefWindowProcW(window, msg, key, info);
}

static DWORD WINAPI post_batch(void *target)
{
    for (unsigned i = 0; i < 128; ++i) {
        if (!PostMessageW((HWND)target, WM_APP + 2, i, 0))
            return 1;
        if (!(i % 8)) Sleep(1);
    }
    return 0;
}

static void test_blocking_queue(HWND window)
{
    HANDLE writers[3];
    for (unsigned i = 0; i < 3; ++i) {
        writers[i] = CreateThread(NULL, 0, post_batch, window, 0, NULL);
        if (!writers[i]) fail("post thread", GetLastError());
    }
    MSG msg;
    static unsigned counts[128];
    for (unsigned i = 0; i < 3 * 128; ++i) {
        if (GetMessageW(&msg, window, WM_APP + 2, WM_APP + 2) != 1 ||
            msg.wParam >= 128 || ++counts[msg.wParam] > 3)
            fail("blocking queue", i);
    }
    for (unsigned i = 0; i < 3; ++i) {
        if (WaitForSingleObject(writers[i], 1000)) fail("writer exit", i);
        CloseHandle(writers[i]);
    }
    write_str("WIN64 blocking_queue PASS\n");
}

static void test_damage(HWND window, HINSTANCE instance)
{
    PAINTSTRUCT ps;
    RECT rect, damage = { 7, 9, 79, 45 };
    MSG msg;
    if (!shows || !sizes || !GetUpdateRect(window, &rect, FALSE) ||
        !UpdateWindow(window) || GetUpdateRect(window, NULL, FALSE))
        fail("initial paint", shows);
    if (!InvalidateRect(window, &damage, FALSE) ||
        !(HIWORD(GetQueueStatus(QS_PAINT)) & QS_PAINT) ||
        !GetUpdateRect(window, &rect, FALSE) || rect.left != 7 || rect.bottom != 45)
        fail("damage", GetLastError());
    for (unsigned i = 0; i < 2; ++i)
        if (!PeekMessageW(&msg, window, WM_PAINT, WM_PAINT, PM_REMOVE))
            fail("pending paint", i);
    if (!BeginPaint(window, &ps) || WindowFromDC(ps.hdc) != window || ps.rcPaint.right != 79 || ps.rcPaint.top != 9 ||
        ps.fErase || !EndPaint(window, &ps) || GetUpdateRect(window, NULL, FALSE) ||
        PeekMessageW(&msg, window, WM_PAINT, WM_PAINT, PM_NOREMOVE))
        fail("paint validation", GetLastError());
    HWND owned = CreateWindowExW(0, name, L"owned", WS_POPUP,
        20, 20, 120, 80, window, NULL, instance, NULL);
    typedef UINT_PTR (WINAPI *TimerFn)(HWND, UINT_PTR, UINT, TIMERPROC, ULONG);
    TimerFn timer = (TimerFn)GetProcAddress(GetModuleHandleW(L"user32.dll"), "SetCoalescableTimer");
    if (!owned || FindWindowW(name, L"owned") != owned || !timer ||
        !timer(owned, 75, 10, NULL, 0) || !SetTimer(owned, 78, 10, NULL))
        fail("owned timers", GetLastError());
    Sleep(25);
    if (PeekMessageW(&msg, (HWND)-1, WM_TIMER, WM_TIMER, PM_REMOVE) ||
        !PeekMessageW(&msg, owned, WM_TIMER, WM_TIMER, PM_REMOVE) ||
        msg.wParam != 75 || !DestroyWindow(owned))
        fail("coalescable timer", GetLastError());
    Sleep(15);
    if (PeekMessageW(&msg, NULL, WM_TIMER, WM_TIMER, PM_REMOVE))
        fail("stale timer", msg.wParam);
    write_str("WIN64 window_damage PASS\n");
}

static void test_regions(HDC screen)
{
    HDC src = CreateCompatibleDC(screen), dst = CreateCompatibleDC(screen);
    BITMAPINFO info = { .bmiHeader = { .biSize = sizeof(BITMAPINFOHEADER), .biWidth = 4, .biHeight = -4, .biPlanes = 1, .biBitCount = 32, .biCompression = BI_RGB } };
    DWORD *pixels = NULL;
    HBITMAP image = CreateDIBSection(screen, &info, DIB_RGB_COLORS, (void **)&pixels, NULL, 0);
    HBITMAP canvas = CreateCompatibleBitmap(screen, 8, 8);
    HGDIOBJ a = SelectObject(src, image), b = SelectObject(dst, canvas);
    RECT area = { 1, 1, 7, 7 }, bounds;
    HRGN outer = CreateRectRgnIndirect(&area), hole = CreateRectRgn(3, 3, 5, 5);
    HRGN copy = CreateRectRgn(0, 0, 0, 0);
    if (!pixels || !a || !b || GetObjectType(outer) != OBJ_REGION ||
        CombineRgn(outer, outer, hole, RGN_DIFF) != COMPLEXREGION ||
        !PtInRegion(outer, 1, 1) || PtInRegion(outer, 3, 3) || PtInRegion(outer, 7, 4))
        fail("region difference", GetLastError());
    static union { RGNDATA data; BYTE bytes[128]; } buf;
    DWORD size = GetRegionData(outer, 0, NULL);
    if (size != 96 || GetRegionData(outer, size - 1, &buf.data) ||
        GetRegionData(outer, size, &buf.data) != size || buf.data.rdh.nCount != 4)
        fail("region encoding", size);
    HRGN restored = ExtCreateRegion(NULL, size, &buf.data);
    if (!EqualRgn(restored, outer) || !PatBlt(dst, 0, 0, 8, 8, BLACKNESS) ||
        SelectClipRgn(dst, outer) != COMPLEXREGION || !DeleteObject(outer) ||
        GetClipRgn(dst, copy) != 1 || !EqualRgn(copy, restored) ||
        GetClipBox(dst, &bounds) != COMPLEXREGION || !mem_eq(&bounds, &area, sizeof area))
        fail("region copy", GetLastError());
    int level = SaveDC(dst);
    if (!level || !SetViewportOrgEx(dst, 1, 1, NULL) ||
        IntersectClipRect(dst, 0, 0, 2, 2) != SIMPLEREGION ||
        !PatBlt(dst, 0, 0, 8, 8, WHITENESS) || !RestoreDC(dst, level) ||
        GetPixel(dst, 1, 1) != RGB(255,255,255) || GetPixel(dst, 5, 5) != 0)
        fail("saved clip", GetLastError());
    for (unsigned i = 0; i < 16; ++i) pixels[i] = 0x80800000;
    BLENDFUNCTION blend = { AC_SRC_OVER, 0, 255, AC_SRC_ALPHA };
    if (!GdiAlphaBlend(dst, 0, 0, 8, 8, src, 0, 0, 4, 4, blend) ||
        SelectClipRgn(dst, NULL) != SIMPLEREGION ||
        GetPixel(dst, 5, 5) != RGB(128,0,0) || GetPixel(dst, 4, 4) != 0 ||
        GetPixel(dst, 0, 0) != 0)
        fail("clipped alpha", GetLastError());
    SelectObject(src, a);
    SelectObject(dst, b);
    DeleteObject(image);
    DeleteObject(canvas);
    DeleteObject(copy);
    DeleteObject(hole);
    DeleteObject(restored);
    DeleteDC(src);
    DeleteDC(dst);
    write_str("WIN64 region_blend PASS\n");
}

void mainCRTStartup(void)
{
    HWND desktop = GetDesktopWindow();
    HDC screen = GetDC(NULL);
    test_regions(screen);
    HDC direct = GetWindowDC(desktop);
    HDC memory = CreateCompatibleDC(screen);
    RECT bounds;
    if (!IsWindow(desktop) || !GetWindowRect(desktop, &bounds) || bounds.right <= 0 ||
        !screen || !direct || !memory || WindowFromDC(screen) != desktop ||
        WindowFromDC(direct) != desktop || WindowFromDC(memory) ||
        !ReleaseDC(NULL, screen) || WindowFromDC(screen) ||
        !ReleaseDC(desktop, direct) || !DeleteDC(memory))
        fail("desktop context", GetLastError());
    write_str("WIN64 window_from_dc PASS\n");
    WNDCLASSW cls = {0};
    cls.hInstance = GetModuleHandleW(NULL);
    cls.lpszClassName = name;
    cls.lpfnWndProc = receive;
    if (!RegisterClassW(&cls)) fail("register window", GetLastError());
    HWND window = CreateWindowExW(0, name, name, WS_OVERLAPPEDWINDOW,
        100, 100, 360, 240, NULL, NULL, cls.hInstance, NULL);
    if (!window) fail("create window", GetLastError());
    UINT id = RegisterWindowMessageA("win64-message");
    if (id < 0xc000 || id != RegisterWindowMessageW(L"win64-message") ||
        SendMessageA(window, WM_APP + 1, 1, 2) != 3 ||
        SendMessageW(window, WM_APP + 1, 2, 3) != 5)
        fail("message aliases", GetLastError());
    MSG posted;
    if (PostThreadMessageW(0, id, 0, 0) || GetLastError() != ERROR_INVALID_THREAD_ID ||
        !PostThreadMessageA(GetCurrentThreadId(), id, 12, 34) ||
        !PeekMessageW(&posted, (HWND)-1, id, id, PM_REMOVE) ||
        posted.hwnd || posted.wParam != 12 || posted.lParam != 34)
        fail("thread queue", GetLastError());
    test_blocking_queue(window);
    if (IsWindowVisible(window)) fail("initial visibility", 1);
    paint(window, RGB(218, 91, 48));
    if (ShowWindow(window, SW_SHOW) || !IsWindowVisible(window) ||
        !(GetWindowLongW(window, GWL_STYLE) & WS_VISIBLE))
        fail("show hidden window", GetLastError());
    if (!SetWindowPos(window, NULL, 0, 0, 0, 0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_HIDEWINDOW) || IsWindowVisible(window))
        fail("hide using SetWindowPos", GetLastError());
    if (ShowWindow(window, SW_SHOW) || !ShowWindow(window, SW_SHOW))
        fail("previous visibility", GetLastError());
    test_damage(window, cls.hInstance);
    HWND popup = CreateWindowExW(0, name, name, WS_POPUP,
        0, 0, GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN),
        NULL, NULL, cls.hInstance, NULL);
    if (!popup || IsWindowVisible(popup)) fail("hidden popup", GetLastError());
    paint(popup, RGB(0, 0, 0));
    HWND panel = CreateWindowExW(0, name, name, WS_CHILD | WS_VISIBLE,
        4, 3, 300, 180, window, NULL, cls.hInstance, NULL);
    input_child = CreateWindowExW(0, name, name, WS_CHILD | WS_VISIBLE,
        4, 3, 280, 160, panel, NULL, cls.hInstance, NULL);
    if (!input_child || !panel || GetAncestor(input_child, GA_PARENT) != panel ||
        GetAncestor(input_child, GA_ROOT) != window || IsChild(window, popup))
        fail("child hierarchy", 1);
    write_str("WIN64 gdi_input ready\n");
    ULONGLONG deadline = GetTickCount64() + 60000;
    while (stage != 2 && GetTickCount64() < deadline) {
        MSG msg;
        if (PeekMessageW(&msg, NULL, 0, 0, PM_REMOVE)) {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        } else Sleep(5);
    }
    if (stage != 2) fail("input timeout", stage);
    DestroyWindow(input_child);
    DestroyWindow(panel);
    DestroyWindow(popup);
    DestroyWindow(window);
    write_str("WIN64 gdi_input PASS\n");
    ExitProcess(0);
}
