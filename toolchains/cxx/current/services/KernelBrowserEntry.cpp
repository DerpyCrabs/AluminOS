// SPDX-License-Identifier: MIT
// Current upstream frontend hosted by the real BrowserOwner. The initial
// integration uses CPU presentation; GPU presentation uses the same service
// factory boundary and is not silently substituted by this entry.
#include "NativeBrowser.h"
#include "NativeBrowserViews.h"
#include "BrowserServices.h"
#include "KernelHttpBackend.h"
#include "NativeResources.h"
#include "../runtime/BrowserEventLoop.h"
#include "../../../../personality/libc/browser-entry/entry.h"
#include <AK/Atomic.h>
#include <AK/Mutex.h>
#include "../../../../personality/browser-shell/Embedding.h"
#include <AK/AtomicRefCounted.h>
#include <AK/ScopeGuard.h>
#include <LibCore/EventLoop.h>
#include <LibCore/EventLoopImplementation.h>
#include <LibCore/Timer.h>
#include <LibGfx/Bitmap.h>
#include <LibGfx/Font/FontDatabase.h>
#include <LibURL/Parser.h>
#include <LibWebView/CanonicalTraversable.h>
#include <stdio.h>
#include <limits.h>

namespace {
using namespace AluminOS;
struct Shared final : AtomicRefCounted<Shared> {
    Atomic<bool> ready { false }, stopping { false };
    Atomic<unsigned> queued { 0 };
    // Published before ready; unchanged until after the component joins.
    RefPtr<Core::WeakEventLoopReference> ui_loop;
    NativeBrowserViews* views { nullptr }; // UI-owner-only, including shutdown.
    u64 view_id { 0 }; // Set before starting the frontend; immutable thereafter.
    Mutex metadata_mutex;
    AluminOSShell::ViewMetadata metadata;
};
class CpuPresentation final : public NativePresentation {
public:
    explicit CpuPresentation(u64 view) : m_view(view) { }
    void allocate(Web::CompositorContextId context, Vector<i32> ids, Vector<NonnullRefPtr<Gfx::PaintingSurface>>&& surfaces) override
    {
        VERIFY(ids.size() == surfaces.size());
        auto& catalog = m_surfaces.ensure(context, [] { return HashMap<i32, NonnullRefPtr<Gfx::PaintingSurface>> {}; });
        for (size_t i = 0; i < ids.size(); ++i) catalog.set(ids[i], move(surfaces[i]));
    }
    void retire(Web::CompositorContextId context, Vector<i32> ids) override
    {
        auto catalog = m_surfaces.find(context);
        if (catalog == m_surfaces.end()) return;
        for (auto id : ids) catalog->value.remove(id);
        if (catalog->value.is_empty()) m_surfaces.remove(context);
    }
    void unbind(Web::CompositorContextId context) override { m_surfaces.remove(context); }
    void shutdown() override { m_surfaces.clear(); }
    void present(Web::CompositorContextId context, Gfx::IntRect content, Gfx::IntRect, i32 id, double) override
    {
        aluminos_browser_v1_assert_owner_thread();
        auto surface = m_surfaces.find(context)->value.get(id).value();
        VERIFY(Gfx::IntRect({},surface->size()).contains(content));
        auto bitmap = MUST(Gfx::Bitmap::create(Gfx::BitmapFormat::BGRA8888, surface->size()));
        surface->read_into_bitmap(*bitmap);
        auto* retained = new NonnullRefPtr<Gfx::Bitmap>(move(bitmap));
        aluminos_browser_v1_present({ m_view,
            reinterpret_cast<uint8_t const*>((*retained)->scanline(content.y())) + content.x() * 4,
            static_cast<u32>(content.width()), static_cast<u32>(content.height()), (*retained)->pitch(),
            ALUMINOS_BROWSER_BGRA8888, ALUMINOS_BROWSER_PREMULTIPLIED, retained,
            [](void* value) { delete static_cast<NonnullRefPtr<Gfx::Bitmap>*>(value); } });
        release_buffer(context, id);
    }
private:
    u64 m_view;
    HashMap<Web::CompositorContextId, HashMap<i32, NonnullRefPtr<Gfx::PaintingSurface>>> m_surfaces;
};
class Frontend final : public ComponentService {
public:
    Frontend(NonnullRefPtr<Shared> shared, NonnullOwnPtr<NativeBrowser> app, Web::DevicePixelSize size, URL::URL url)
        : m_shared(move(shared)), m_app(move(app)), m_view(MUST(m_views.create(m_shared->view_id,size)))
    {
        m_view->on_title_change = [this](auto const& title) {
            publish_metadata();
            auto text=title.to_utf8();fprintf(stderr,"AluminOS: current-browser title=%.*s\n",static_cast<int>(text.bytes().size()),text.bytes().data());
        };
        m_view->on_url_change = [this](auto const&) { publish_metadata(); };
        m_view->on_loading_state_change = [this](bool) { publish_metadata(); };
        m_view->on_top_level_navigation_commit = [this] { publish_metadata(); };
        m_view->on_browser_history_traversal_complete = [this] { publish_metadata(); };
        auto& history_changed = m_view->traversable().on_session_history_changed;
        history_changed = [this, upstream = move(history_changed)] {
            if (upstream) upstream();
            publish_metadata();
        };
        m_view->set_has_system_focus(true);
        m_view->load(url);
        m_shared->views = &m_views;
        m_shared->ui_loop = Core::EventLoop::current_weak();
        m_shared->ready.store(true, AK::MemoryOrder::memory_order_release);
    }
    void shutdown() override
    {
        m_shared->stopping.store(true);
        m_shared->views = nullptr;
        m_view = nullptr;
        m_views.clear();
        m_app.clear();
    }
private:
    void publish_metadata()
    {
        if (m_shared->stopping.load()) return;
        auto snapshot = m_view->metadata();
        // Only copy owned values under this lock: no IPC, JS or rendering.
        MutexLocker lock(m_shared->metadata_mutex);
        m_shared->metadata = move(snapshot);
    }
    NonnullRefPtr<Shared> m_shared;
    OwnPtr<NativeBrowser> m_app;
    NativeBrowserViews m_views;
    NativeBrowserView* m_view;
};
struct Root {
    NonnullOwnPtr<Core::EventLoopManager> manager;
    OwnPtr<Core::EventLoop> loop;
    KernelHttpBackend http { create_kernel_http_backend() };
    NonnullRefPtr<Shared> shared { adopt_ref(*new Shared) };
    OwnPtr<NativeComponent> frontend;
    bool closed { false };
};
Root* root;
bool attempted;
bool dimensions(u32 width, u32 height) { return width && height && width <= INT_MAX && height <= INT_MAX; }
ErrorOr<URL::URL> parse_url(uint8_t const* bytes, size_t size)
{
    if (!bytes || !size || size > 8192) return Error::from_errno(EINVAL);
    auto parsed = URL::Parser::basic_parse(StringView(bytes,size));
    if (!parsed.has_value() || parsed->scheme() != "https"sv) return Error::from_errno(EINVAL);
    return parsed.release_value();
}
u32 post(Function<void(NativeBrowserView&)> command)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || root->closed || root->shared->stopping.load()) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto shared = root->shared;
    if (!shared->ready.load(AK::MemoryOrder::memory_order_acquire)) return ALUMINOS_BROWSER_ENTRY_QUEUE_FULL;
    if (shared->queued.load() >= 256) return ALUMINOS_BROWSER_ENTRY_QUEUE_FULL;
    auto loop = shared->ui_loop->take();
    if (!loop) return ALUMINOS_BROWSER_ENTRY_STATE;
    struct Credit {
        AK_ALLOC_WITH_KMALLOC;
        explicit Credit(NonnullRefPtr<Shared> value) : shared(move(value)) { }
        NonnullRefPtr<Shared> shared;
        ~Credit() { shared->queued.fetch_sub(1); }
    };
    shared->queued.fetch_add(1);
    auto credit = make<Credit>(shared);
    loop->deferred_invoke([shared, credit = move(credit), command = move(command)] {
        if (!shared->stopping.load() && shared->views) {
            if (auto* view = shared->views->find(shared->view_id)) command(*view);
        }
    });
    return 0;
}
}

