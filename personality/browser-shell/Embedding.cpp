#include "Embedding.h"
#include <AK/HashTable.h>
#include <AK/Time.h>
#include <AluminOSBrowser/OwnedTask.h>
#include <aluminos/browser-v1.h>
#include <LibGfx/Palette.h>
#include <LibURL/Parser.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/DOM/Event.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/HTML/TraversableNavigable.h>
#include <LibWeb/Bindings/MainThreadVM.h>
#include <LibWeb/HTML/EventLoop/EventLoop.h>
#include <LibWeb/HTML/Scripting/TemporaryExecutionContext.h>
namespace {
Vector<GC::Root<AluminOSShell::ShellView>> views;
Vector<GC::Root<AluminOSShell::ShellView>> retired_views;
HashTable<u64> retirement_barriers;
HashTable<u64> stopped_views;
bool collection_requested=false;
i64 next_collection_ms=0;
extern "C" u32 aluminos_shell_schedule_retirement_v1(AluminosBrowserTask);
u64 last_view = 1;
AluminOSShell::ShellView* find(u64 id)
{
    for (auto const& view : views) { if (view->id() == id) return view.ptr(); }
    return nullptr;
}
bool dimensions(u32 w, u32 h) { return w && h && w <= 8192 && h <= 8192; }
u32 enqueue(u64 id, Web::InputEvent event)
{
    auto* view=find(id);
    if (!view) return 2;
    if (view->input_event_queue().size() >= 256) return ALUMINOS_INTERACTION_BUSY;

    view->input_event_queue().enqueue(Web::QueuedInputEvent { id, move(event), 0 });
    Web::HTML::main_thread_event_loop().schedule();
    return 0;
}
}
extern "C" uint32_t aluminos_shell_v1_create_profile(uint64_t id, uint32_t width, uint32_t height,
    uint8_t const* html, size_t length, AluminOSShell::ShellView::InstallBindings install,AluminOSShell::ViewProfile const* profile)
{
    aluminos_browser_v1_assert_owner_thread();
    if (id <= last_view || !dimensions(width,height) || !html || !length || length>8*1024*1024) return 1;
    auto text=String::from_utf8({reinterpret_cast<char const*>(html),length});
    if (text.is_error()) return 1;
    auto theme=Gfx::load_system_theme("/res/themes/Default.ini");
    if (theme.is_error()) return 5;
    auto palette=Gfx::Palette(Gfx::PaletteImpl::create_with_anonymous_buffer(theme.release_value()));
    auto& vm=Web::Bindings::main_thread_vm();
    // Once an engine client exists this identity is consumed even if page
    // initialization fails. Native Registry identities must never be recycled.
    last_view=id;
    auto view=GC::make_root(vm.heap().allocate<AluminOSShell::ShellView>(id,move(palette),
        Web::DevicePixelRect{0,0,static_cast<int>(width),static_cast<int>(height)},install,profile));
    auto result=view->initialize_page(vm);
    if (result.is_exception()) {view->close();retired_views.append(view);collection_requested=true;return 6;}
    // Root before load: script callbacks may call the native facade immediately.
    views.append(view);
    view->page().load_html(text.value().bytes_as_string_view());
    return 0;
}
extern "C" uint32_t aluminos_shell_v1_close(uint64_t id)
{
    aluminos_browser_v1_assert_owner_thread();
    for (size_t i=0;i<views.size();++i) {
        if (views[i]->id()!=id) continue;
        views[i]->close();retired_views.append(views[i]);views.remove(i);collection_requested=true;return 0;
    }
    return 2;
}
extern "C" uint32_t aluminos_shell_v1_resize(uint64_t id,uint32_t width,uint32_t height)
{
    aluminos_browser_v1_assert_owner_thread();
    auto* view=find(id);if (!view) return 2;
    if (!dimensions(width,height)) return 1;
    view->resize({static_cast<int>(width),static_cast<int>(height)});return 0;
}
extern "C" uint32_t aluminos_shell_v1_key(uint64_t id, uint32_t down, uint32_t key, uint32_t modifiers, uint32_t scalar, uint32_t repeat)
{
    aluminos_browser_v1_assert_owner_thread();
    if (down > 1 || repeat > 1 || modifiers > 31 || scalar > 0x10ffff || (scalar >= 0xd800 && scalar <= 0xdfff)) return 1;
    switch (key) {
#define __ENUMERATE_KEY_CODE(name, string, value) case value: break;
        ENUMERATE_KEY_CODES
#undef __ENUMERATE_KEY_CODE
    default: return 1;
    }
    auto* target_view=find(id);if (!target_view) return 2;
    // Match the native browser's input handoff: a key is admitted only after
    // prior focus/input has completed. BUSY must not enqueue or mutate anything.
    // This also permits normal JS/native task cleanup between text edits.
    if (down && !target_view->input_event_queue().is_empty()) return ALUMINOS_INTERACTION_BUSY;
    Web::KeyEvent event {};
    event.type = down ? Web::KeyEvent::Type::KeyDown : Web::KeyEvent::Type::KeyUp;
    event.key = static_cast<Web::UIEvents::KeyCode>(key);
    event.modifiers = static_cast<Web::UIEvents::KeyModifier>(modifiers);
    event.code_point = scalar;
    event.repeat = repeat;
    return enqueue(id,move(event));
}
extern "C" uint32_t aluminos_shell_v1_pointer(uint64_t id, uint32_t kind, int32_t x, int32_t y, uint32_t button, uint32_t buttons, uint32_t modifiers, int32_t dx, int32_t dy)
{
    aluminos_browser_v1_assert_owner_thread();
    if (kind > 5 || buttons > 31 || modifiers > 31 || (button != 0 && button != 1 && button != 2 && button != 4 && button != 8 && button != 16)) return 1;
    if ((kind == 0 || kind == 1 || kind == 5) && !button) return 1;
    Web::MouseEvent event {};
    event.type = static_cast<Web::MouseEvent::Type>(kind);
    event.position = { x, y };
    event.screen_position = { x, y };
    event.button = static_cast<Web::UIEvents::MouseButton>(button);
    event.buttons = static_cast<Web::UIEvents::MouseButton>(buttons);
    event.modifiers = static_cast<Web::UIEvents::KeyModifier>(modifiers);
    event.wheel_delta_x = dx;
    event.wheel_delta_y = dy;
    return enqueue(id,move(event));
}
extern "C" void aluminos_shell_v1_notify(uint64_t id)
{
    aluminos_browser_v1_assert_owner_thread();
    auto* view=find(id);if (!view) return;
    auto document=view->page().top_level_traversable()->active_document();
    auto window=document->window();if (!window) return;
    auto event=Web::DOM::Event::create(document->realm(),"aluminos-shell-state"_fly_string);
    window->dispatch_event(*event);
}
extern "C" uint32_t aluminos_shell_v1_load_url(uint64_t id,uint8_t const* bytes,size_t length)
{
    aluminos_browser_v1_assert_owner_thread();
    auto* view=find(id);if (!view) return 2;
    if (!bytes || !length || length>8192) return 1;
    auto text=String::from_utf8({reinterpret_cast<char const*>(bytes),length});if (text.is_error()) return 1;
    auto url=URL::Parser::basic_parse(text.value().bytes_as_string_view());
    if (!url.has_value() || url->scheme()!="https"sv || url->serialized_host().is_empty()) return 1;
    view->page().load(url.value());return 0;
}

