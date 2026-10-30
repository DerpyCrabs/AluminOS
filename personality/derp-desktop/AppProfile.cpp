#include "AppProfile.h"
#include <LibWebView/CookieJar.h>
#include <LibWebView/StorageJar.h>
#include <aluminos/browser-v1.h>
namespace AluminOSDerp {
struct Profile {
    NonnullOwnPtr<WebView::CookieJar> cookies { WebView::CookieJar::create() };
    NonnullOwnPtr<WebView::StorageJar> storage { WebView::StorageJar::create() };
};
static Profile& profile()
{
    aluminos_browser_v1_assert_owner_thread();
    // Retain beyond every app view/retired callback; no native browser profile
    // is replaced. This RAM profile survives closing all app windows, not reboot.
    static Profile* instance = new Profile;
    return *instance;
}
WebView::CookieJar& app_cookies() { return *profile().cookies; }
WebView::StorageJar& app_local_storage() { return *profile().storage; }
}
