// SPDX-License-Identifier: MIT
#pragma once
#include <LibWebView/Application.h>
#include <LibWebView/ViewImplementation.h>

namespace AluminOS {
// The UI owner runs independently from the compositor/network owner. Install
// browser_service_factory before creating this application and keep it installed
// until the application and its views have been destroyed.
class NativeBrowser final : public WebView::Application {
public:
    static ErrorOr<NonnullOwnPtr<NativeBrowser>> create(Main::Arguments const&, Core::EventLoop&, Optional<ByteString> binary_path = {});
    ~NativeBrowser() override;
private:
    NativeBrowser(Core::EventLoop&, Optional<ByteString> binary_path);
    Core::EventLoop& create_platform_event_loop() override { return m_loop; }
    bool should_coordinate_browser_process() const override { return false; }
    bool should_use_os_geolocation() const override { return false; }
    bool supports_spare_web_content_process() const override { return false; }
    WebView::SiteIsolationMode default_site_isolation_mode() const override;
    void create_platform_options(WebView::BrowserOptions&, WebView::RequestServerOptions&, WebView::WebContentOptions&) override;
    Core::EventLoop& m_loop;
};

class NativeBrowserView final : public WebView::ViewImplementation {
public:
    explicit NativeBrowserView(Web::DevicePixelSize);
    void resize(Web::DevicePixelSize);
    Web::DevicePixelSize viewport_size() const override { return m_size; }
    Gfx::IntPoint to_content_position(Gfx::IntPoint point) const override { return point; }
    Gfx::IntPoint to_widget_position(Gfx::IntPoint point) const override { return point; }
private:
    Web::DevicePixelSize m_size;
};
}