extern "C" uint32_t aluminos_shell_v1_stopped(uint64_t id)
{
    aluminos_browser_v1_assert_owner_thread();return stopped_views.contains(id);
}
extern "C" void aluminos_shell_v1_forget_stopped(uint64_t id)
{
    aluminos_browser_v1_assert_owner_thread();stopped_views.remove(id);
}
namespace {
// Keep all weak-pointer reads in a separate completed frame. The boundary
// collector must not preserve its own previous probe as a conservative root.
[[gnu::noinline]] void schedule_retirement_barriers()
{
    for (auto const& view:retired_views) {
        auto id=view->id();
        if (!view->rendering_retired() || retirement_barriers.contains(id)) continue;
        dbgln("Shell retirement collected view={}",id);
        // Navigable finalization has joined its RenderingThread. Every deferred
        // presentation callback was therefore enqueued before this FIFO barrier.
        auto task=AluminOSBrowser::owned_task([id] {
            for (size_t i=0;i<retired_views.size();++i) {
                if (retired_views[i]->id()!=id) continue;
                VERIFY(retired_views[i]->rendering_retired());
                dbgln("Shell retirement barrier view={}",id);
                stopped_views.set(id);retirement_barriers.remove(id);retired_views.remove(i);return;
            }
            VERIFY_NOT_REACHED();
        });
        // Always consumes the capture: rejection destroys it under the native
        // owner mask, outside State/Desktop borrows. Retry with a fresh task.
        if (aluminos_shell_schedule_retirement_v1(task)) retirement_barriers.set(id);
    }
}
}
extern "C" void aluminos_shell_v1_collect_retired()
{
    aluminos_browser_v1_assert_owner_thread();
    // Native callbacks can still have conservative references on their stacks.
    // Request collection; actual work runs after the outer engine pump returns.
    collection_requested=true;
}
extern "C" uint32_t aluminos_shell_v1_retirement_due()
{
    aluminos_browser_v1_assert_owner_thread();
    return collection_requested && !retired_views.is_empty() && AK::MonotonicTime::now().milliseconds()>=next_collection_ms;
}
extern "C" [[clang::disable_tail_calls]] void aluminos_shell_v1_collect_retired_at_boundary()
{
    aluminos_browser_v1_assert_owner_thread();
    if (!collection_requested) return;
    if (retired_views.is_empty()) {collection_requested=false;return;}
    auto now=AK::MonotonicTime::now().milliseconds();
    if (now<next_collection_ms) return;next_collection_ms=now+250;
    Web::Bindings::main_thread_vm().heap().collect_garbage();
    schedule_retirement_barriers();
}
extern "C" uint32_t aluminos_shell_v1_create(uint64_t id,uint32_t width,uint32_t height,
    uint8_t const* html,size_t length,AluminOSShell::ShellView::InstallBindings install)
{
    return aluminos_shell_v1_create_profile(id,width,height,html,length,install,nullptr);
}
extern "C" AluminosShellOpenResult aluminos_shell_v1_open_url_result(uint64_t id,uint32_t width,uint32_t height,
    uint8_t const* url,size_t length,AluminOSShell::ShellView::InstallBindings install,AluminOSShell::ViewProfile const* profile)
{
    aluminos_browser_v1_assert_owner_thread();
    // Validate before creating a producer. A malformed request creates no
    // partial document and cannot trigger installer side effects.
    if (!url || !length || length>8192) return {1,0};
    auto text=String::from_utf8({reinterpret_cast<char const*>(url),length});if (text.is_error()) return {1,0};
    auto parsed=URL::Parser::basic_parse(text.value().bytes_as_string_view());
    if (!parsed.has_value() || parsed->scheme()!="https"sv || parsed->serialized_host().is_empty()) return {1,0};
    constexpr StringView initial="<!doctype html><html><body></body></html>"sv;
    auto status=aluminos_shell_v1_create_profile(id,width,height,reinterpret_cast<u8 const*>(initial.characters_without_null_termination()),initial.length(),install,profile);
    if (status) return {status,status==6?2u:0u};
    status=aluminos_shell_v1_load_url(id,url,length);
    if (status) {VERIFY(!aluminos_shell_v1_close(id));return {status,2};}
    return {0,1};
}

