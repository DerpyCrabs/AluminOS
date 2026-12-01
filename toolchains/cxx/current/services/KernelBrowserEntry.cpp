#include "NativeDiagnostic.h"
#include <LibGC/BlockAllocator.h>
// SPDX-License-Identifier: MIT
// Current upstream frontend hosted by BrowserOwner. Desktop presentation uses
// the dedicated GPU owner; CPU integration exercises the same service boundary.
#include "NativeBrowser.h"
#include "NativeBrowserViews.h"
#include "NativeShellDocuments.h"
#include "NativeInputEvents.h"
#include "BrowserServices.h"
#include "KernelHttpBackend.h"
#include "OwnerHttpBackend.h"
#include "NativePlaybackStream.h"
extern "C" uint32_t aluminos_speedometer_requested();
extern "C" int aluminos_thread_v1_creation_home(size_t,size_t*);
#ifdef ALUMINOS_CURRENT_DESKTOP
extern "C" bool aluminos_gpu_v1_available();
#include "KernelGpuRenderer.h"
#include <pthread.h>
#include <aluminos/compositor-loop-v1.h>
extern "C" int aluminos_thread_v1_current_home(size_t*);
#endif
#include "NativeDisplayLayout.h"
#include <aluminos/display-v1.h>
#include <aluminos/shell-state-v1.h>
// Layout captures belong to every presentation backend, including virtio scanout.
extern "C" u64 aluminos_shell_frame_v1_capture(u64,u32,u32);
extern "C" void aluminos_shell_frame_v1_release(u64);
extern "C" u32 aluminos_shell_fullscreen_state_v1(u64);
extern "C" u32 aluminos_shell_fullscreen_v1(u64,u32);
extern "C" u64 aluminos_ux_trace_v1_revision();
extern "C" u64 aluminos_shell_frame_v1_enter(u64);
#include "NativeResources.h"
#include "../runtime/BrowserEventLoop.h"
#include <aluminos/browser-entry-v1.h>
#include <AK/Atomic.h>
#include <AK/HashTable.h>
#include <AK/Time.h>
#include <AK/Mutex.h>
#include "../../../../personality/browser-shell/Embedding.h"
#include <AK/AtomicRefCounted.h>
#include <AK/ScopeGuard.h>
#include <LibCore/EventLoop.h>
#include <LibCore/EventLoopImplementation.h>
#include <LibCore/Timer.h>
#include <LibGfx/Bitmap.h>
#include <LibGfx/Font/FontDatabase.h>
#include <LibWeb/DOM/Event.h>
#include <LibWeb/HTML/Window.h>
#include <LibJS/Runtime/VM.h>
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
    struct RequestProfile { u64 view; AluminOSShell::ViewProfile descriptor; };
    HashMap<u64, RequestProfile> request_profiles; // Protected by metadata_mutex.
    HashMap<u64, AluminOSShell::ViewMetadata> metadata;
    HashMap<u64, bool> fullscreen_requests; // UI producer, compositor-owner consumer; same mutex.
};
class CpuPresentation final : public NativePresentation {
public:
    CpuPresentation(u64 view, NonnullRefPtr<Core::WeakEventLoopReference> owner) : m_view(view), m_owner(move(owner)) { }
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
    void present(Web::CompositorContextId context, Gfx::IntRect content, Gfx::IntRect damage, i32 id, double scale) override
    {
        present_with_capture(context,content,damage,id,scale,{});
    }
    void present_with_capture(Web::CompositorContextId context, Gfx::IntRect content,
        Gfx::IntRect, i32 id, double, RefPtr<NativeFrameCapture> capture) override
    {
        auto surface = m_surfaces.find(context)->value.get(id).value();
        // The compositor supplies a document-space viewport, but rasterizes
        // that viewport at the surface origin. Scrolling changes the former,
        // not the offset from which the software presenter reads its pixels.
        content = Gfx::IntRect({}, content.size());
        VERIFY(Gfx::IntRect({},surface->size()).contains(content));
        auto bitmap = MUST(Gfx::Bitmap::create(Gfx::BitmapFormat::BGRA8888, surface->size()));
        surface->read_into_bitmap(*bitmap);
        // Copy on the compositor owner, then hand immutable pixels and the
        // retained layout capture to the OS owner for scanout publication.
        if (auto loop = m_owner->take()) loop->deferred_invoke([view=m_view,content,bitmap=move(bitmap),capture=move(capture)]() mutable {
            aluminos_browser_v1_assert_owner_thread();
            auto previous = aluminos_shell_frame_v1_enter(capture ? capture->id : 0);
            ScopeGuard restore = [&] { aluminos_shell_frame_v1_enter(previous); };
            auto* retained = new NonnullRefPtr<Gfx::Bitmap>(move(bitmap));
            aluminos_browser_v1_present({ capture ? capture->view : view,
                reinterpret_cast<uint8_t const*>((*retained)->scanline(content.y())) + content.x() * 4,
                static_cast<u32>(content.width()), static_cast<u32>(content.height()), (*retained)->pitch(),
                ALUMINOS_BROWSER_BGRA8888, ALUMINOS_BROWSER_PREMULTIPLIED, retained,
                [](void* value) { delete static_cast<NonnullRefPtr<Gfx::Bitmap>*>(value); } });
        });
        release_buffer(context,id);
    }
private:
    u64 m_view;
    NonnullRefPtr<Core::WeakEventLoopReference> m_owner;
    HashMap<Web::CompositorContextId, HashMap<i32, NonnullRefPtr<Gfx::PaintingSurface>>> m_surfaces;
};
void observe_metadata(NonnullRefPtr<Shared> shared, NativeBrowserView& view, u64 id)
{
    auto publish = [shared, &view, id] {
        if (shared->stopping.load()) return;
        auto snapshot = view.metadata();
        MutexLocker lock(shared->metadata_mutex);
        shared->metadata.set(id,move(snapshot));
    };
    view.on_title_change = [publish](auto const& title) {
        publish();
        auto text=title.to_utf8();AluminOS::native_diagnostic("AluminOS: current-browser title=%.*s\n",static_cast<int>(text.bytes().size()),text.bytes().data());
    };
    view.on_url_change = [publish](auto const&) { publish(); };
    view.on_loading_state_change = [publish, id, &view, started = Optional<MonotonicTime> {}](bool loading) mutable {
        auto now = MonotonicTime::now();
        if (loading && !started.has_value()) {
            started = now;
            AluminOS::native_diagnostic("AluminOS: browser view=%llu loading-started monotonic_ms=%lld\n",
                static_cast<unsigned long long>(id), static_cast<long long>(now.milliseconds()));
        } else if (!loading && started.has_value()) {
            auto elapsed_ms = (now - *started).to_milliseconds();
            started.clear();
            if (aluminos_speedometer_requested()) {
                view.run_javascript(MUST(String::from_utf8(R"JS(
                    if (location.href === 'https://aluminos.test/speedometer/' && !document.getElementById('aluminos-result-observer')) {
                        const observer = document.createElement('script');
                        observer.id = 'aluminos-result-observer';
                        observer.src = '/qualification-observer.js';
                        document.head.appendChild(observer);
                    }
                )JS"sv)));
            }
            AluminOS::native_diagnostic("AluminOS: browser view=%llu loading-finished elapsed_ms=%lld\n",
                static_cast<unsigned long long>(id), static_cast<long long>(elapsed_ms));
        }
        publish();
    };
    view.on_top_level_navigation_commit = [publish, id] {
        AluminOS::native_diagnostic("AluminOS: browser view=%llu navigation-committed monotonic_ms=%lld\n",
            static_cast<unsigned long long>(id), static_cast<long long>(MonotonicTime::now().milliseconds()));
        publish();
    };
    view.on_browser_history_traversal_complete = [publish] { publish(); };
    auto fullscreen = [shared,id](bool enabled) {
        if (shared->stopping.load()) return;
        MutexLocker lock(shared->metadata_mutex);
        shared->fullscreen_requests.set(id,enabled);
    };
    view.on_fullscreen_window = [fullscreen] { fullscreen(true); };
    view.on_exit_fullscreen_window = [fullscreen] { fullscreen(false); };
    auto& history_changed = view.traversable().on_session_history_changed;
    history_changed = [publish, upstream = move(history_changed)] {
        if (upstream) upstream();
        publish();
    };
}
class Frontend final : public ComponentService {
public:
    Frontend(NonnullRefPtr<Shared> shared, NonnullOwnPtr<NativeBrowser> app)
        : m_shared(move(shared)), m_app(move(app)), m_views(m_shared->view_id)
    {
        m_shared->views = &m_views;
        m_shared->ui_loop = Core::EventLoop::current_weak();
        m_shared->ready.store(true, AK::MemoryOrder::memory_order_release);
    }
    void shutdown() override
    {
        m_shared->stopping.store(true);
        m_shared->views = nullptr;
        native_diagnostic("AluminOS: shutdown releasing browser views\n");
        m_views.clear();
        native_diagnostic("AluminOS: shutdown releasing browser application\n");
        m_app.clear();
        native_diagnostic("AluminOS: shutdown released browser application\n");
    }
private:
    NonnullRefPtr<Shared> m_shared;
    OwnPtr<NativeBrowser> m_app;
    NativeBrowserViews m_views;
};
struct Root {
    NonnullOwnPtr<Core::EventLoopManager> manager;
    OwnPtr<Core::EventLoop> loop;
    KernelHttpBackend http { create_kernel_http_backend() };
    NonnullRefPtr<Shared> shared { adopt_ref(*new Shared) };
    OwnPtr<NativeComponent> frontend;
    OwnPtr<NativeComponent> cpu_services;
    Atomic<bool> cpu_ready { false };
    RefPtr<Core::WeakEventLoopReference> cpu_loop;
    NativeHttpBackend* cpu_http { nullptr };
    NativeShellDocuments documents;
    struct DocumentGrant { AluminOSShell::InstallBindings installer; URL::URL url; };
    HashMap<u64, DocumentGrant> shell_installers;
    u64 last_view { 0 };
    HashMap<u64, Web::DevicePixelSize> sizes;
    HashTable<u64> pending_configures;
    HashTable<u64> hidden_views;
    HashMap<u64, NonnullRefPtr<NativeRetirement>> retirements;
#ifdef ALUMINOS_CURRENT_DESKTOP
    pthread_t gpu_thread {};
    bool gpu_started { false };
    Atomic<bool> gpu_finished { false }, network_ready { false };
    OwnPtr<NativeComponent> network;
    RefPtr<Core::WeakEventLoopReference> network_loop;
    NativeHttpBackend* network_http { nullptr };
#endif
    Optional<u64> display_revision;
    Vector<AluminosDisplayOutput> display_outputs;
    HashMap<u64, Gfx::IntRect> display_windows;
    bool closed { false };
};
Root* root;
bool attempted;
NonnullRefPtr<NativeFrameCapture> capture_frame(u64 view, u32 width, u32 height)
{
    aluminos_browser_v1_assert_owner_thread();
    return NativeFrameCapture::adopt(aluminos_shell_frame_v1_capture(view,width,height),
        view,aluminos_ux_trace_v1_revision(),width,height,aluminos_shell_frame_v1_release);
}
bool wait_for(Function<bool()> predicate, AK::Duration bound)
{
    bool expired = false;
    auto deadline = Core::Timer::create_single_shot(bound,[&] { expired = true; });
    auto poll = Core::Timer::create_repeating(AK::Duration::from_milliseconds(1),[] { });
    deadline->start(); poll->start();
    while (!predicate() && !expired) root->loop->pump();
    deadline->stop(); poll->stop();
    return predicate();
}
#ifdef ALUMINOS_CURRENT_DESKTOP
void* compositor_main(void*)
{
    aluminos_compositor_v1_enter();
    while (aluminos_compositor_v1_tick() != 2) { }
    root->gpu_finished.store(true, AK::MemoryOrder::memory_order_release);
    return nullptr;
}
class Network final : public ComponentService {
public:
    explicit Network(NonnullOwnPtr<OwnerHttpBackend> value) : backend(move(value)) { }
    void shutdown() override { backend.clear(); }
    OwnPtr<OwnerHttpBackend> backend;
};
// Frontend services must be joined before this function: their presentation
// objects own GPU callbacks, and the HTTP proxy can still serve WebContent.
ErrorOr<void> stop_gpu_services()
{
    bool failed = false;
    if (root->network) {
        root->network->request_stop();
        if (!wait_for([] { return root->network->finished(); },AK::Duration::from_seconds(5)))
            return Error::from_errno(ETIMEDOUT);
        auto result = root->network->join(AK::Duration::from_seconds(2));
        if (result.is_error()) return result.release_error();
        failed = result.value() != 0;
        root->network.clear();
        root->network_http = nullptr;
        root->network_loop.clear();
    }
    if (root->gpu_started) {
        aluminos_compositor_v1_request_stop();
        if (!wait_for([] { return root->gpu_finished.load(AK::MemoryOrder::memory_order_acquire); },AK::Duration::from_seconds(10)))
            return Error::from_errno(ETIMEDOUT);
        auto result = pthread_join(root->gpu_thread,nullptr);
        if (result) return Error::from_errno(result);
        root->gpu_started = false;
    }
    if (failed) return Error::from_errno(EIO);
    return {};
}
ErrorOr<void> start_gpu_services(Gfx::SystemFontProvider& fonts)
{
    auto os_loop = Core::EventLoop::current_weak();
    pthread_attr_t attributes;
    auto status = pthread_attr_init(&attributes);
    if (status) return Error::from_errno(status);
    ScopeGuard destroy_attributes = [&] { VERIFY(pthread_attr_destroy(&attributes) == 0); };
    status = pthread_attr_setstacksize(&attributes,8*MiB);
    if (status) return Error::from_errno(status);
    {
        // Device service inherits its admitted owner's home; general browser
        // workers retain the default distribution across independent CPUs.
        size_t home, previous;
        status = aluminos_thread_v1_current_home(&home);
        if (status) return Error::from_errno(status);
        status = aluminos_thread_v1_creation_home(home,&previous);
        if (status) return Error::from_errno(status);
        ScopeGuard restore_creation = [&] {
            size_t discarded;
            VERIFY(aluminos_thread_v1_creation_home(previous,&discarded) == 0);
        };
        status = pthread_create(&root->gpu_thread,&attributes,compositor_main,nullptr);
        if (status) return Error::from_errno(status);
    }
    root->gpu_started = true;
    if (!wait_for([] { return kernel_gpu_renderer_owner() || root->gpu_finished.load(); }, AK::Duration::from_seconds(30)))
        return Error::from_errno(ETIMEDOUT);
    auto gpu = kernel_gpu_renderer_owner();
    if (!gpu) return Error::from_errno(EIO);
    root->network = TRY(NativeComponent::start([os_loop]() -> NativeComponent::InitResult {
        auto service = make<Network>(TRY(OwnerHttpBackend::create(os_loop,root->http)));
        root->network_http = service->backend.ptr();
        root->network_loop = Core::EventLoop::current_weak();
        root->network_ready.store(true, AK::MemoryOrder::memory_order_release);
        return service;
    },2*MiB));
    if (!wait_for([] { return root->network_ready.load(AK::MemoryOrder::memory_order_acquire) || root->network->finished(); }, AK::Duration::from_seconds(5)))
        return Error::from_errno(ETIMEDOUT);
    if (!root->network_ready.load()) return Error::from_errno(EIO);
    WebView::Process::set_native_factory(browser_service_factory(fonts,*gpu,
        []() -> ErrorOr<RefPtr<Gfx::SkiaBackendContext>> { return kernel_gpu_renderer_backend(); },
        kernel_gpu_renderer_presentation, root->network_http, root->network_loop, os_loop));
    return {};
}
#endif
class CpuServices final : public ComponentService {
public:
    explicit CpuServices(NonnullOwnPtr<OwnerHttpBackend> value) : backend(move(value)) { }
    void shutdown() override { backend.clear(); }
    OwnPtr<OwnerHttpBackend> backend;
};
ErrorOr<void> stop_desktop_services()
{
#ifdef ALUMINOS_CURRENT_DESKTOP
    if (aluminos_gpu_v1_available()) return stop_gpu_services();
#endif
    if (!root->cpu_services) return {};
    root->cpu_services->request_stop();
    if (!wait_for([] { return root->cpu_services->finished(); },AK::Duration::from_seconds(5)))
        return Error::from_errno(ETIMEDOUT);
    auto result = TRY(root->cpu_services->join(AK::Duration::from_seconds(2)));
    root->cpu_services.clear(); root->cpu_loop.clear(); root->cpu_http = nullptr;
    if (result) return Error::from_errno(EIO);
    return {};
}
ErrorOr<void> start_desktop_services(Gfx::SystemFontProvider& fonts)
{
#ifdef ALUMINOS_CURRENT_DESKTOP
    if (aluminos_gpu_v1_available()) return start_gpu_services(fonts);
#endif
    auto os_loop = Core::EventLoop::current_weak();
    root->cpu_services = TRY(NativeComponent::start([os_loop]() -> NativeComponent::InitResult {
        auto service = make<CpuServices>(TRY(OwnerHttpBackend::create(os_loop,root->http)));
        root->cpu_http = service->backend.ptr();
        root->cpu_loop = Core::EventLoop::current_weak();
        root->cpu_ready.store(true,AK::MemoryOrder::memory_order_release);
        return service;
    },8*MiB));
    if (!wait_for([] { return root->cpu_ready.load(AK::MemoryOrder::memory_order_acquire) || root->cpu_services->finished(); },AK::Duration::from_seconds(5))
        || !root->cpu_ready.load()) return Error::from_errno(EIO);
    WebView::Process::set_native_factory(browser_service_factory(fonts,*root->cpu_loop,
        []() -> ErrorOr<RefPtr<Gfx::SkiaBackendContext>> { return nullptr; },
        [os_loop](u64 view) -> NonnullOwnPtr<NativePresentation> { return make<CpuPresentation>(view,os_loop); },
        root->cpu_http,root->cpu_loop,os_loop));
    return {};
}
bool dimensions(u32 width, u32 height) { return width && height && width <= INT_MAX && height <= INT_MAX; }
ErrorOr<URL::URL> parse_url(uint8_t const* bytes, size_t size)
{
    if (!bytes || !size || size > 8192) return Error::from_errno(EINVAL);
    auto parsed = URL::Parser::basic_parse(StringView(bytes,size));
    if (!parsed.has_value() || parsed->scheme() != "https"sv) return Error::from_errno(EINVAL);
    return parsed.release_value();
}
u32 post_views(Function<void(NativeBrowserViews&)> command)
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
        if (!shared->stopping.load() && shared->views) command(*shared->views);
    });
    return 0;
}
void synchronize_displays()
{
    auto snapshot = aluminos_shell_snapshot_v1();
    if (root->display_revision == snapshot.revision) return;
    Vector<AluminosDisplayOutput> outputs;
    WebView::ViewImplementation::ScreenRects screens;
    for (u32 i = 0; i < snapshot.output_count; ++i) {
        auto output = aluminos_shell_display_v1(i);
        if (!output.width || !output.height || output.width > INT_MAX || output.height > INT_MAX) return;
        outputs.append(output);
        screens.rects.append({ output.x, output.y, static_cast<int>(output.width), static_cast<int>(output.height) });
        // The current ABI exposes output bounds, not reserved work areas.
        screens.available_rects.append(screens.rects.last());
    }
    if (outputs.is_empty()) return;
    bool topology_changed = outputs.size() != root->display_outputs.size();
    if (!topology_changed) for (size_t i = 0; i < outputs.size(); ++i) {
        auto const& a = outputs[i]; auto const& b = root->display_outputs[i];
        if (a.id != b.id || a.x != b.x || a.y != b.y || a.width != b.width || a.height != b.height || a.refresh_millihz != b.refresh_millihz) topology_changed = true;
    }
    HashMap<u64, Gfx::IntRect> windows;
    Vector<ShellWindow> changed;
    for (u32 i = 0; i < snapshot.count; ++i) {
        auto window = aluminos_shell_window_v1(i);
        if (!window.view || window.closing || !root->sizes.contains(window.view)) continue;
        Gfx::IntRect bounds { window.x, window.y, static_cast<int>(window.width), static_cast<int>(window.height) };
        windows.set(window.view, bounds);
        auto previous = root->display_windows.get(window.view);
        if (topology_changed || !previous.has_value() || previous.value() != bounds) changed.append(window);
    }
    if (!changed.is_empty()) {
        auto status = post_views([changed = move(changed), outputs, screens = move(screens), topology_changed](auto& views) mutable {
            Vector<Gfx::IntRect> rectangles;
            for (auto const& output : outputs) rectangles.append({output.x, output.y, static_cast<int>(output.width), static_cast<int>(output.height)});
            for (auto const& window : changed) {
                auto* view = views.find(window.view);
                if (!view || !view->displayed()) continue;
                Gfx::IntRect bounds { window.x, window.y, static_cast<int>(window.width), static_cast<int>(window.height) };
                Optional<size_t> current;
                for (size_t i = 0; i < outputs.size(); ++i) if (view->display_id() == outputs[i].id) current = i;
                auto selected = display_for_window(rectangles.span(), bounds, current);
                auto const& output = outputs[selected];
                view->set_window_position(bounds.location());
                view->set_window_size(bounds.size());
                // Unknown firmware rates retain the engine's scheduling policy;
                // never label a guessed rate as a measured display mode.
                double rate = output.refresh_millihz ? output.refresh_millihz / 1000.0 : view->maximum_frames_per_second();
                if (topology_changed || view->display_id() != output.id || view->maximum_frames_per_second() != rate) {
                    screens.main_screen_index = selected;
                    MUST(view->configure_display(screens, output.id, rate));
                    AluminOS::native_diagnostic( "AluminOS: current-browser display view=%llu output=%llu refresh-millihz=%u\n",
                        static_cast<unsigned long long>(window.view), static_cast<unsigned long long>(output.id), output.refresh_millihz);
                }
            }
        });
        if (status) return; // Retry the latest snapshot after queue backpressure.
    }
    root->display_revision = snapshot.revision;
    root->display_outputs = move(outputs);
    root->display_windows = move(windows);
}
u32 post_view(u64 id, Function<void(NativeBrowserView&)> command)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || !root->sizes.contains(id)) return ALUMINOS_BROWSER_ENTRY_STATE;
    return post_views([id, command = move(command)](auto& views) {
        if (auto* view = views.find(id)) command(*view);
    });
}
u32 post(Function<void(NativeBrowserView&)> command)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root) return ALUMINOS_BROWSER_ENTRY_STATE;
    return post_view(root->shared->view_id,move(command));
}
void install_shell_document(JS::Realm& realm, JS::Object& global, u64 view)
{
    aluminos_browser_v1_assert_owner_thread();
    auto installer = root->shell_installers.get(view);
    if (!installer.has_value() || root->closed || root->shared->stopping.load()) return;
    MUST(root->documents.bind(view,global,installer.value().url));
    installer.value().installer(realm,global,view);
}
}

