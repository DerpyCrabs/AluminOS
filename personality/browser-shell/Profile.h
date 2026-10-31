#pragma once
#include <AK/Types.h>
namespace WebView { class CookieJar; class StorageJar; }
namespace URL { class URL; }
namespace AluminOSShell {
// Borrowed app-owned descriptor and jars outlive every associated view/callback.
// SessionStorage is always per-view and never routed through this descriptor.
struct ViewProfile {
    WebView::CookieJar* cookies;
    WebView::StorageJar* local_storage;
    // Owner-only native observations. The URL reference is call-local; neither
    // callback may pump, call JS or retain GC objects/borrowed URL storage.
    // Finish is delivered even after close while normal cancellation completes.
    void (*request_started)(u64 view,u64 request,URL::URL const&) {nullptr};
    void (*request_finished)(u64 view,u64 request) {nullptr};
};
}
