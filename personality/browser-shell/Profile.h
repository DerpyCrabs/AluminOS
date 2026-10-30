#pragma once
namespace WebView { class CookieJar; class StorageJar; }
namespace AluminOSShell {
// Borrowed app-owned descriptor and jars outlive every associated view/callback.
// SessionStorage is always per-view and never routed through this descriptor.
struct ViewProfile { WebView::CookieJar* cookies; WebView::StorageJar* local_storage; };
}
