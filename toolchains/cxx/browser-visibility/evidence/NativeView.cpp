#include <AluminOSBrowser/NativeView.h>
#include <aluminos/browser-v1.h>
#include <LibGfx/Bitmap.h>
#include <LibURL/URL.h>
#include <LibWeb/HTML/EventLoop/EventLoop.h>
#include <LibWeb/HTML/TraversableNavigable.h>
#include <errno.h>

namespace AluminOSBrowser {
GC_DEFINE_ALLOCATOR(NativeView);
NativeView::NativeView(u64 id, Gfx::Palette palette, Web::DevicePixelRect screen)
    : m_id(id), m_palette(move(palette)), m_screen(screen)
    , m_cookies(WebView::CookieJar::create()), m_storage(WebView::StorageJar::create())
{
    aluminos_browser_v1_assert_owner_thread();
}
Web::WebIDL::ExceptionOr<void> NativeView::initialize_page(JS::VM& vm)
{
    VERIFY(!m_page);
    m_page = Web::Page::create(vm, *this);
    TRY(Web::HTML::TraversableNavigable::create_a_fresh_top_level_traversable(*m_page, URL::about_blank()));
    m_page->top_level_traversable()->set_system_visibility_state(Web::HTML::VisibilityState::Visible);
    resize(m_screen.size());
    return {};
}
void NativeView::visit_edges(JS::Cell::Visitor& visitor)
{
    Base::visit_edges(visitor);
    visitor.visit(m_page);
}
void NativeView::resize(Web::DevicePixelSize size)
{
    aluminos_browser_v1_assert_owner_thread();
    m_screen.set_size(size);
    page().set_window_size(size);
    page().top_level_traversable()->set_viewport_size(page().device_to_css_size(size));
    Web::HTML::main_thread_event_loop().queue_task_to_update_the_rendering();
}
void NativeView::close()
{
    aluminos_browser_v1_assert_owner_thread();
    if (!m_open) return;
    m_open = false;
    if (m_page && m_page->top_level_traversable_is_initialized())
        m_page->top_level_traversable()->destroy_top_level_traversable();
    m_inputs.clear();
    m_front = nullptr;
    m_back = nullptr;
    on_error = nullptr; on_input_finished = nullptr; on_title = nullptr; on_url = nullptr;
}
void NativeView::report_finished_handling_input_event(u64 page_id, Web::EventResult result)
{
    VERIFY(page_id == m_id);
    if (on_input_finished) on_input_finished(result);
}
void NativeView::request_file(Web::FileRequest request)
{
    // File browsing is unavailable until an owned resource adapter is wired.
    // No descriptor is transferred through a service or UI interface.
    request.on_file_request_finish(Error::from_errno(ENOSYS));
}
void NativeView::page_did_allocate_backing_stores(i32 front_id, Gfx::ShareableBitmap front, i32 back_id, Gfx::ShareableBitmap back)
{
    m_front_id = front_id; m_back_id = back_id;
    m_front = front.bitmap(); m_back = back.bitmap();
}
void NativeView::page_did_paint(Gfx::IntRect const&, i32 bitmap_id)
{
    aluminos_browser_v1_assert_owner_thread();
    auto bitmap = bitmap_id == m_front_id ? m_front : bitmap_id == m_back_id ? m_back : nullptr;
    if (m_open && bitmap) {
        auto copied = bitmap->clone();
        if (copied.is_error()) {
            if (on_error) on_error(copied.error());
        } else {
            auto* owner = new NonnullRefPtr<Gfx::Bitmap>(copied.release_value());
            auto& frame = **owner;
            VERIFY(frame.format() == Gfx::BitmapFormat::BGRA8888);
            VERIFY(frame.alpha_type() == Gfx::AlphaType::Premultiplied);
            aluminos_browser_v1_present({ m_id, frame.scanline_u8(0), static_cast<uint32_t>(frame.width()),
                static_cast<uint32_t>(frame.height()), frame.pitch(), ALUMINOS_BROWSER_BGRA8888,
                ALUMINOS_BROWSER_PREMULTIPLIED, owner,
                [](void* p) { delete static_cast<NonnullRefPtr<Gfx::Bitmap>*>(p); } });
        }
    }
    // Snapshot isolates UI ownership from future rasterization of either store.
    page().top_level_traversable()->ready_to_paint();
}
void NativeView::page_did_request_alert(String const&)
{
    if (on_error) on_error(Error::from_string_literal("Native alert UI unavailable"));
    page().alert_closed();
}
void NativeView::page_did_request_confirm(String const&)
{
    if (on_error) on_error(Error::from_string_literal("Native confirm UI unavailable"));
    page().confirm_closed(false);
}
void NativeView::page_did_request_prompt(String const&, String const&)
{
    if (on_error) on_error(Error::from_string_literal("Native prompt UI unavailable"));
    page().prompt_closed({});
}
}
