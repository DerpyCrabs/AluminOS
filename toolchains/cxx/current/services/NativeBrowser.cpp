// SPDX-License-Identifier: MIT
#include "NativeBrowser.h"
#include <limits.h>
#include <AK/Utf8View.h>
#include <LibCore/StandardPaths.h>
#include <LibCore/System.h>
#include <LibWebView/CanonicalTraversable.h>
#include <LibWebView/SessionHistory.h>
#include <LibWebView/WebContentClient.h>
#include <LibWebView/CanonicalBrowsingContext.h>
#include <LibWebView/CanonicalBrowsingContextGroup.h>

extern "C" void aluminos_trace_page_view(u64 page, u64 view) __attribute__((weak));

namespace AluminOS {
NativeBrowser::NativeBrowser(Core::EventLoop& loop, Optional<ByteString> binary_path)
    : WebView::Application(move(binary_path)), m_loop(loop)
{
}
NativeBrowser::~NativeBrowser()
{
    if (m_shared_client && m_shared_client->is_open()) {
        m_shared_client->set_native_application_owner(false);
        m_shared_client->close_server_if_unused();
    }
}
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
ErrorOr<NonnullRefPtr<WebView::WebContentPage>> NativeBrowser::open_page_for_new_tab(WebView::IsPrivate privacy)
{
    if (!m_shared_client || !m_shared_client->is_open()) {
        auto page = TRY(WebView::Application::open_page_for_new_tab(privacy));
        m_shared_client = page->client();
        m_shared_client->set_native_application_owner(true);
        return page;
    }
    // A native component is not a process boundary. Never merge private and
    // ordinary sessions into a client with one RequestServer connection.
    if (m_shared_client->is_private() != privacy) return Error::from_errno(ENOTSUP);
    auto root = allocate_ui_process_cross_process_id();
    auto document = allocate_ui_process_cross_process_id();
    auto history = Web::HTML::create_initial_session_history_entry_descriptor(allocate_ui_process_cross_process_id(), {}, {});
    history.document_state.origin = URL::Origin::create_opaque();
    auto& traversable = WebView::CanonicalTraversable::create_a_new_top_level_traversable(root, {}, history, document);
    auto id = allocate_page_id();
    auto& page = m_shared_client->open_page_for_new_top_level_traversable(id, traversable);
    m_shared_client->async_create_native_top_level_page(id, root, move(history), document, Web::HTML::VisibilityState::Hidden);
    page.async_set_browsing_context_group(traversable.active_browsing_context().group()->id());
    return page;
}
ErrorOr<WebView::Application::ChildFrameWebContentProcess> NativeBrowser::launch_child_frame_web_content_process(
    WebView::IsPrivate privacy, Vector<Web::HTML::RemoteNavigableDescriptor> remote_navigables,
    Web::HTML::CrossProcessId root, Web::HTML::SessionHistoryEntryDescriptor history,
    Web::HTML::VisibilityState visibility)
{
    if (!m_shared_client || !m_shared_client->is_open()) {
        auto process = TRY(Application::launch_child_frame_web_content_process(privacy,
            move(remote_navigables), root, move(history), visibility));
        m_shared_client = process.client;
        m_shared_client->set_native_application_owner(true);
        return process;
    }
    if (m_shared_client->is_private() != privacy)
        return Error::from_errno(ENOTSUP);
    auto page_id = allocate_page_id();
    m_shared_client->async_create_embedded_page(page_id, move(remote_navigables), root, move(history), visibility);
    return ChildFrameWebContentProcess { *m_shared_client, page_id };
}
WebView::TabProcesses NativeBrowser::tab_processes() const
{
    // The current native runtime has one Web VM. Separate components do not
    // constitute OS process isolation; do not advertise that security boundary.
    return WebView::TabProcesses::PerTabWithoutSiteIsolation;
}
void NativeBrowser::create_platform_options(WebView::BrowserOptions& browser,
    WebView::RequestServerOptions& requests, WebView::WebContentOptions&)
{
    browser.disable_sandbox = WebView::DisableSandbox::Yes;
    browser.disable_sql_database = WebView::DisableSQLDatabase::Yes;
    requests.http_disk_cache_mode = WebView::HTTPDiskCacheMode::Disabled;
    requests.maximum_site_request_servers = 0;
}
NativeBrowserView::NativeBrowserView(u64 native_id, Web::DevicePixelSize size, bool displayed)
    : m_native_id(native_id), m_displayed(displayed), m_size(size)
{
    VERIFY(native_id && !size.is_empty());
    initialize_tab(displayed ? Web::HTML::VisibilityState::Visible : Web::HTML::VisibilityState::Hidden);

    handle_resize();
}
void NativeBrowserView::did_change_display_page()
{
    auto id = page().id().value();
    if (m_display_page_id == id)
        return;
    if (aluminos_trace_page_view) {
        if (m_display_page_id.has_value())
            aluminos_trace_page_view(*m_display_page_id, 0);
        aluminos_trace_page_view(id, m_native_id);
    }
    if (m_display_page_id.has_value() && on_page_replaced)
        on_page_replaced(*m_display_page_id, id);
    m_display_page_id = id;
    if (m_frame_capture)
        page().async_set_native_viewport(m_size, device_pixel_ratio(), is_fullscreen(), m_frame_capture);
}

AluminOSShell::ViewMetadata NativeBrowserView::metadata() const
{
    auto const& history = traversable().session_history();
    auto index = traversable().effective_current_session_history_step_index();
    return { title().to_utf8(), displayed_url().serialize(), index > 0,
        index + 1 < history.used_step_count(), traversable().active_document().id(), !is_loading() };
}
void NativeBrowserView::insert_clipboard_item(Web::Clipboard::SystemClipboardItem item)
{
    if (!on_clipboard_write) return;
    for (auto const& representation : item.system_clipboard_representations) {
        if (representation.name != "text/plain"sv) continue;
        auto* text = representation.data.get_pointer<ByteString>();
        if (text && Utf8View(text->view()).validate(AllowLonelySurrogates::No))
            on_clipboard_write(*text);
        return;
    }
}

void NativeBrowserView::read_clipboard_item(Function<void(Web::Clipboard::SystemClipboardItem)> receive) const
{
    if (!on_clipboard_read) {
        receive({});
        return;
    }
    auto request = ++m_next_clipboard_read;
    VERIFY(request);
    m_clipboard_reads.set(request, move(receive));
    on_clipboard_read(request);
}

void NativeBrowserView::finish_clipboard_read(u64 request, Optional<ByteString> text)
{
    auto receive = m_clipboard_reads.take(request);
    if (!receive.has_value()) return;
    Web::Clipboard::SystemClipboardItem item;
    if (text.has_value())
        item.system_clipboard_representations.append({ "text/plain"_string, text.release_value() });
    (*receive)(move(item));
}

void NativeBrowserView::resize(Web::DevicePixelSize size)
{
    VERIFY(!size.is_empty());
    if (m_size == size) return;
    m_size = size;
    m_frame_capture = nullptr;
    page().async_set_native_viewport(size, device_pixel_ratio(), is_fullscreen(), {});
    handle_resize();
}
ErrorOr<void> NativeBrowserView::configure_frame(NonnullRefPtr<NativeFrameCapture> capture, Optional<Web::ViewportIsFullscreen> fullscreen)
{
    if (!m_displayed) return Error::from_errno(EACCES);
    if (capture->view != m_native_id) return Error::from_errno(EINVAL);
    if (capture->width > INT_MAX || capture->height > INT_MAX) return Error::from_errno(EINVAL);
    m_frame_capture = capture;
    m_size = { capture->width, capture->height };
    if (fullscreen.has_value()) set_is_fullscreen(fullscreen.value());
    page().async_set_native_viewport(m_size, device_pixel_ratio(), is_fullscreen(), move(capture));
    handle_resize();
    return {};
}
void NativeBrowserView::retire(NonnullRefPtr<NativeRetirement> retirement)
{
    VERIFY(retirement->view() == m_native_id && !m_retirement_requested);
    m_retirement_requested = true;
    if (!page().is_open()) { retirement->complete(EPIPE); return; }
    page().async_discard_native_page(move(retirement));
}
NativeBrowserView::~NativeBrowserView()
{
    if (aluminos_trace_page_view) aluminos_trace_page_view(page().id().value(), 0);
    // ViewImplementation retires UI bookkeeping. This embedding shares one
    // WebContent across tabs, so process exit cannot retire the removed page.
    // Discard its renderer state explicitly while the IPC endpoint is live.
    if (!m_retirement_requested && page().is_open()) page().async_discard_embedded_page();
}
ErrorOr<void> NativeBrowserView::configure_display(ScreenRects screens, Optional<u64> display, double frames_per_second)
{
    if (screens.rects.is_empty() || screens.rects.size() != screens.available_rects.size()
        || screens.main_screen_index >= screens.rects.size()
        || !__builtin_isfinite(frames_per_second) || frames_per_second <= 0)
        return Error::from_errno(EINVAL);
    for (size_t i = 0; i < screens.rects.size(); ++i) {
        if (screens.rects[i].is_empty() || !screens.rects[i].contains(screens.available_rects[i]))
            return Error::from_errno(EINVAL);
    }
    m_screens = move(screens);
    update_screen_rects();
    set_display_metadata(display, frames_per_second, false);
    return {};
}
}