extern "C" uint32_t aluminos_desktop_runtime_v1_start(u32 width, u32 height, u64 view)
{
    aluminos_browser_v1_assert_owner_thread();
    if (attempted) return ALUMINOS_BROWSER_ENTRY_STATE;
    if (!view || !dimensions(width,height)) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    attempted = true;
    static AluminOS::NativeAudioBackend const audio_backend {
        aluminos_hda_v1_home, aluminos_thread_v1_creation_home,
        aluminos_hda_v1_open, aluminos_hda_v1_begin, aluminos_hda_v1_clock,
        aluminos_hda_v1_submit, aluminos_hda_v1_set_level, aluminos_hda_v1_end, aluminos_hda_v1_close, true, 0
    };
    static AluminOS::NativeAudioBackend const usb_audio_backend {
        aluminos_usb_audio_v1_home, aluminos_thread_v1_creation_home,
        aluminos_usb_audio_v1_open, aluminos_usb_audio_v1_begin, aluminos_usb_audio_v1_clock,
        // Supported QEMU usb-audio profile: 32 packets of stereo S16 at 48kHz.
        // The runner pins buffer=6144; this is not a USB-wide latency guarantee.
        aluminos_usb_audio_v1_submit, aluminos_usb_audio_v1_set_level, aluminos_usb_audio_v1_end, aluminos_usb_audio_v1_close, true, 1536
    };
    static AluminOS::NativeAudioBackend const virtio_audio_backend {
        aluminos_virtio_audio_v1_home, aluminos_thread_v1_creation_home,
        aluminos_virtio_audio_v1_open, aluminos_virtio_audio_v1_begin, aluminos_virtio_audio_v1_clock,
        aluminos_virtio_audio_v1_submit, aluminos_virtio_audio_v1_set_level, aluminos_virtio_audio_v1_end, aluminos_virtio_audio_v1_close, true, 0
    };
    AluminOS::install_native_audio_backend(&audio_backend, &usb_audio_backend, &virtio_audio_backend, aluminos_audio_controls_requested() != 0);
    auto manager = AluminOS::create_kernel_browser_loop_manager();
    if (manager.is_error()) return ALUMINOS_BROWSER_ENTRY_ENGINE;
    Core::EventLoopManager::install(*manager.value());
    root = new Root { manager.release_value(), make<Core::EventLoop>() };
    root->shared->view_id = view;
    root->http.set_observer([shared = root->shared](u64 page, u64 request, URL::URL const& url) -> KernelHttpBackend::Observation {
        Optional<Shared::RequestProfile> route;
        {
            MutexLocker lock(shared->metadata_mutex);
            route = shared->request_profiles.get(page);
        }
        if (!route.has_value()) return {};
        auto const& profile = route->descriptor;
        if (profile.request_started) profile.request_started(route->view, request, url);
        return { route->view, profile.request_finished };
    });
    root->last_view = view;
    root->sizes.set(view,{width,height});
    auto fonts = AluminOS::initialize_native_resources();
    if (fonts.is_error()) { root->closed = true; return ALUMINOS_BROWSER_ENTRY_RESOURCE; }
    auto& catalog = Gfx::FontDatabase::the().install_system_font_provider(fonts.release_value());
    if (auto status = start_desktop_services(catalog); status.is_error()) {
        root->closed = true;
        auto cleanup = stop_desktop_services();
        return cleanup.is_error() ? ALUMINOS_BROWSER_ENTRY_ASYNC_ERROR : ALUMINOS_BROWSER_ENTRY_ENGINE;
    }
    auto frontend = NativeComponent::start([shared = root->shared]() mutable -> NativeComponent::InitResult {
        char name[] = "Ladybird";
        auto* profile_root = getenv("ALUMINOS_PROFILE_ROOT");
        auto profile = ByteString::formatted("--profile-path={}/browser", profile_root ? profile_root : "/native-profile");
        char* argv[] = { name, const_cast<char*>(profile.characters()) };
        StringView args[] = { {name,sizeof(name)-1}, profile.view() };
        auto app = TRY(NativeBrowser::create({2,argv,{args,2}},Core::EventLoop::current()));
        return make<Frontend>(move(shared),move(app));
    },8*MiB);
    if (frontend.is_error()) {
        root->closed = true;
        WebView::Process::set_native_factory({});
        if (stop_desktop_services().is_error()) return ALUMINOS_BROWSER_ENTRY_ASYNC_ERROR;
        return ALUMINOS_BROWSER_ENTRY_ENGINE;
    }
    root->frontend = frontend.release_value();
    root->frontend->on_exit([](int status) { root->shared->stopping.store(true);AluminOS::native_diagnostic("AluminOS: current-browser frontend-exit=%d\n",status); });
    // The OS starts its shell immediately after this entry returns. Publish a
    // usable UI command target first; the wait keeps hosted WebContent alive.
    if (!wait_for([] { return root->shared->ready.load(AK::MemoryOrder::memory_order_acquire) || root->frontend->finished(); },AK::Duration::from_seconds(5))
        || !root->shared->ready.load(AK::MemoryOrder::memory_order_acquire)) {
        auto stopped = aluminos_browser_entry_v1_close();
        return stopped ? ALUMINOS_BROWSER_ENTRY_ASYNC_ERROR : ALUMINOS_BROWSER_ENTRY_ENGINE;
    }
#ifdef ALUMINOS_CURRENT_DESKTOP
    if (aluminos_gpu_v1_available())
        AluminOS::native_diagnostic("AluminOS: current-browser engine=51ef0d743ceca25863847f8cea208c1c6f7031ce network=kernel presentation=gpu web-owner=os\n");
    else
#endif
    AluminOS::native_diagnostic("AluminOS: current-browser engine=51ef0d743ceca25863847f8cea208c1c6f7031ce network=kernel presentation=cpu web-owner=os\n");
    return 0;
}
extern "C" uint32_t aluminos_primary_browser_v1_open(uint8_t const* bytes, size_t length)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || root->closed) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto url = parse_url(bytes, length);
    if (url.is_error()) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    auto id = root->shared->view_id;
    auto size = root->sizes.get(id);
    if (!size.has_value()) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto capture = capture_frame(id, size->width().value(), size->height().value());
    return post_views([shared = root->shared, id, size = *size, url = url.release_value(), capture = move(capture)](auto& views) mutable {
        auto created = views.create(id, size);
        if (created.is_error()) {
            AluminOS::native_diagnostic("AluminOS: primary browser window creation failed\n");
            return;
        }
        auto* view = created.release_value();
        observe_metadata(shared, *view, id);
        if (view->configure_frame(move(capture)).is_error()) return;
        view->set_has_system_focus(true);
        view->load(url);
    });
}