extern "C" uint32_t aluminos_shell_v1_open_url(uint64_t id,uint32_t width,uint32_t height,
    uint8_t const* url,size_t length,AluminOSShell::ShellView::InstallBindings install,AluminOSShell::ViewProfile const* profile)
{
    return aluminos_shell_v1_open_url_result(id,width,height,url,length,install,profile).status;
}

extern "C" uint32_t aluminos_shell_v1_invoke(uint64_t id,uint32_t (*invoke)(uint64_t,JS::VM&))
{
    aluminos_browser_v1_assert_owner_thread();
    auto* view=find(id);if (!view) return 2;if (!invoke) return 1;
    auto document=GC::make_root(view->page().top_level_traversable()->active_document());
    if (!document) return 2;
    // Use upstream script/callback preparation and cleanup, including its normal
    // microtask checkpoint. No ad-hoc pumping or app-specific JS is installed.
    Web::HTML::TemporaryExecutionContext context{document->realm(),Web::HTML::TemporaryExecutionContext::CallbacksEnabled::Yes};
    return invoke(id,document->realm().vm());
}
extern "C" uint32_t aluminos_shell_v1_request_close(uint64_t id,uint32_t (*invoke)(uint64_t,JS::VM&))
{
    return aluminos_shell_v1_invoke(id,invoke);
}
