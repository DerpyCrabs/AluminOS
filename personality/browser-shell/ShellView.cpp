#include "Trace.h"
// UI-only embedding, forked from derivative14 NativeView. Browser sources stay unchanged.
#include "ShellView.h"
#include "Interaction.h"
#include "Embedding.h"
#include "NativeBridge.h"
#ifdef ALUMINOS_NATIVE_SURFACES
#include <aluminos/surface-v1.h>
#endif
#include <aluminos/browser-v1.h>
#include <LibGfx/Bitmap.h>
#include <LibGC/Function.h>
#include <LibWeb/HTML/BrowsingContext.h>
#include <LibURL/URL.h>
#include <LibWeb/DOM/Document.h>
#include <LibJS/Runtime/Realm.h>
#include <LibWeb/HTML/EventLoop/EventLoop.h>
#include <LibWeb/HTML/TraversableNavigable.h>
#include <LibWeb/HTML/Focus.h>
#include <LibWeb/HTML/Scripting/Environments.h>
#include <LibWeb/Fetch/Infrastructure/FetchRecord.h>
namespace AluminOSShell {
// LibWeb's rendering opportunity is global to the owner event loop.
// Keep one clock, including when multiple native windows are open.
class RenderPulse {
public:
    void add(u64 id)
    {
        VERIFY(!m_views.contains_slow(id));
        m_views.append(id);
        if (m_timer) return;
        m_timer = Core::Timer::create_repeating(16, [this] {
            // Input callbacks may close windows or create a new one.
            auto views = m_views;
            for (auto id : views) {
                if (m_views.contains_slow(id)) poll_input_key(id);
            }
            if (!m_views.is_empty()) {
                refresh_desktop();
                Web::HTML::main_thread_event_loop().queue_task_to_update_the_rendering();
            }
        });
        m_timer->start();
    }
    void remove(u64 id)
    {
        m_views.remove_first_matching([id](auto view) { return view == id; });
        if (m_views.is_empty() && m_timer) {
            m_timer->stop();
            m_timer = nullptr;
        }
    }
private:
    Vector<u64> m_views;
    RefPtr<Core::Timer> m_timer;
};
static RenderPulse s_render_pulse;

GC_DEFINE_ALLOCATOR(ShellView);
ShellView::ShellView(u64 id, Gfx::Palette palette, Web::DevicePixelRect screen, InstallBindings install, ViewProfile const* profile, bool displayed)
    : m_displayed(displayed), m_profile(profile), m_id(id), m_palette(move(palette)), m_screen(screen)
    , m_cookies(WebView::CookieJar::create()), m_storage(WebView::StorageJar::create())
{
    aluminos_browser_v1_assert_owner_thread();
    VERIFY(!m_profile || (m_profile->cookies && m_profile->local_storage));
    m_install = install;
    m_interaction=make<InteractionState>(*this);
}
ShellView::~ShellView() { s_render_pulse.remove(m_id); }
void ShellView::page_did_create_new_document(Web::DOM::Document& document)
{
    // Document construction precedes parsing scripts, so native methods exist
    // before the shell application executes. Browser NativeView never does this.
    install_menu_bindings(document.realm(),document.realm().global_object(),m_id);
    if (m_install) m_install(document.realm(), document.realm().global_object(), m_id);
}
Web::WebIDL::ExceptionOr<void> ShellView::initialize_page(JS::VM& vm)
{
    VERIFY(!m_page);
    m_page = Web::Page::create(vm, *this);
    TRY(Web::HTML::TraversableNavigable::create_a_fresh_top_level_traversable(*m_page, URL::about_blank()));
    // Service runtimes have no viewport or backing stores. Giving a hidden
    // service even a 1px viewport allocates raster surfaces on eager backends.
    if (m_displayed) {
        m_page->top_level_traversable()->set_system_visibility_state(Web::HTML::VisibilityState::Visible);
        resize(m_screen.size());
        s_render_pulse.add(m_id);
    }
    return {};
}
void ShellView::visit_edges(JS::Cell::Visitor& visitor)
{
    Base::visit_edges(visitor);
    visitor.visit(m_page);
    if (m_interaction) m_interaction->visit_edges(visitor);
}
void ShellView::resize(Web::DevicePixelSize size)
{
    aluminos_browser_v1_assert_owner_thread();
    if (m_screen.size()!=size || page().window_size()!=size) {
        m_screen.set_size(size);
        page().set_window_size(size);
        page().top_level_traversable()->set_viewport_size(page().device_to_css_size(size));
        Web::HTML::main_thread_event_loop().queue_task_to_update_the_rendering();
    }
    // Attest the actual public Page viewport, independently of padded retained
    // backing allocation. Unchanged accepted negotiations need this proof too.
    auto viewport=page().window_size();
    dbgln("Shell viewport view={} width={} height={}",m_id,viewport.width(),viewport.height());
}
void ShellView::page_did_start_network_request(u64 id, URL::URL const& url, ByteString const&, Vector<HTTP::Header> const&, ReadonlyBytes, Optional<String>)
{
    Trace::record(Trace::RequestStart,m_id,id);
    m_network_requests.set(id);
    if (m_profile && m_profile->request_started) m_profile->request_started(m_id,id,url);
}
void ShellView::page_did_finish_network_request(u64 id, u64, Requests::RequestTimingInfo const&, Optional<Requests::NetworkError> const&)
{
    Trace::record(Trace::RequestFinish,m_id,id);
    m_network_requests.remove(id);
    if (m_profile && m_profile->request_finished) m_profile->request_finished(m_id,id);
}
void ShellView::interaction_focus_will_change(Web::DOM::Document& document) {m_interaction->focus_will_change(document);}
void ShellView::interaction_control_will_change(Web::HTML::FormAssociatedTextControlElement& control) {m_interaction->selection_or_value_will_change(control);}
uint32_t ShellView::interaction_focus(bool active)
{
    auto status=m_interaction->set_window_focus(active);
    // View2 is the native desktop with its own installer. A removed decoration
    // can leave its disabled button as the DOM keyboard target. Repair only
    // this genuine successful activation; connected focus and ordinary pages
    // retain their original behavior. Busy/stale errors never mutate DOM focus.
    if (!status && active && m_id==2 && m_install) {
        auto document=GC::make_root(page().focused_navigable().active_document());
        auto focused=document?document->focused_area():nullptr;
        if (document && &document->page().client()==this && document->is_fully_active()
            && focused && !focused->is_connected()) {
            auto candidate=document->query_selector(".launcher-toggle"sv);
            if (!candidate.is_exception()) {
                auto fallback=GC::make_root(candidate.release_value());
                if (fallback && fallback->is_connected() && &fallback->document()==document.ptr() && fallback->is_focusable())
                    Web::HTML::run_focusing_steps(fallback.ptr());
            }
        }
    }
    return status;
}
uint32_t ShellView::interaction_sync() {return m_interaction->run(InteractionState::Sync);}
uint32_t ShellView::interaction_key(AluminosInteractionKeyEvent event) {return m_interaction->run(InteractionState::Key,event);}
uint32_t ShellView::interaction_cancel() {return m_interaction->run(InteractionState::Cancel);}
uint32_t ShellView::interaction_snapshot(AluminosInteractionFrontendState& snapshot) {return m_interaction->run(InteractionState::Snapshot,{},0,&snapshot);}
void ShellView::close()
{
    aluminos_browser_v1_assert_owner_thread();
    if (!m_open) return;
    m_inputs.clear();
    VERIFY(m_interaction->run(InteractionState::Blur)==0);
    m_open = false;
    s_render_pulse.remove(m_id);
    if (m_page && m_page->top_level_traversable_is_initialized()) {
        // This pinned Document::abort leaves cancellation of document Fetches
        // unimplemented. A UI-only view owns these producers: stop their public
        // controllers before destroying the document and dropping the Page.
        // Copy controllers first; stop_fetch may remove queued document tasks.
        Vector<GC::Root<Web::Fetch::Infrastructure::FetchController>> controllers;
        Vector<GC::Root<Web::HTML::BrowsingContext>> browsing_contexts;
        Vector<GC::Root<Web::HTML::Navigable>> navigables;
        for (auto const& navigable:Web::HTML::all_navigables()) {
            auto document=navigable->active_document();
            if (!document || &document->page()!=m_page.ptr()) continue;
            navigables.append(GC::make_root(navigable));
            if (auto context=navigable->active_browsing_context()) {
                bool seen=false;
                for (auto const& existing:browsing_contexts) {
                    if (existing.ptr()==context.ptr()) {seen=true;break;}
                }
                if (!seen) browsing_contexts.append(GC::make_root(context));
            }
            for (auto& record:Web::HTML::relevant_settings_object(*document).fetch_group()) {
                if (auto controller=record.fetch_controller()) controllers.append(GC::make_root(controller));
            }
        }
        // Complete only this PageClient's owned native requests through the
        // existing bridge. ResourceLoader's completion removes its active entry;
        // stop_fetch alone clears callbacks before that normal cleanup can run.
        // Cancel navigation identities before completing transport requests.
        // Their continuations must not replace the active document while its
        // queued destruction still depends on that document being active.
        for (auto const& navigable:navigables) navigable->set_ongoing_navigation({});
        auto requests=m_network_requests.values();
        dbgln("Shell retirement cancel view={} requests={} controllers={}",m_id,requests.size(),controllers.size());
        for (auto id:requests) {
            aluminos_browser_v1_request_cancel(id);
            aluminos_browser_v1_response_finish(id,ALUMINOS_BROWSER_NETWORK_CANCELLED);
        }

        for (auto const& controller:controllers) controller->stop_fetch();
        m_retiring_navigable=GC::Weak<Web::HTML::Navigable>(*m_page->top_level_traversable());
        // Keep descendant documents active until their queued cleanup finishes.
        // Destroying the top-level first strands their tasks and timer roots.
        auto traversable=m_page->top_level_traversable();
        if (auto document=traversable->active_document(); document && document->is_fully_active()) {
            document->destroy_a_document_and_its_descendants(GC::create_function(heap(),[traversable,browsing_contexts=move(browsing_contexts)]() mutable {
                traversable->destroy_top_level_traversable();
                // Each destroyed document clears its context. Retire all of
                // this Page's captured contexts after descendant cleanup;
                // top-level destruction and reentrant removal may retire some.
                for (auto const& context:browsing_contexts) {
                    if (context->group()) context->remove();
                }
                browsing_contexts.clear();
            }));
        } else {
            traversable->destroy_top_level_traversable();
        }
    }
    // Keep this client rooted until the navigable is collected and its renderer
    // has joined, then drain callbacks through an owner queue barrier.
    m_page=nullptr;
    m_inputs.clear();
    m_front = nullptr;
    m_back = nullptr;
    on_error = nullptr; on_input_finished = nullptr; on_title = nullptr; on_url = nullptr;
}
void ShellView::report_finished_handling_input_event(u64 page_id, Web::EventResult result)
{
    if (!m_open) return;
    VERIFY(page_id == m_id);
    (void)interaction_sync();
    if (on_input_finished) on_input_finished(result);
}
void ShellView::request_file(Web::FileRequest request)
{
    // File browsing is unavailable until an owned resource adapter is wired.
    // No descriptor is transferred through a service or UI interface.
    request.on_file_request_finish(Error::from_string_literal("Shell file picker is not installed"));
}
void ShellView::page_did_allocate_backing_stores(i32 front_id, Gfx::ShareableBitmap front, i32 back_id, Gfx::ShareableBitmap back)
{
    if (!m_open) return;
#ifdef ALUMINOS_SHELL_INPUT_PROBE
    if (m_id==2) dbgln("Shell stores view={} front={} back={} size={}x{}",m_id,front_id,back_id,front.bitmap()->width(),front.bitmap()->height());
#endif
    m_front_id = front_id; m_back_id = back_id;
    m_front = front.bitmap(); m_back = back.bitmap();
    // Store replacement can supersede an already queued paint. A stable page
    // must repaint its new stores even when no DOM or viewport change follows.
    if (m_page && m_page->top_level_traversable_is_initialized()) {
        m_page->top_level_traversable()->set_needs_repaint();
        Web::HTML::main_thread_event_loop().queue_task_to_update_the_rendering();
    }
}
void ShellView::page_did_paint(Gfx::IntRect const&, i32 bitmap_id)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!m_open) return;
    auto bitmap = bitmap_id == m_front_id ? m_front : bitmap_id == m_back_id ? m_back : nullptr;
