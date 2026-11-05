// SPDX-License-Identifier: MIT
#include "../services/CompositorService.h"
#include "../services/BrowserServices.h"
#include "FontProvider.h"
#include <AK/ScopeGuard.h>
#include <Compositor/CompositorControlClientEndpoint.h>
#include <Compositor/CanvasHost.h>
#include <Compositor/CanvasSurfaceRegistry.h>
#include <Compositor/VideoFrameHolds.h>
#include <LibGfx/ColorSpace.h>
#include <Compositor/CompositorControlServerEndpoint.h>
#include <LibCore/EventLoop.h>
#include <LibCore/ThreadEventQueue.h>
#include <LibCore/Timer.h>
#include <LibIPC/ConnectionToServer.h>
#include <stdio.h>

namespace {
class Client final : public IPC::ConnectionToServer<CompositorControlClientEndpoint, CompositorControlServerEndpoint> {
public:
    explicit Client(NonnullOwnPtr<IPC::Transport> transport)
        : IPC::ConnectionToServer<CompositorControlClientEndpoint, CompositorControlServerEndpoint>(*this, move(transport)) { }
private:
    void gpu_device_identity_reported(Optional<Gfx::GpuDeviceIdentity>) override { }
    void die() override { }
};
}
uint32_t current_compositor_probe()
{
    {
        Compositor::CanvasSurfaceRegistry registry;
        Compositor::VideoFrameHolds videos;
        Compositor::CanvasHost canvases(nullptr, registry, videos);
        for (auto version : { Compositing::WebGL::WebGLVersion::WebGL1, Compositing::WebGL::WebGLVersion::WebGL2 }) {
            auto unavailable = canvases.create_webgl_context(version, { 16, 16 }, true, false, false);
            if (unavailable.success || unavailable.canvas_id.value() != 0 || !unavailable.supported_extensions.is_empty()) return 135;
        }
        auto canvas = registry.allocate_canvas_id();
        if (!canvases.create_2d_context(canvas, { 16, 16 }, true, false, Gfx::ColorSpace {})) return 136;
        if (!canvases.presented_surface(canvas)) return 137;
        canvases.destroy_context(canvas);
        if (canvases.presented_surface(canvas)) return 138;
    }
    auto owner = Core::EventLoop::current_weak();
    WebView::Process::set_native_factory(AluminOS::browser_service_factory(fixture_font_provider(), owner,
        []() -> ErrorOr<RefPtr<Gfx::SkiaBackendContext>> { return nullptr; }));
    ScopeGuard reset = [] { WebView::Process::set_native_factory({}); };
    bool verified = false, expired = false;
    auto frontend = MUST(AluminOS::NativeComponent::start([&verified]() -> AluminOS::NativeComponent::InitResult {
        auto check = []() -> uint32_t {
            for (unsigned lifetime = 0; lifetime < 2; ++lifetime) {
                auto spawned = MUST(WebView::Process::spawn_with_transport(WebView::ProcessType::Compositor, {}, false));
                auto* worker = spawned.process.native_component();
                VERIFY(worker && spawned.process.pid() == -1);
                auto client = adopt_ref(*new Client(move(spawned.transport)));
                namespace M = Messages::CompositorControlServer;
                auto web = client->send_sync<M::ConnectWebContent>();
                auto web_transport = MUST(web->take_handle().create_transport());
                auto presentation = client->send_sync<M::CreatePresentationConnection>(false, false, Optional<u64> {});
                auto presentation_transport = MUST(presentation->take_handle().create_transport());
                auto context = Web::compositor_context_id_for_page(41);
                client->send_sync<M::CreateContext>(context, Optional<u64> { 41 }, web->web_content_connection_id());
                client->send_sync<M::BindPresentation>(context, presentation->presentation_id());
                client->shutdown();
                if (MUST(worker->join(AK::Duration::from_seconds(2))) != 0) return 131;
                bool web_eof = web_transport->read_as_many_messages_as_possible_without_blocking([](auto&&) {}) == IPC::Transport::ShouldShutdown::Yes;
                bool presentation_eof = presentation_transport->read_as_many_messages_as_possible_without_blocking([](auto&&) {}) == IPC::Transport::ShouldShutdown::Yes;
                if (!web_eof || !presentation_eof) return 132;
                Core::ThreadEventQueue::current().process();
            }
            return 0;
        };
        VERIFY(check() == 0);
        verified = true;
        class Frontend final : public AluminOS::ComponentService { public: void shutdown() override { } };
        Core::deferred_invoke([] { AluminOS::NativeComponent::request_exit(0); });
        return make<Frontend>();
    }, 2 * MiB));
    auto timeout = Core::Timer::create_single_shot(AK::Duration::from_seconds(5), [&] { expired = true; });
    timeout->start();
    while (!frontend->finished() && !expired) Core::EventLoop::current().pump();
    timeout->stop();
    if (expired || MUST(frontend->join(AK::Duration::from_seconds(2))) != 0 || !verified) return 139;
    Core::ThreadEventQueue::current().process();
    fprintf(stderr, "current-compositor: upstream-service=verified control-rpc=verified canvas2d=created webgl=unavailable context=created presentation=bound channels=closed lifetimes=2 workers=joined ui-owner=worker compositor-owner=embedding process-factory=verified\n");
    return 0;
}