extern "C" uint32_t aluminos_browser_entry_v1_start(uint8_t const* bytes, size_t length, u32 width, u32 height, u64 view)
{
    aluminos_browser_v1_assert_owner_thread();
    if (attempted) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto url = parse_url(bytes,length);
    if (url.is_error() || !view || !dimensions(width,height)) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    attempted = true;
    auto manager = AluminOS::create_kernel_browser_loop_manager();
    if (manager.is_error()) return ALUMINOS_BROWSER_ENTRY_ENGINE;
    Core::EventLoopManager::install(*manager.value());
    root = new Root { manager.release_value(), make<Core::EventLoop>() };
    root->shared->view_id = view;
    auto fonts = AluminOS::initialize_native_resources();
    if (fonts.is_error()) return ALUMINOS_BROWSER_ENTRY_RESOURCE;
    auto& catalog = Gfx::FontDatabase::the().install_system_font_provider(fonts.release_value());
    WebView::Process::set_native_factory(AluminOS::browser_service_factory(catalog,Core::EventLoop::current_weak(),
        []() -> ErrorOr<RefPtr<Gfx::SkiaBackendContext>> { return nullptr; },
        [view](u64) -> NonnullOwnPtr<AluminOS::NativePresentation> { return make<CpuPresentation>(view); },
        &root->http,Core::EventLoop::current_weak()));
    auto frontend = NativeComponent::start([shared = root->shared, size = Web::DevicePixelSize(width,height), url = url.release_value()]() mutable -> NativeComponent::InitResult {
        char name[] = "Ladybird", profile[] = "--profile-path=/native-profile/browser";
        char* argv[] = { name, profile };
        StringView args[] = { {name,sizeof(name)-1}, {profile,sizeof(profile)-1} };
        auto app = TRY(NativeBrowser::create({2,argv,{args,2}},Core::EventLoop::current()));
        return make<Frontend>(move(shared),move(app),size,move(url));
    },8*MiB);
    if (frontend.is_error()) return ALUMINOS_BROWSER_ENTRY_ENGINE;
    root->frontend = frontend.release_value();
    root->frontend->on_exit([](int status) { root->shared->stopping.store(true);fprintf(stderr,"AluminOS: current-browser frontend-exit=%d\n",status); });
    fprintf(stderr,"AluminOS: current-browser engine=51ef0d743ceca25863847f8cea208c1c6f7031ce network=kernel presentation=cpu\n");
    return 0;
}
extern "C" uint32_t aluminos_browser_entry_v1_pump(u32 count)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || root->closed || count > 64) return ALUMINOS_BROWSER_ENTRY_STATE;
    for (u32 i=0;i<count;++i) {
        if (aluminos_browser_v1_quit_requested() || root->shared->stopping.load()) return ALUMINOS_BROWSER_ENTRY_STATE;
        root->loop->pump();
    }
    return 0;
}
extern "C" uint32_t aluminos_browser_entry_v1_status() { aluminos_browser_v1_assert_owner_thread();return root && !root->closed && !root->shared->stopping.load() ? 0 : ALUMINOS_BROWSER_ENTRY_STATE; }
extern "C" uint32_t aluminos_browser_entry_v1_navigate(uint8_t const* bytes,size_t length)
{
    auto url=parse_url(bytes,length);if(url.is_error())return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    return post([url=url.release_value()](auto& view) {view.load(url);});
}
extern "C" uint32_t aluminos_browser_entry_v1_resize(u32 width,u32 height)
{
    if(!dimensions(width,height))return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    return post([width,height](auto& view) {view.resize({width,height});});
}
extern "C" uint32_t aluminos_browser_entry_v1_close()
{
    aluminos_browser_v1_assert_owner_thread();
    if(!root || root->closed)return ALUMINOS_BROWSER_ENTRY_STATE;
    root->closed=true;root->shared->stopping.store(true);root->frontend->request_stop();
    bool expired=false;
    auto timeout=Core::Timer::create_single_shot(AK::Duration::from_seconds(5),[&] {expired=true;});
    timeout->start();
    while(!root->frontend->finished() && !expired)root->loop->pump();
    if(expired)return ALUMINOS_BROWSER_ENTRY_ASYNC_ERROR;
    auto result=root->frontend->join(AK::Duration::from_seconds(2));
    WebView::Process::set_native_factory({});
    return result.is_error() || result.value()!=0 ? ALUMINOS_BROWSER_ENTRY_ASYNC_ERROR : 0;
}
extern "C" uint32_t aluminos_browser_entry_v1_key(u32 down,u32 key,u32 modifiers,u32 scalar,u32 repeat)
{
    if(down>1 || repeat>1 || modifiers>31 || scalar>0x10ffff || (scalar>=0xd800 && scalar<=0xdfff))return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    switch(key) {
#define __ENUMERATE_KEY_CODE(name, text, value) case value: break;
        ENUMERATE_KEY_CODES
#undef __ENUMERATE_KEY_CODE
        default:return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    }
    Web::KeyEvent event { .type=down?Web::KeyEvent::Type::KeyDown:Web::KeyEvent::Type::KeyUp,
        .key=static_cast<Web::UIEvents::KeyCode>(key), .modifiers=static_cast<Web::UIEvents::KeyModifier>(modifiers),
        .code_point=scalar,.repeat=bool(repeat),.should_insert_text=down && scalar!=0 };
    return post([event=move(event)](auto& view) mutable {view.enqueue_input_event(move(event));});
}
extern "C" uint32_t aluminos_browser_entry_v1_pointer(u32 kind,i32 x,i32 y,u32 button,u32 buttons,u32 modifiers,i32 dx,i32 dy)
{
    if(kind>5 || button>16 || (button && (button&(button-1))) || buttons>31 || modifiers>31)return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    Web::MouseEvent::Type type=Web::MouseEvent::Type::MouseMove;
    switch(kind) {
        case 0:case 5:type=Web::MouseEvent::Type::MouseDown;break;
        case 1:type=Web::MouseEvent::Type::MouseUp;break;
        case 3:type=Web::MouseEvent::Type::MouseLeave;break;
        case 4:type=Web::MouseEvent::Type::MouseWheel;break;
    }
    Web::MouseEvent event { .type=type,.position={x,y},.screen_position={x,y},
        .button=static_cast<Web::UIEvents::MouseButton>(button),.buttons=static_cast<Web::UIEvents::MouseButton>(buttons),
        .modifiers=static_cast<Web::UIEvents::KeyModifier>(modifiers),.wheel_delta_x=double(dx),.wheel_delta_y=double(dy),
        .wheel_tick_120ths_x=Web::wheel_tick_120ths_from_pixel_delta(dx,Web::WheelDeltaPrecision::Discrete),
        .wheel_tick_120ths_y=Web::wheel_tick_120ths_from_pixel_delta(dy,Web::WheelDeltaPrecision::Discrete),.click_count=kind==5?2:1 };
    return post([event=move(event)](auto& view) mutable {view.enqueue_input_event(move(event));});
}
extern "C" uint32_t aluminos_browser_entry_v1_interaction_focus(u32 active)
{
    if(active>1)return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    return post([active](auto& view) {view.set_has_system_focus(bool(active));});
}
// The current upstream frontend's asynchronous editor protocol still needs an
// adapter to the OS Interaction service. Do not report an empty editor as success.
extern "C" uint32_t aluminos_browser_entry_v1_interaction_snapshot(AluminosInteractionFrontendState*) {return ALUMINOS_INTERACTION_UNSUPPORTED_EDITOR;}
extern "C" uint32_t aluminos_browser_entry_v1_interaction_key(AluminosInteractionKeyEvent) {return ALUMINOS_INTERACTION_PASSTHROUGH;}

namespace AluminOSShell {
ViewMetadata view_metadata(u64 view)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || root->closed || root->shared->stopping.load() || view != root->shared->view_id) return {};
    MutexLocker lock(root->shared->metadata_mutex);
    return root->shared->metadata;
}
u32 navigate_history(u64 view, int delta)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || view != root->shared->view_id) return ALUMINOS_BROWSER_ENTRY_STATE;
    if (delta < -1 || delta > 1) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    return post([delta](auto& frontend) {
        if (delta) frontend.traverse_the_history_by_delta(delta);
        else frontend.reload();
    });
}
}