#ifdef ALUMINOS_SHELL_INPUT_PROBE
    if (m_id==2) dbgln("Shell paint view={} bitmap={} found={}",m_id,bitmap_id,!!bitmap);
#endif
    if (m_open && bitmap) {
        Trace::record(Trace::PaintReady,m_id,bitmap_id);
#ifdef ALUMINOS_NATIVE_SURFACES
        // Registered native storage is transferred by identity. No foreign pixel
        // snapshot, wire representation or format-conversion allocation.
        aluminos_surface_v1_present(m_id, reinterpret_cast<uintptr_t>(bitmap->scanline_u8(0)));
#else
        // The renderer cannot reuse this store until ready_to_paint() below.
        // Native present synchronously copies its pixels into an owned Image
        // and releases this strong reference before returning, even on rejection.
        auto* owner = new NonnullRefPtr<Gfx::Bitmap>(bitmap.release_nonnull());
        auto& frame = **owner;
        VERIFY(frame.format() == Gfx::BitmapFormat::BGRA8888);
        VERIFY(frame.alpha_type() == Gfx::AlphaType::Premultiplied);
        aluminos_browser_v1_present({ m_id, frame.scanline_u8(0), static_cast<uint32_t>(frame.width()),
            static_cast<uint32_t>(frame.height()), frame.pitch(), ALUMINOS_BROWSER_BGRA8888,
            ALUMINOS_BROWSER_PREMULTIPLIED, owner,
            [](void* p) { delete static_cast<NonnullRefPtr<Gfx::Bitmap>*>(p); } });
#endif
    }
    // Native publication releases the previous retained reader before reuse.
    // The snapshot adapter has completed its owned copy before this ACK.
    page().top_level_traversable()->ready_to_paint();
}
void ShellView::page_did_request_alert(String const&)
{
    if (!m_open) return;
    if (on_error) on_error(Error::from_string_literal("Native alert UI unavailable"));
    page().alert_closed();
}
void ShellView::page_did_request_confirm(String const&)
{
    if (!m_open) return;
    if (on_error) on_error(Error::from_string_literal("Native confirm UI unavailable"));
    page().confirm_closed(false);
}
void ShellView::page_did_request_prompt(String const&, String const&)
{
    if (!m_open) return;
    if (on_error) on_error(Error::from_string_literal("Native prompt UI unavailable"));
    page().prompt_closed({});
}
}

namespace AluminOSShell {
void ShellView::page_did_request_context_menu(Web::CSSPixelPoint p) {context_menu(m_id,p);}
void ShellView::page_did_request_link_context_menu(Web::CSSPixelPoint p,URL::URL const& url,ByteString const&,unsigned) {context_menu(m_id,p,url.serialize());}
void ShellView::page_did_request_image_context_menu(Web::CSSPixelPoint p,URL::URL const& url,ByteString const&,unsigned,Optional<Gfx::Bitmap const*>) {context_menu(m_id,p,url.serialize());}
}
