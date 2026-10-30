#pragma once
#include <LibWebView/Forward.h>
namespace WebView { class StorageJar; }
namespace AluminOSDerp {
// Image-lifetime UI-app profile only. The generic ShellView hook shares cookies
// and LocalStorage; SessionStorage remains owned by each individual view.
WebView::CookieJar& app_cookies();
WebView::StorageJar& app_local_storage();
}
