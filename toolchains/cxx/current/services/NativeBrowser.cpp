// SPDX-License-Identifier: MIT
#include "NativeBrowser.h"
#include <LibCore/StandardPaths.h>
#include <LibCore/System.h>

namespace AluminOS {
NativeBrowser::NativeBrowser(Core::EventLoop& loop, Optional<ByteString> binary_path)
    : WebView::Application(move(binary_path)), m_loop(loop)
{
}
NativeBrowser::~NativeBrowser() = default;
ErrorOr<NonnullOwnPtr<NativeBrowser>> NativeBrowser::create(Main::Arguments const& arguments, Core::EventLoop& loop, Optional<ByteString> binary_path)
{
    // The capability filesystem may start without a temporary directory. Make
    // its private root before upstream creates per-user runtime/profile paths.
    auto temporary = Core::StandardPaths::tempfile_directory();
    auto status = Core::System::stat(temporary);
    if (status.is_error()) {
        if (status.error().code() != ENOENT) return status.release_error();
        TRY(Core::System::mkdir(temporary, 0700));
    } else if (!S_ISDIR(status.value().st_mode)) {
        return Error::from_errno(ENOTDIR);
    }
    auto app = adopt_own(*new NativeBrowser(loop, move(binary_path)));
    TRY(app->initialize(arguments));
    return app;
}
WebView::SiteIsolationMode NativeBrowser::default_site_isolation_mode() const
{
    // The current native runtime has one Web VM. Separate components do not
    // constitute OS process isolation; do not advertise that security boundary.
    return WebView::SiteIsolationMode::Disabled;
}
void NativeBrowser::create_platform_options(WebView::BrowserOptions& browser,
    WebView::RequestServerOptions& requests, WebView::WebContentOptions& web)
{
    browser.disable_sandbox = WebView::DisableSandbox::Yes;
    browser.disable_sql_database = WebView::DisableSQLDatabase::Yes;
    requests.http_disk_cache_mode = WebView::HTTPDiskCacheMode::Disabled;
    requests.maximum_site_request_servers = 0;
    web.site_isolation_mode = WebView::SiteIsolationMode::Disabled;
}
NativeBrowserView::NativeBrowserView(Web::DevicePixelSize size)
    : m_size(size)
{
    VERIFY(!size.is_empty());
    initialize_tab(Web::HTML::VisibilityState::Visible);
    handle_resize();
}
void NativeBrowserView::resize(Web::DevicePixelSize size)
{
    VERIFY(!size.is_empty());
    if (m_size == size) return;
    m_size = size;
    handle_resize();
}
}