extern "C" uint32_t aluminos_browser_entry_v1_start(uint8_t const* bytes, size_t length, u32 width, u32 height, u64 view)
{
    if (parse_url(bytes, length).is_error()) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    auto result = aluminos_desktop_runtime_v1_start(width, height, view);
    return result ? result : aluminos_primary_browser_v1_open(bytes, length);
}
extern "C" uint32_t aluminos_browser_entry_v1_pump(u32 count)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || root->closed || count > 64) return ALUMINOS_BROWSER_ENTRY_STATE;
    for (u32 i=0;i<count;++i) {
        if (aluminos_browser_v1_quit_requested() || root->shared->stopping.load()) return ALUMINOS_BROWSER_ENTRY_STATE;
        synchronize_displays();
        HashMap<u64,bool> fullscreen;
        { MutexLocker lock(root->shared->metadata_mutex);fullscreen = move(root->shared->fullscreen_requests); }
        for (auto const& request : fullscreen) {
            if (!root->sizes.contains(request.key) || root->hidden_views.contains(request.key)) continue;
            if (!aluminos_shell_fullscreen_v1(request.key,request.value)) {
                MutexLocker lock(root->shared->metadata_mutex);
                // Keep an unadmitted request, but never overwrite a newer UI request.
                if (!root->shared->fullscreen_requests.contains(request.key)) root->shared->fullscreen_requests.set(request.key,request.value);
            }
        }
        // Configure notifications have no rejection return. Retain one per
        // window until admitted, and capture the latest accepted OS layout.
        Vector<u64> admitted;
        for (auto id : root->pending_configures) {
            auto size = root->sizes.get(id);
            if (!size.has_value() || !aluminos_shell_v1_resize(id,static_cast<int>(size->width()),static_cast<int>(size->height()))) admitted.append(id);
        }
        for (auto id : admitted) root->pending_configures.remove(id);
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
extern "C" u32 aluminos_shell_v1_resize(u64 id,u32 width,u32 height)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || root->closed || !root->sizes.contains(id) || root->hidden_views.contains(id)) return ALUMINOS_BROWSER_ENTRY_STATE;
    if(!dimensions(width,height))return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    auto mode = aluminos_shell_fullscreen_state_v1(id) ? Web::ViewportIsFullscreen::Yes : Web::ViewportIsFullscreen::No;
    auto status = post_view(id,[capture = capture_frame(id,width,height),mode](auto& view) {
        MUST(view.configure_frame(capture,mode));
    });

    if (!status) root->sizes.set(id,{width,height});
    return status == ALUMINOS_BROWSER_ENTRY_QUEUE_FULL ? ALUMINOS_INTERACTION_BUSY : status;
}
extern "C" u32 aluminos_browser_entry_v1_resize(u32 width,u32 height)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto status = aluminos_shell_v1_resize(root->shared->view_id,width,height);
    return status == ALUMINOS_INTERACTION_BUSY ? ALUMINOS_BROWSER_ENTRY_QUEUE_FULL : status;
}
extern "C" void aluminos_shell_v1_configure_ready(u64 id)
{
    aluminos_browser_v1_assert_owner_thread();
    if (root && !root->closed && root->sizes.contains(id) && !root->hidden_views.contains(id)) root->pending_configures.set(id);
}
extern "C" uint32_t aluminos_browser_entry_v1_close()
{
    aluminos_browser_v1_assert_owner_thread();
    if(!root || root->closed)return ALUMINOS_BROWSER_ENTRY_STATE;
    AluminOS::stop_diagnostic_tone();
    root->closed=true;root->documents.clear();root->shell_installers.clear();
    native_diagnostic("AluminOS: shutdown requesting frontend stop\n");
    root->shared->stopping.store(true);root->frontend->request_stop();
    // WebContent runs on this loop. Keep dispatching while the frontend joins
    // its children and commits its persistent profile. NativeComponent posts
    // completion to this loop, including when it finishes before pump().
    while (!root->frontend->finished())
        root->loop->pump();
    auto result=root->frontend->join(AK::Duration::from_seconds(2));
    WebView::Process::set_native_factory({});
    if (result.is_error()) {AluminOS::native_diagnostic("native-close failed stage=frontend-join\n");return ALUMINOS_BROWSER_ENTRY_ASYNC_ERROR;}
    native_diagnostic("AluminOS: shutdown frontend joined\n");
    auto services_result=stop_desktop_services();
    if (services_result.is_error()) {AluminOS::native_diagnostic("native-close failed stage=services-stop\n");return ALUMINOS_BROWSER_ENTRY_ASYNC_ERROR;}
    if (result.value()!=0) {AluminOS::native_diagnostic("native-close failed stage=frontend-status result=%d\n",result.value());return ALUMINOS_BROWSER_ENTRY_ASYNC_ERROR;}
    // All WebContent heaps and their producers are retired. The shared GC
    // decommit worker belongs to this browser lifetime, not to any one page.
    GC::BlockAllocator::shutdown_background_worker();
    return 0;
}
extern "C" u32 aluminos_shell_v1_key(u64 id,u32 down,u32 key,u32 modifiers,u32 scalar,u32 repeat)
{
    aluminos_browser_v1_assert_owner_thread();
    if (root && root->hidden_views.contains(id)) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto event = native_key_event(down,key,modifiers,scalar,repeat);
    if (event.is_error()) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    auto status = post_view(id,[event = event.release_value(),down,key](auto& view) mutable {
        if (down && key==0x1b && view.is_fullscreen()==Web::ViewportIsFullscreen::Yes) {view.exit_fullscreen();return;}
        view.enqueue_input_event(move(event));
    });
    return status == ALUMINOS_BROWSER_ENTRY_QUEUE_FULL ? ALUMINOS_INTERACTION_BUSY : status;
}
extern "C" u32 aluminos_shell_v1_pointer(u64 id,u32 kind,i32 x,i32 y,u32 button,u32 buttons,u32 modifiers,i32 dx,i32 dy)
{
    aluminos_browser_v1_assert_owner_thread();
    if (root && root->hidden_views.contains(id)) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto event = native_pointer_event(kind,x,y,button,buttons,modifiers,dx,dy);
    if (event.is_error()) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    auto status = post_view(id,[event = event.release_value()](auto& view) mutable { view.enqueue_input_event(move(event)); });
    return status == ALUMINOS_BROWSER_ENTRY_QUEUE_FULL ? ALUMINOS_INTERACTION_BUSY : status;
}
extern "C" u32 aluminos_browser_entry_v1_key(u32 down,u32 key,u32 modifiers,u32 scalar,u32 repeat)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto status = aluminos_shell_v1_key(root->shared->view_id,down,key,modifiers,scalar,repeat);
    return status == ALUMINOS_INTERACTION_BUSY ? ALUMINOS_BROWSER_ENTRY_QUEUE_FULL : status;
}
extern "C" u32 aluminos_browser_entry_v1_pointer(u32 kind,i32 x,i32 y,u32 button,u32 buttons,u32 modifiers,i32 dx,i32 dy)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto status = aluminos_shell_v1_pointer(root->shared->view_id,kind,x,y,button,buttons,modifiers,dx,dy);
    return status == ALUMINOS_INTERACTION_BUSY ? ALUMINOS_BROWSER_ENTRY_QUEUE_FULL : status;
}
extern "C" u32 aluminos_shell_v1_interaction_focus(u64 id,u32 active)
{
    aluminos_browser_v1_assert_owner_thread();
    if (root && root->hidden_views.contains(id)) return ALUMINOS_BROWSER_ENTRY_STATE;
    if(active>1)return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    auto status = post_view(id,[active](auto& view) {view.set_has_system_focus(bool(active));});
    return status == ALUMINOS_BROWSER_ENTRY_QUEUE_FULL ? ALUMINOS_INTERACTION_BUSY : status;
}
extern "C" u32 aluminos_browser_entry_v1_interaction_focus(u32 active)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto status = aluminos_shell_v1_interaction_focus(root->shared->view_id,active);
    return status == ALUMINOS_INTERACTION_BUSY ? ALUMINOS_BROWSER_ENTRY_QUEUE_FULL : status;
}
// The current upstream frontend's asynchronous editor protocol still needs an
// adapter to the OS Interaction service. Do not report an empty editor as success.
extern "C" u32 aluminos_shell_v1_interaction_snapshot(u64 id, AluminosInteractionFrontendState* snapshot)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!snapshot) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    if (!root || !root->sizes.contains(id)) return ALUMINOS_BROWSER_ENTRY_STATE;
    return ALUMINOS_INTERACTION_UNSUPPORTED_EDITOR;
}
extern "C" u32 aluminos_shell_v1_dispatch_key(u64 id,u32 key,u32 modifiers,u32 scalar,u32 repeat,AluminosInteractionKeyEvent event)
{
    aluminos_browser_v1_assert_owner_thread();
    auto system = event.modifiers;
    auto encoded = ((system>>3)&1)|((system>>1)&2)|((system&1)<<2)|((system>>1)&8);
    if (event.key<1 || event.key>7 || event.pressed>1 || system>31 || modifiers!=encoded)
        return ALUMINOS_INTERACTION_INVALID_RESULT;
    // Upstream owns key dispatch and completion on its asynchronous input queue.
    // OS editor/IME snapshots remain explicitly unsupported until their adapter lands.
    return aluminos_shell_v1_key(id,event.pressed,key,modifiers,scalar,repeat);
}
extern "C" uint32_t aluminos_browser_entry_v1_interaction_snapshot(AluminosInteractionFrontendState* snapshot)
{
    if (!root) return ALUMINOS_BROWSER_ENTRY_STATE;
    return aluminos_shell_v1_interaction_snapshot(root->shared->view_id,snapshot);
}
extern "C" uint32_t aluminos_browser_entry_v1_interaction_key(AluminosInteractionKeyEvent) {return ALUMINOS_INTERACTION_PASSTHROUGH;}

