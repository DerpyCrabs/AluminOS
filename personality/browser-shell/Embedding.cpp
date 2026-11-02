#include "Trace.h"
#include "GCSafepoint.h"
#include "Embedding.h"
#include "ThemeLoadDiagnostic.h"
#ifdef ALUMINOS_SHELL_INPUT_PROBE
#include <AluminOSBrowser/NativeView.h>
#endif
#include <AK/HashTable.h>
#include <AK/NumericLimits.h>
#include <AK/Time.h>
#include <AluminOSBrowser/OwnedTask.h>
#include <aluminos/browser-v1.h>
#include <LibGfx/Palette.h>
#include <LibURL/Parser.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/Fetch/Fetching/Fetching.h>
#include <LibWeb/DOM/Event.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/HTML/FormAssociatedElement.h>
#include <LibWeb/HTML/HTMLElement.h>
#include <LibWeb/HTML/TraversableNavigable.h>
#include <LibWeb/Bindings/MainThreadVM.h>
#include <LibWeb/HTML/EventLoop/EventLoop.h>
#include <LibWeb/HTML/EventLoop/TaskQueue.h>
#include <LibWeb/HTML/EventLoop/Task.h>
#include <LibWeb/HTML/Scripting/TemporaryExecutionContext.h>
#ifdef ALUMINOS_SHELL_INPUT_PROBE
#include "FocusProbe.h"
#endif
namespace {
Vector<GC::Root<AluminOSShell::ShellView>> views;
Vector<GC::Root<AluminOSShell::ShellView>> retired_views;
HashTable<u64> retirement_barriers;
HashTable<u64> stopped_views;
struct NotificationCounts {
    u64 primary_focus=0,primary_control=0,ui_focus=0,ui_control=0,retired_focus=0,retired_control=0;
    bool operator==(NotificationCounts const&) const = default;
};
NotificationCounts notifications;
struct PendingKey {
    u64 token,document;
    u32 key,modifiers,scalar,repeat;
    AluminosInteractionKeyEvent event;
    bool queued=true;
};
HashMap<u64,PendingKey> pending_keys;
u64 next_key_token=0;
void queue_input_key(u64 id,u64 token);
u32 legacy_key(u64 id,u32 down,u32 key,u32 modifiers,u32 scalar,u32 repeat);
bool valid_key(u32 key) {
    switch (key) {
#define __ENUMERATE_KEY_CODE(name, string, value) case value: return true;
        ENUMERATE_KEY_CODES
#undef __ENUMERATE_KEY_CODE
    default:return false;
    }
}

bool collection_requested=false;
bool retirement_wake_pending=false;
i64 next_collection_ms=0;
extern "C" u32 aluminos_shell_schedule_retirement_v1(AluminosBrowserTask);
u64 last_view = 1;
AluminOSShell::ShellView* find(u64 id)
{
    for (auto const& view : views) { if (view->id() == id) return view.ptr(); }
    return nullptr;
}
AluminOSShell::ShellView* owned_client(Web::DOM::Document& document)
{
    auto* client=&document.page().client();
    for (auto const& view:views) if (view.ptr()==client) return view.ptr();
    for (auto const& view:retired_views) if (view.ptr()==client) return view.ptr();
    return nullptr;
}
bool dimensions(u32 w, u32 h) { return w && h && w <= NumericLimits<int>::max() && h <= NumericLimits<int>::max(); }
u32 enqueue(u64 id, Web::InputEvent event)
{
    auto* view=find(id);
    if (!view) return 2;
    auto& queue=view->input_event_queue();
    // Match the upstream WebContent ingress optimization, restricted to moves
    // with unchanged input state. Only the still-unprocessed tail is replaced;
    // upstream removes an event before invoking its Page handler.
    if (auto* incoming=event.get_pointer<Web::MouseEvent>(); incoming && incoming->type==Web::MouseEvent::Type::MouseMove && !queue.is_empty()) {
        auto& tail=queue.tail();
        auto* previous=tail.event.get_pointer<Web::MouseEvent>();
        if (tail.page_id==id && previous && previous->type==incoming->type
            && previous->buttons==incoming->buttons && previous->modifiers==incoming->modifiers) {
            if (tail.coalesced_event_count==NumericLimits<size_t>::max()) return ALUMINOS_INTERACTION_BUSY;
            tail.event=move(event);
            ++tail.coalesced_event_count;
            return 0;
        }
    }
    if (queue.size() == NumericLimits<size_t>::max()) return ALUMINOS_INTERACTION_BUSY;

    queue.enqueue(Web::QueuedInputEvent { id, move(event), 0 });
    Web::HTML::main_thread_event_loop().schedule();
    return 0;
}
}
namespace {
// Return only clients already rooted in views. No script or navigation runs
// before publication, and every instantiated identity remains consumed.
u32 initialize_client(u64 id,u32 width,u32 height,AluminOSShell::ShellView::InstallBindings install,
    AluminOSShell::ViewProfile const* profile,AluminOSShell::ShellView*& output,bool displayed=true)
{
    output=nullptr;
    AluminOSShell::Trace::record(AluminOSShell::Trace::ViewCreate,id);
    if (id<=last_view || !dimensions(width,height)) return 1;
    auto theme=Gfx::load_system_theme("/res/themes/Default.ini");
    if (theme.is_error()) {
        AluminOSShell::Diagnostics::theme_load_failure(id,width,height,last_view,theme.error());
        return 5;
    }
    auto palette=Gfx::Palette(Gfx::PaletteImpl::create_with_anonymous_buffer(theme.release_value()));
    Web::Fetch::Fetching::set_http_memory_cache_enabled(true);
    auto& vm=Web::Bindings::main_thread_vm();
    last_view=id;
    auto view=GC::make_root(vm.heap().allocate<AluminOSShell::ShellView>(id,move(palette),
        Web::DevicePixelRect{0,0,static_cast<int>(width),static_cast<int>(height)},install,profile,displayed));
    auto result=view->initialize_page(vm);
    if (result.is_exception()) {view->close();retired_views.append(view);collection_requested=true;return 6;}
    views.append(view);
    output=view.ptr();
    return 0;
}
}
extern "C" uint32_t aluminos_shell_v1_create_profile(uint64_t id, uint32_t width, uint32_t height,
    uint8_t const* html, size_t length, AluminOSShell::ShellView::InstallBindings install,AluminOSShell::ViewProfile const* profile)
{
    aluminos_browser_v1_assert_owner_thread();
    if (id<=last_view || !dimensions(width,height) || !html || !length || length>NumericLimits<ptrdiff_t>::max()) return 1;
    auto text=String::from_utf8({reinterpret_cast<char const*>(html),length});
    if (text.is_error()) return 1;
    AluminOSShell::ShellView* view=nullptr;
    auto status=initialize_client(id,width,height,install,profile,view);
    if (status) return status;
    view->page().load_html(text.value().bytes_as_string_view());
    return 0;
}
extern "C" uint32_t aluminos_shell_v1_close(uint64_t id)
{
    aluminos_browser_v1_assert_owner_thread();
    for (size_t i=0;i<views.size();++i) {
        if (views[i]->id()!=id) continue;
#ifdef ALUMINOS_SHELL_INPUT_PROBE
        // Finite fixture only. Keep the real Document alive for synchronous
        // host notifications after close, then release BEFORE any collection.
        auto document=GC::make_root(views[i]->page().top_level_traversable()->active_document());
        bool probe=document && document->url().serialize()=="https://aluminos.test/shell-input"sv;
        auto element=probe?document->get_element_by_id("source"_fly_string):nullptr;
#endif
        pending_keys.remove(id);views[i]->close();
#ifdef ALUMINOS_SHELL_INPUT_PROBE
        if (probe) {
            auto before=notifications;
            AluminOSBrowser::notify_native_focus_change(*document);
            auto* target=as_if<Web::HTML::FormAssociatedTextControlElement>(element.ptr());VERIFY(target);
            AluminOSBrowser::notify_native_control_change(*target);
            VERIFY(notifications.primary_focus==before.primary_focus && notifications.primary_control==before.primary_control
                && notifications.ui_focus==before.ui_focus && notifications.ui_control==before.ui_control
                && notifications.retired_focus==before.retired_focus+1 && notifications.retired_control==before.retired_control+1);
            dbgln("Shell retired-notifications view={} focus=ignored control=ignored",id);
        }
#endif
        retired_views.append(views[i]);views.remove(i);collection_requested=true;return 0;
    }
    return 2;
}
extern "C" uint32_t aluminos_shell_v1_resize(uint64_t id,uint32_t width,uint32_t height)
{
    aluminos_browser_v1_assert_owner_thread();
    auto* view=find(id);if (!view) return 2;
    if (!dimensions(width,height)) return 1;
    if (pending_keys.contains(id)) {
#ifdef ALUMINOS_SHELL_INPUT_PROBE
        dbgln("Shell resize-busy view={} width={} height={}",id,width,height);
#endif
        return ALUMINOS_INTERACTION_BUSY;
    }
    view->resize({static_cast<int>(width),static_cast<int>(height)});return 0;
}
// Called only after the owner has installed the accepted configure generation.
// Re-record even unchanged extents, so cached raster work cannot retain an old
// configure token indefinitely. Covers the primary NativeView as well as apps.
extern "C" void aluminos_shell_v1_configure_ready(uint64_t id)
{
    aluminos_browser_v1_assert_owner_thread();
    for (auto const& navigable : Web::HTML::all_navigables()) {
        if (navigable->page().client().id() == id)
            navigable->set_needs_repaint();
    }
    Web::HTML::main_thread_event_loop().queue_task_to_update_the_rendering();
}
extern "C" uint32_t aluminos_shell_v1_interaction_focus(uint64_t id,uint32_t active)
{
    aluminos_browser_v1_assert_owner_thread();if (active>1) return 1;
    if (pending_keys.contains(id)) return ALUMINOS_INTERACTION_BUSY;
    auto* view=find(id);return view?view->interaction_focus(active):2;
}
extern "C" uint32_t aluminos_shell_v1_dispatch_key(uint64_t id,u32 key,u32 modifiers,u32 scalar,u32 repeat,AluminosInteractionKeyEvent event)
{
    aluminos_browser_v1_assert_owner_thread();
    auto system=event.modifiers;
    auto encoded=((system>>3)&1)|((system>>1)&2)|((system&1)<<2)|((system>>1)&8);
    if (!valid_key(key) || scalar>0x10ffff || (scalar>=0xd800 && scalar<=0xdfff) || repeat>1 || event.key<1 || event.key>7 || event.pressed>1 || system>31 || modifiers!=encoded
        || (event.key==1 && (event.us_label>0x10ffff || (event.us_label>=0xd800 && event.us_label<=0xdfff)))) return ALUMINOS_INTERACTION_INVALID_RESULT;
    auto* view=find(id);if (!view) return 2;
    // BUSY is strictly before adoption: no key, task or service mutation.
    if (pending_keys.contains(id) || !view->input_event_queue().is_empty()) return ALUMINOS_INTERACTION_BUSY;
    auto document=view->page().top_level_traversable()->active_document();
    if (!document || !document->is_fully_active()) return 2;
    VERIFY(++next_key_token);
    pending_keys.set(id,PendingKey{next_key_token,static_cast<u64>(static_cast<i64>(document->unique_id())),key,modifiers,scalar,repeat,event});
    queue_input_key(id,next_key_token);
    AluminOSShell::Trace::record(AluminOSShell::Trace::KeyAdopted,id,next_key_token,key);
    dbgln("Shell input adopted view={} token={} key={} label={} down={}",id,next_key_token,key,event.us_label,event.pressed);
    return 0; // One owned scalar key adopted; completion is asynchronous.
}
extern "C" uint32_t aluminos_shell_v1_interaction_snapshot(uint64_t id,AluminosInteractionFrontendState* snapshot)
{
    aluminos_browser_v1_assert_owner_thread();if (!snapshot) return ALUMINOS_INTERACTION_INVALID_RESULT;
    if (pending_keys.contains(id)) return ALUMINOS_INTERACTION_BUSY;
    auto* view=find(id);return view?view->interaction_snapshot(*snapshot):2;
}
namespace {
u32 legacy_key(u64 id,u32 down,u32 key,u32 modifiers,u32 scalar,u32 repeat)
{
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
    bool moves_caret=key==Web::UIEvents::Key_Left || key==Web::UIEvents::Key_Right
        || key==Web::UIEvents::Key_Up || key==Web::UIEvents::Key_Down
        || key==Web::UIEvents::Key_Home || key==Web::UIEvents::Key_End
        || key==Web::UIEvents::Key_PageUp || key==Web::UIEvents::Key_PageDown
        || key==Web::UIEvents::Key_Tab || key==Web::UIEvents::Key_Return || key==Web::UIEvents::Key_Delete;
    if (down && moves_caret) {auto status=target_view->interaction_cancel();if (status && status!=ALUMINOS_INTERACTION_NO_EDITOR) return status;}
    Web::KeyEvent event {};
    event.type = down ? Web::KeyEvent::Type::KeyDown : Web::KeyEvent::Type::KeyUp;
    event.key = static_cast<Web::UIEvents::KeyCode>(key);
    event.modifiers = static_cast<Web::UIEvents::KeyModifier>(modifiers);
    event.code_point = scalar;
    event.repeat = repeat;
    return enqueue(id,move(event));
}
}
extern "C" uint32_t aluminos_shell_v1_key(uint64_t id,uint32_t down,uint32_t key,uint32_t modifiers,uint32_t scalar,uint32_t repeat)
{
    aluminos_browser_v1_assert_owner_thread();
    if (pending_keys.contains(id)) return ALUMINOS_INTERACTION_BUSY;
    return legacy_key(id,down,key,modifiers,scalar,repeat);
}
extern "C" uint32_t aluminos_shell_v1_pointer(uint64_t id, uint32_t kind, int32_t x, int32_t y, uint32_t button, uint32_t buttons, uint32_t modifiers, int32_t dx, int32_t dy)
{
    aluminos_browser_v1_assert_owner_thread();
    if (kind > 5 || buttons > 31 || modifiers > 31 || (button != 0 && button != 1 && button != 2 && button != 4 && button != 8 && button != 16)) return 1;
    if ((kind == 0 || kind == 1 || kind == 5) && !button) return 1;
    auto* view=find(id);if (!view) return 2;
    if (pending_keys.contains(id)) return ALUMINOS_INTERACTION_BUSY;
    if (kind==0 || kind==5 || (kind==2 && buttons)) {
        auto status=view->interaction_cancel();if (status && status!=ALUMINOS_INTERACTION_NO_EDITOR) return status;
    }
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
namespace {
void queue_input_key(u64 id,u64 token)
{
    auto& loop=Web::HTML::main_thread_event_loop();
    // Host tasks capture no Document, Realm or client root. Fresh identity and
    // document eligibility are checked on execution, including after close.
    Web::HTML::queue_a_task(Web::HTML::Task::Source::UserInteraction,&loop,nullptr,GC::create_function(loop.vm().heap(),[id,token] {
        auto entry=pending_keys.get(id);if (!entry.has_value() || entry->token!=token) return;
        auto payload=entry.value();auto* view=find(id);
        auto document=view?view->page().top_level_traversable()->active_document():nullptr;
        u32 status=2;
        if (document && document->is_fully_active() && static_cast<u64>(static_cast<i64>(document->unique_id()))==payload.document) {
            status=view->interaction_key(payload.event);
            if (status==ALUMINOS_INTERACTION_PASSTHROUGH || status==ALUMINOS_INTERACTION_NO_EDITOR || status==ALUMINOS_INTERACTION_UNSUPPORTED_EDITOR)
                status=legacy_key(id,payload.event.pressed,payload.key,payload.modifiers,payload.scalar,payload.repeat);
        }
        if (status==ALUMINOS_INTERACTION_BUSY) {
            // Still owned here. Existing refresh retries only after prior Page
            // input drains; this is not a fresh caller admission or a heartbeat.
            auto it=pending_keys.find(id);if (it!=pending_keys.end() && it->value.token==token) it->value.queued=false;
            return;
        }
        // Input elements queue their input event as another UserInteraction
        // task. ACK comes after it and the ordinary microtask checkpoint.
        auto& loop=Web::HTML::main_thread_event_loop();
        Web::HTML::queue_a_task(Web::HTML::Task::Source::UserInteraction,&loop,nullptr,GC::create_function(loop.vm().heap(),[id,token,status] {
            auto entry=pending_keys.get(id);if (!entry.has_value() || entry->token!=token) return;
            pending_keys.remove(id);
            AluminOSShell::Trace::record(AluminOSShell::Trace::KeyCompleted,id,token,status);
            dbgln("Shell input completed view={} token={} status={}",id,token,status);
        }));
    }));
}
}
void AluminOSShell::poll_input_key(uint64_t id)
{
    auto entry=pending_keys.get(id);auto* view=find(id);
    if (!entry.has_value() || entry->queued || !view || !view->input_event_queue().is_empty()) return;
    auto it=pending_keys.find(id);it->value.queued=true;queue_input_key(id,entry->token);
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
    if (!bytes || !length || length>NumericLimits<ptrdiff_t>::max()) return 1;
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
    // Let the outstanding wake retire before advancing the next deadline.
    // Otherwise unrelated long work can leave its old wake too early.
    return collection_requested && !retirement_wake_pending && !retired_views.is_empty() && AK::MonotonicTime::now().milliseconds()>=next_collection_ms;
}
extern "C" [[clang::disable_tail_calls]] void aluminos_shell_v1_collect_retired_at_boundary()
{
    aluminos_browser_v1_assert_owner_thread();
    if (!collection_requested) return;
    if (retired_views.is_empty()) {collection_requested=false;return;}
    auto now=AK::MonotonicTime::now().milliseconds();
    if (now<next_collection_ms) return;next_collection_ms=now+250;
    auto& vm = Web::Bindings::main_thread_vm();
    VERIFY(vm.execution_context_stack().is_empty());
    AluminOSShell::collect_at_safepoint(vm.heap());
    schedule_retirement_barriers();
    // Return to this outer boundary even when the engine has no other work.
    // The callback carries no view/GC root and never collects on its stack.
    if (!retirement_wake_pending && retirement_barriers.size()<retired_views.size()) {
        retirement_wake_pending=true;
        aluminos_browser_v1_enqueue_after(250,AluminOSBrowser::owned_task([] {
            retirement_wake_pending=false;
        }));
    }
}
extern "C" uint32_t aluminos_shell_v1_create(uint64_t id,uint32_t width,uint32_t height,
    uint8_t const* html,size_t length,AluminOSShell::ShellView::InstallBindings install)
{
    return aluminos_shell_v1_create_profile(id,width,height,html,length,install,nullptr);
}
extern "C" AluminosShellOpenResult aluminos_shell_v1_open_url_result(uint64_t id,uint32_t width,uint32_t height,
    uint8_t const* url,size_t length,AluminOSShell::ShellView::InstallBindings install,AluminOSShell::ViewProfile const* profile,bool displayed)
{
    aluminos_browser_v1_assert_owner_thread();
    // Validate before creating a producer. A malformed request creates no
    // partial document and cannot trigger installer side effects.
    if (!url || !length || length>NumericLimits<ptrdiff_t>::max()) return {1,0};
    auto text=String::from_utf8({reinterpret_cast<char const*>(url),length});if (text.is_error()) return {1,0};
    auto parsed=URL::Parser::basic_parse(text.value().bytes_as_string_view());
    if (!parsed.has_value() || parsed->scheme()!="https"sv || parsed->serialized_host().is_empty()) return {1,0};
    AluminOSShell::ShellView* view=nullptr;
    auto status=initialize_client(id,width,height,install,profile,view,displayed);
    if (status) return {status,status==6?2u:0u};
    // Match NativeView URL startup: one real navigation. load_html itself
    // starts an asynchronous srcdoc navigation, not an inert initialization.
    view->page().load(parsed.value());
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


// Only existing AluminOS host notifications are routed. All non-UI/primary
// calls preserve the original implementation exactly once. No LibWeb algorithm
// is wrapped. Existing root vectors prove exact PageClient pointer ownership.
extern "C" void aluminos_shell_real_focus(Web::DOM::Document&) asm("__real__ZN15AluminOSBrowser26notify_native_focus_changeERN3Web3DOM8DocumentE");
extern "C" void aluminos_shell_real_control(Web::HTML::FormAssociatedTextControlElement&) asm("__real__ZN15AluminOSBrowser28notify_native_control_changeERN3Web4HTML32FormAssociatedTextControlElementE");
extern "C" void aluminos_shell_route_focus(Web::DOM::Document&) asm("__wrap__ZN15AluminOSBrowser26notify_native_focus_changeERN3Web3DOM8DocumentE");
extern "C" void aluminos_shell_route_control(Web::HTML::FormAssociatedTextControlElement&) asm("__wrap__ZN15AluminOSBrowser28notify_native_control_changeERN3Web4HTML32FormAssociatedTextControlElementE");
extern "C" void aluminos_shell_route_focus(Web::DOM::Document& document)
{
    aluminos_browser_v1_assert_owner_thread();
    if (auto* view=owned_client(document)) {
        if (view->is_connection_open()) {VERIFY(++notifications.ui_focus);view->interaction_focus_will_change(document);}
        else VERIFY(++notifications.retired_focus);
        return;
    }
    VERIFY(++notifications.primary_focus);aluminos_shell_real_focus(document);
}
extern "C" void aluminos_shell_route_control(Web::HTML::FormAssociatedTextControlElement& control)
{
    aluminos_browser_v1_assert_owner_thread();
    if (auto* view=owned_client(control.form_associated_element_to_html_element().document())) {
        if (view->is_connection_open()) {VERIFY(++notifications.ui_control);view->interaction_control_will_change(control);}
        else VERIFY(++notifications.retired_control);
        return;
    }
    VERIFY(++notifications.primary_control);aluminos_shell_real_control(control);
}

void AluminOSShell::report_notification_counts()
{
#ifdef ALUMINOS_SHELL_INPUT_PROBE
    // Observe each newly completed owned key at most once. Notifications may
    // arrive while its ACK is pending, so their counter alone is insufficient.
    static u64 examined_key_token=0;
    if (auto* view=find(2); view && examined_key_token!=next_key_token
        && !pending_keys.contains(2) && view->input_event_queue().is_empty()) {
        examined_key_token=next_key_token;
        VERIFY(!aluminos_shell_v1_invoke(2,[](u64 id,JS::VM&)->u32 {
            probe_connected_focus(*find(id));return 0;
        }));
    }
#endif
    static NotificationCounts reported;
    if (reported==notifications) return;
    reported=notifications;
    dbgln("Shell interaction-notifications primary-focus={} primary-control={} ui-focus={} ui-control={} retired-focus={} retired-control={}",reported.primary_focus,reported.primary_control,reported.ui_focus,reported.ui_control,reported.retired_focus,reported.retired_control);
}

namespace AluminOSShell {
GC::Ptr<Web::DOM::Document> active_document(u64 id)
{
    aluminos_browser_v1_assert_owner_thread();
    auto* view=find(id);
    return view ? view->page().top_level_traversable()->active_document() : nullptr;
}
}

AluminosShellOpenResult AluminOSShell::open_document(u64 id, u32 width, u32 height,
    URL::URL const& url, StringView html, ShellView::InstallBindings install, ViewProfile const* profile)
{
    aluminos_browser_v1_assert_owner_thread();
    if (url.scheme() != "https"sv || url.serialized_host().is_empty() || html.is_empty()) return {1,0};
    auto resource = String::from_utf8(html);
    if (resource.is_error()) return {1,0};
    ShellView* view = nullptr;
    auto status = initialize_client(id,width,height,install,profile,view);
    if (status) return {status,status==6?2u:0u};
    auto traversable = view->page().top_level_traversable();
    auto navigation = traversable->navigate({
        .url = url,
        .source_document = *traversable->active_document(),
        .document_resource = resource.release_value(),
        .user_involvement = Web::HTML::UserNavigationInvolvement::BrowserUI,
    });
    if (navigation.is_exception()) {
        aluminos_shell_v1_close(id);
        return {6,2};
    }
    return {0,1};
}
