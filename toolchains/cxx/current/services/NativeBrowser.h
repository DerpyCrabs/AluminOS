// SPDX-License-Identifier: MIT
#pragma once
#include <LibWebCommon/HTML/SessionHistoryEntryIdentity.h>
#include <LibWebView/Application.h>
#include "../../../../personality/browser-shell/ViewMetadata.h"
#include <AluminOSNativeRuntime/NativeFrameCapture.h>
#include <AluminOSNativeRuntime/NativeStorageProfile.h>
#include <AluminOSNativeRuntime/NativeDocumentBindings.h>
#include <AluminOSNativeRuntime/NativeRetirement.h>
#include <LibWebView/ViewImplementation.h>

namespace AluminOS {
void set_default_device_pixel_ratio(double ratio);
double default_device_pixel_ratio();
// The UI owner runs independently from the compositor/network owner. Install
// browser_service_factory before creating this application and keep it installed
// until the application and its views have been destroyed.
class NativeBrowser final : public WebView::Application {
public:
    static ErrorOr<NonnullOwnPtr<NativeBrowser>> create(Main::Arguments const&, Core::EventLoop&, Optional<ByteString> binary_path = {});
    ~NativeBrowser() override;
    ErrorOr<NonnullRefPtr<WebView::WebContentPage>> open_page_for_new_tab(WebView::IsPrivate) override;
    ErrorOr<ChildFrameWebContentProcess> launch_child_frame_web_content_process(WebView::IsPrivate, Vector<Web::HTML::RemoteNavigableDescriptor> remote_navigables, Web::HTML::CrossProcessId root_navigable_id, Web::HTML::SessionHistoryEntryDescriptor initial_history_entry, Web::HTML::VisibilityState system_visibility_state) override;
private:
    NativeBrowser(Core::EventLoop&, Optional<ByteString> binary_path);
    Core::EventLoop& create_platform_event_loop() override { return m_loop; }
    ErrorOr<NonnullOwnPtr<WebView::DownloadStore>> create_standalone_download_store() override;
    ErrorOr<LexicalPath> default_path_for_downloaded_file(ByteString const&) const override;
    bool should_coordinate_browser_process() const override { return false; }
    bool should_use_os_geolocation() const override { return false; }
    bool supports_spare_web_content_process() const override { return false; }
    WebView::TabProcesses tab_processes() const override;
    void create_platform_options(WebView::BrowserOptions&, WebView::RequestServerOptions&, WebView::WebContentOptions&) override;
    Core::EventLoop& m_loop;
    RefPtr<WebView::WebContentClient> m_regular_client;
    WeakPtr<WebView::WebContentClient> m_private_client;
    RefPtr<WebView::WebContentClient> content_client(WebView::IsPrivate) const;
    void remember_client(WebView::WebContentClient&);
};

class NativeBrowserView final : public WebView::ViewImplementation {
public:
    AK_ALLOC_WITH_KMALLOC;
    NativeBrowserView(u64 native_id, Web::DevicePixelSize, bool displayed = true, WebView::IsPrivate = WebView::IsPrivate::No);
    RefPtr<NativeStorageProfile> browser_window_profile;
    RefPtr<NativeStorageProfile> browser_tab_profile;
    Function<void(JsonArray, bool)> open_bookmarks;
    Function<void()> refresh_browser_snapshot;
    Function<void()> on_pane_pressed;
    Function<void(NativeBrowserView&)> bind_tab_dialogs;
    Function<void(NativeBrowserView&, Web::HTML::FileFilter const&, Web::HTML::AllowMultipleFiles)> show_file_picker;
    Function<void(NativeBrowserView&)> dismiss_file_picker;
    Function<bool(u64, u64, String const&)> configure_inspector;
    Function<void()> close_detached_inspector;
    bool page_dialog_shown {};
    bool suppress_page_dialogs {};
    bool swallow_picker_release { false };
    u64 browser_window_id {};
    u64 browser_tab_id {};
    u64 browser_navigation {};
    Function<void(u64, u64, AluminOSShell::ViewMetadata const&)> on_tab_metadata;
    Function<void(AluminOSShell::ViewMetadata const&)> report_to_browser_window;
    bool displayed() const { return m_displayed; }
    ~NativeBrowserView() override;
    Function<void(u64 previous_page, u64 current_page)> on_page_replaced;
    Function<bool(String const&, bool)> on_browser_window_request;
    Function<bool()> on_browser_window_close;
    Function<void(ByteString)> on_clipboard_write;
    using SecretProvider = Function<ErrorOr<String>()>;
    Function<void(SecretProvider, WebView::ViewImplementation::DerpBirdCompletion)> on_secret_copy;
    Function<void(u64)> on_clipboard_read;
    void finish_clipboard_read(u64 request, Optional<ByteString>);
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
    void did_visit_page(URL::URL const&, Optional<String> const&, WebView::HistoryVisitTransition) override;
    void did_change_visited_page_title(URL::URL const&, String const&) override;
    void did_change_display_page() override;
    void will_restore_after_crash() override;
    RefPtr<NativeDocumentBindings> m_trusted_bindings;
    Optional<Web::HTML::SessionHistoryEntryIdentity> m_trusted_history_entry;
    Optional<Web::PageId> m_pending_binding_restore;
    bool m_has_binding_restore_listener { false };
    Optional<u64> m_display_page_id;
    RefPtr<NativeFrameCapture> m_frame_capture;
    void insert_clipboard_item(Web::Clipboard::SystemClipboardItem) override;
    void read_clipboard_item(Function<void(Web::Clipboard::SystemClipboardItem)>) const override;
    mutable u64 m_next_clipboard_read { 0 };
    mutable HashMap<u64, Function<void(Web::Clipboard::SystemClipboardItem)>> m_clipboard_reads;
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