namespace AluminOSShell {
ViewMetadata view_metadata(u64 view)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || root->closed || root->shared->stopping.load()
        || !root->sizes.contains(view)) return {};
    MutexLocker lock(root->shared->metadata_mutex);
    return root->shared->metadata.get(view).value_or(AluminOSShell::ViewMetadata {});
}
u32 navigate_history(u64 view, int delta)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || !root->sizes.contains(view)) return ALUMINOS_BROWSER_ENTRY_STATE;
    if (delta < -1 || delta > 1) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    return post_view(view,[delta](auto& frontend) {
        if (delta) frontend.traverse_the_history_by_delta(delta);
        else frontend.reload();
    });
}
}

extern "C" u32 aluminos_shell_v1_create(u64 id, u32 width, u32 height,
    uint8_t const* bytes, size_t length, AluminOSShell::InstallBindings installer)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || root->closed) return ALUMINOS_BROWSER_ENTRY_STATE;
    if (!id || id <= root->last_view || !dimensions(width,height) || !bytes || !length || length > 8*MiB || !installer)
        return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    auto html = String::from_utf8({reinterpret_cast<char const*>(bytes),length});
    if (html.is_error()) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    RefPtr<NativeFrameCapture> capture;
    capture = capture_frame(id,width,height);
    auto bindings = NativeDocumentBindings::create(id,install_shell_document);
    auto status = post_views([shared = root->shared, id, width, height, html = html.release_value(), bindings = move(bindings), capture = move(capture)](auto& views) mutable {
        auto created = views.create(id,{width,height});
        if (created.is_error()) { shared->stopping.store(true); return; }
        auto* view = created.release_value();
        observe_metadata(shared,*view,id);
        if (capture) MUST(view->configure_frame(capture.release_nonnull()));
        view->on_load_finish = [shared,view,bindings = RefPtr<NativeDocumentBindings>(move(bindings))](auto const&) mutable {
            if (!bindings) return;
            auto status = view->attach_native_bindings(bindings.release_nonnull());
            if (status.is_error()) shared->stopping.store(true);
        };
        view->load_html(html.bytes_as_string_view());
    });
    if (!status) {
        root->last_view = id;
        root->sizes.set(id,{width,height});
        root->shell_installers.set(id,{installer,URL::about_srcdoc()});
    }
    return status;
}
extern "C" u32 aluminos_shell_v1_invoke(u64 id, u32 (*callback)(u64, JS::VM&))
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || root->closed) return ALUMINOS_BROWSER_ENTRY_STATE;
    if (root->shared->stopping.load()) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto result = root->documents.invoke(id,callback);
    if (result.is_error()) return result.error().code() == EINVAL ? 1 : 2;
    return result.release_value();
}
extern "C" u32 aluminos_shell_v1_request_close(u64 id, u32 (*callback)(u64, JS::VM&))
{
    return aluminos_shell_v1_invoke(id,callback);
}
namespace AluminOSShell {
GC::Ptr<Web::DOM::Document> active_document(u64 id)
{
    aluminos_browser_v1_assert_owner_thread();
    return root && !root->closed ? root->documents.document(id) : nullptr;
}
}
extern "C" u32 aluminos_shell_v1_close(u64 id)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || root->closed || (!root->sizes.contains(id) || id == root->shared->view_id)) return ALUMINOS_BROWSER_ENTRY_STATE;
    auto retirement = NativeRetirement::create(id);
    auto status = post_views([shared = root->shared,id,retirement](auto& views) {
        if (!views.close(id,retirement)) retirement->complete(ENOENT);
        MutexLocker lock(shared->metadata_mutex);
        shared->metadata.remove(id);
        for (auto const& entry : shared->request_profiles) {
            if (entry.value.view != id) continue;
            shared->request_profiles.remove(entry.key);
            break;
        }
    });
    if (!status) {
        root->retirements.set(id,move(retirement));
        // Revoke synchronous OS-to-JS calls immediately, including an installer
        // already in flight. UI/page/GPU retirement completes independently.
        root->documents.revoke(id);
        root->shell_installers.remove(id);
        root->sizes.remove(id);
        root->pending_configures.remove(id);
        root->hidden_views.remove(id);
    }
    return status;
}

