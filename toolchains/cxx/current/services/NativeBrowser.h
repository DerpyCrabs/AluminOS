// SPDX-License-Identifier: MIT
#pragma once
#include <LibWebView/Application.h>
#include "../../../../personality/browser-shell/ViewMetadata.h"
#include <AluminOSNativeRuntime/NativeFrameCapture.h>
#include <AluminOSNativeRuntime/NativeDocumentBindings.h>
#include <AluminOSNativeRuntime/NativeRetirement.h>
#include <LibWebView/ViewImplementation.h>

namespace AluminOS {
// The UI owner runs independently from the compositor/network owner. Install
// browser_service_factory before creating this application and keep it installed
// until the application and its views have been destroyed.
class NativeBrowser final : public WebView::Application {
public:
    static ErrorOr<NonnullOwnPtr<NativeBrowser>> create(Main::Arguments const&, Core::EventLoop&, Optional<ByteString> binary_path = {});
    ~NativeBrowser() override;
    ErrorOr<NonnullRefPtr<WebView::WebContentPage>> open_page_for_new_tab(WebView::IsPrivate) override;
private:
    NativeBrowser(Core::EventLoop&, Optional<ByteString> binary_path);
    Core::EventLoop& create_platform_event_loop() override { return m_loop; }
    bool should_coordinate_browser_process() const override { return false; }
    bool should_use_os_geolocation() const override { return false; }
    bool supports_spare_web_content_process() const override { return false; }
    WebView::SiteIsolationMode default_site_isolation_mode() const override;
    void create_platform_options(WebView::BrowserOptions&, WebView::RequestServerOptions&, WebView::WebContentOptions&) override;
    Core::EventLoop& m_loop;
    RefPtr<WebView::WebContentClient> m_shared_client;
};

class NativeBrowserView final : public WebView::ViewImplementation {
public:
    AK_ALLOC_WITH_KMALLOC;
    NativeBrowserView(u64 native_id, Web::DevicePixelSize, bool displayed = true);
    bool displayed() const { return m_displayed; }
    ~NativeBrowserView() override;
    void resize(Web::DevicePixelSize);
    void retire(NonnullRefPtr<NativeRetirement>);
    AluminOSShell::ViewMetadata metadata() const;
    // Explicit native URL grant, after load completion. Bound to that document.
    ErrorOr<void> attach_native_bindings(NonnullRefPtr<NativeDocumentBindings>);
    ErrorOr<void> configure_frame(NonnullRefPtr<NativeFrameCapture>, Optional<Web::ViewportIsFullscreen> = {});
    // The desktop supplies the current topology and selected output's rate.
    // Validate the complete update before publishing any part to the renderer.
    ErrorOr<void> configure_display(ScreenRects, Optional<u64> display, double frames_per_second);
    Web::DevicePixelSize viewport_size() const override { return m_size; }
    Gfx::IntPoint to_content_position(Gfx::IntPoint point) const override { return point; }
    Gfx::IntPoint to_widget_position(Gfx::IntPoint point) const override { return point; }
private:
    friend class NativeWebUI;
    Optional<Web::HTML::CrossProcessId> m_web_ui_document;
    Optional<Web::HTML::CrossProcessId> m_native_bindings_document;
    u64 const m_native_id;
    bool const m_displayed;
    bool m_retirement_requested { false };
    Web::DevicePixelSize m_size;
    Optional<ScreenRects> screen_rects() const override { return m_screens; }
    Optional<ScreenRects> m_screens;
};
}