extern "C" void aluminos_shell_v1_notify(u64 id)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || root->closed || root->shared->stopping.load()) return;
    auto result = root->documents.invoke(id,[](u64, JS::VM& vm) -> u32 {
        auto& global = vm.current_realm()->global_object();
        auto* window = Web::Bindings::window_from_global_object(global);
        VERIFY(window);
        window->dispatch_event(*Web::DOM::Event::create(global,"aluminos-shell-state"_fly_string));
        return 0;
    });
    // Notifications before binding or after revocation have no recipient.
    if (result.is_error()) VERIFY(result.error().code() == ENOENT);
}

static AluminosShellOpenResult open_application_document(u64 id,u32 width,u32 height,
    URL::URL url, Optional<String> html, AluminOSShell::InstallBindings installer,
    AluminOSShell::ViewProfile const* profile,bool displayed)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root || root->closed || root->shared->stopping.load()) return {ALUMINOS_BROWSER_ENTRY_STATE,0};
    if (!id || id <= root->last_view || !dimensions(width,height)) return {ALUMINOS_BROWSER_ENTRY_ARGUMENT,0};
    if (url.scheme() != "https"sv || url.serialized_host().is_empty()) return {ALUMINOS_BROWSER_ENTRY_ARGUMENT,0};
    if (profile && !profile->identity) return {ALUMINOS_BROWSER_ENTRY_ARGUMENT,0};
    if (html.has_value() && (html->is_empty() || html->bytes_as_string_view().length() > 8*MiB)) return {ALUMINOS_BROWSER_ENTRY_ARGUMENT,0};
    auto descriptor = profile ? Optional<AluminOSShell::ViewProfile>(*profile) : Optional<AluminOSShell::ViewProfile> {};
    RefPtr<NativeDocumentBindings> bindings;
    if (installer) bindings = MUST(NativeDocumentBindings::create_for_url(id,install_shell_document,url));
    auto authorized_url = url;
    RefPtr<NativeFrameCapture> capture;
    if (displayed) capture = capture_frame(id,width,height);
    auto status = post_views([shared = root->shared,id,width,height,displayed,url = move(url),html = move(html),capture = move(capture),bindings = move(bindings),descriptor](auto& views) mutable {
        RefPtr<NativeStorageProfile> storage;
        if (descriptor.has_value()) {
            auto selected = views.storage_profile(descriptor->identity);
            if (selected.is_error()) { shared->stopping.store(true); return; }
            storage = selected.release_value();
        }
        auto created = views.create(id,{width,height},displayed,move(storage));
        if (created.is_error()) { shared->stopping.store(true); return; }
        auto* view = created.value();
        if (capture && view->configure_frame(capture.release_nonnull()).is_error()) { shared->stopping.store(true); return; }
        if (descriptor.has_value()) {
            MutexLocker lock(shared->metadata_mutex);
            shared->request_profiles.set(view->page().id().value(), { id, *descriptor });
        }
        observe_metadata(shared,*view,id);
        if (bindings) view->on_load_finish = [shared,view,bindings = move(bindings)](auto const&) mutable {
            if (!bindings) return;
            // The capability names the requested URL. Redirects do not inherit
            // native authority, even when their destination has the same origin.
            if (view->attach_native_bindings(bindings.release_nonnull()).is_error()) shared->stopping.store(true);
        };
        // Publish storage, request attribution and binding callbacks before any
        // navigation can start a fetch or complete through synchronous IPC.
        if (html.has_value()) view->traversable().navigate(url,Utf16String::from_utf8(*html));
        else view->load(url);
    });
    if (status) return {status,0};
    if (installer) root->shell_installers.set(id,{installer,move(authorized_url)});
    if (!displayed) root->hidden_views.set(id);
    root->last_view = id;
    root->sizes.set(id,{width,height});
    return {0,1};
}
extern "C" AluminosShellOpenResult aluminos_shell_v1_open_url_result(u64 id,u32 width,u32 height,
    uint8_t const* bytes,size_t length,AluminOSShell::InstallBindings installer,
    AluminOSShell::ViewProfile const* profile,bool displayed)
{
    aluminos_browser_v1_assert_owner_thread();
    auto url = parse_url(bytes,length);
    if (url.is_error()) return {ALUMINOS_BROWSER_ENTRY_ARGUMENT,0};
    return open_application_document(id,width,height,url.release_value(),{},installer,profile,displayed);
}
AluminosShellOpenResult AluminOSShell::open_document(u64 id,u32 width,u32 height,
    URL::URL const& url,StringView html,InstallBindings installer,ViewProfile const* profile)
{
    aluminos_browser_v1_assert_owner_thread();
    if (html.is_empty() || html.length() > 8*MiB || !installer) return {ALUMINOS_BROWSER_ENTRY_ARGUMENT,0};
    auto resource = String::from_utf8(html);
    if (resource.is_error()) return {ALUMINOS_BROWSER_ENTRY_ARGUMENT,0};
    return open_application_document(id,width,height,url,resource.release_value(),installer,profile,true);
}
extern "C" u32 aluminos_shell_v1_open_url(u64 id,u32 width,u32 height,
    uint8_t const* bytes,size_t length,AluminOSShell::InstallBindings installer,AluminOSShell::ViewProfile const* profile)
{
    return aluminos_shell_v1_open_url_result(id,width,height,bytes,length,installer,profile,true).status;
}
extern "C" u32 aluminos_shell_v1_load_url(u64 id,uint8_t const* bytes,size_t length)
{
    aluminos_browser_v1_assert_owner_thread();
    auto url = parse_url(bytes,length);
    if (url.is_error() || url.value().serialized_host().is_empty()) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;
    auto status = post_view(id,[url = url.release_value()](auto& view) {
        view.on_load_finish = nullptr;
        view.load(url);
    });
    if (!status) {
        root->documents.revoke(id);
        root->shell_installers.remove(id);
    }
    return status == ALUMINOS_BROWSER_ENTRY_QUEUE_FULL ? ALUMINOS_INTERACTION_BUSY : status;
}

extern "C" u32 aluminos_shell_v1_stopped(u64 id)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root) return 0;
    auto found = root->retirements.find(id);
    if (found == root->retirements.end()) return 0;
    auto outcome = found->value->outcome();
    if (!outcome.has_value()) return 0;
    if (outcome.value()) { root->shared->stopping.store(true); return 0; }
    return 1;
}
extern "C" void aluminos_shell_v1_forget_stopped(u64 id)
{
    aluminos_browser_v1_assert_owner_thread();
    if (!root) return;
    auto found = root->retirements.find(id);
    if (found == root->retirements.end()) return;
    VERIFY(found->value->outcome().has_value() && found->value->outcome().value() == 0);
    root->retirements.remove(id);
}
