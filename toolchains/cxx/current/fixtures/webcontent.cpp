// SPDX-License-Identifier: MIT
#include "FontProvider.h"
#include "../services/WebContentService.h"
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
#    include "../services/BrowserServices.h"
#    include <AK/AtomicRefCounted.h>
#    include <LibGfx/Bitmap.h>
#    include <Compositor/CompositorControlClientEndpoint.h>
#    include <Compositor/CompositorControlServerEndpoint.h>
#    include <LibIPC/ConnectionToServer.h>
#endif
#include <LibCore/EventLoop.h>
#include <LibCore/ThreadEventQueue.h>
#include <LibCore/Timer.h>
#include <LibWeb/Platform/FontPlugin.h>
#include <LibWebCommon/HTML/SessionHistoryEntryDescriptor.h>
#include <LibWebCommon/HTML/Scripting/EnvironmentId.h>
#include <LibWebCommon/Page/CompositorContextId.h>
#include <WebContent/WebContentClientEndpoint.h>
#include <WebContent/WebContentServerEndpoint.h>
#include <stdio.h>

#ifdef ALUMINOS_CURRENT_RENDER
uint32_t current_render_probe(NonnullRefPtr<Gfx::PaintingSurface>);
#endif

namespace {
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
class Control final : public IPC::ConnectionToServer<CompositorControlClientEndpoint, CompositorControlServerEndpoint> {
public:
    explicit Control(NonnullOwnPtr<IPC::Transport> transport)
        : IPC::ConnectionToServer<CompositorControlClientEndpoint, CompositorControlServerEndpoint>(*this, move(transport)) { }
private:
    void gpu_device_reported(Optional<Gfx::GpuDeviceIdentity>, Optional<Gfx::DrmRenderNode>) override { }
    void did_take_screenshot(Compositing::ScreenshotRequestId, Optional<Gfx::ShareableBitmap>) override { }
    void die() override { }
};
struct FrameProbe final : AK::AtomicRefCounted<FrameProbe> {
    RefPtr<Core::WeakEventLoopReference> ui;
    Function<void()> on_frame; // UI owner only, including destruction.
    bool retired { false }; // Compositor owner, read after component join.
    Gfx::SkiaBackendContext* backend { nullptr }; // Borrowed until all children join.
};
class Presentation final : public AluminOS::NativePresentation {
public:
    explicit Presentation(NonnullRefPtr<FrameProbe> probe) : m_probe(move(probe)) { }
    void allocate(Web::CompositorContextId, Vector<i32> ids, Vector<NonnullRefPtr<Gfx::PaintingSurface>>&& surfaces) override
    {
        VERIFY(ids.size() == surfaces.size() && ids.size() >= 2);
        m_surfaces.clear();
        for (size_t i = 0; i < ids.size(); ++i) {
            VERIFY(surfaces[i]->skia_backend_context() == m_probe->backend);
            m_surfaces.set(ids[i], move(surfaces[i]));
        }
    }
    void retire(Web::CompositorContextId, Vector<i32> ids) override
    {
        for (auto id : ids) m_surfaces.remove(id);
    }
    void present(Web::CompositorContextId context, Gfx::IntRect, Gfx::IntRect, i32 bitmap, double) override
    {
        auto surface = m_surfaces.get(bitmap);
        VERIFY(surface.has_value());
        // A finite CPU oracle for the service pipeline. Production presentation
        // retains the surface directly and releases it after GPU consumers finish.
        auto pixels = MUST(Gfx::Bitmap::create(Gfx::BitmapFormat::BGRA8888, (*surface)->size()));
        (*surface)->read_into_bitmap(*pixels);
        if (!m_reported && pixels->width() == 128 && pixels->height() == 80
            && pixels->get_pixel(2, 2) == Gfx::Color::Blue && pixels->get_pixel(85, 30) == Gfx::Color(12, 34, 56)) {
#ifdef ALUMINOS_CURRENT_RENDER
            VERIFY(current_render_probe(**surface) == 0);
#endif
            m_reported = true;
            auto ui = m_probe->ui->take();
            VERIFY(ui);
            ui->deferred_invoke([probe = m_probe] { if (probe->on_frame) probe->on_frame(); });
        }
        release_buffer(context, bitmap);
    }
    void shutdown() override { m_surfaces.clear(); m_probe->retired = true; }
    void unbind(Web::CompositorContextId) override { m_surfaces.clear(); }
private:
    NonnullRefPtr<FrameProbe> m_probe;
    HashMap<i32, NonnullRefPtr<Gfx::PaintingSurface>> m_surfaces;
    bool m_reported { false };
};
#endif
class Frontend final : public AluminOS::ComponentService {
public:
    Frontend(NonnullRefPtr<Core::WeakEventLoopReference> web_owner, bool& verified, Gfx::SystemFontProvider& fonts, bool dedicated
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
        , WebView::Process::NativeFactory& factory, NonnullRefPtr<FrameProbe> probe
#endif
        )
        : m_verified(verified)
    {
        auto pair = MUST(IPC::Transport::create_paired());
        m_peer = move(pair.local);
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
        m_probe = move(probe);
        m_probe->ui = Core::EventLoop::current_weak();
        m_frame = !dedicated;
        m_probe->on_frame = [this] { m_frame = true; finish_if_ready(); };
        if (dedicated) {
            auto compositor_pair = MUST(IPC::Transport::create_paired());
            m_compositor = MUST(factory(WebView::ProcessType::Compositor, {}, move(compositor_pair.remote_handle)));
            m_control = adopt_ref(*new Control(move(compositor_pair.local)));
            namespace C = Messages::CompositorControlServer;
            auto web = m_control->send_sync<C::ConnectWebContent>();
            m_web_connection = web->web_content_connection_id();
            auto clock = MUST(IPC::TransportHandle::create_pair());
            m_control->async_connect_render_clock(m_web_connection, move(clock.first));
            send(Messages::WebContentServer::ConnectToCompositorProcess(web->take_handle(), move(clock.second)));
            auto presentation = m_control->send_sync<C::CreatePresentationConnection>(false, false, Optional<u64> {});
            m_presentation_id = presentation->presentation_id();
            m_presentation = MUST(presentation->take_handle().create_transport());
        }
#endif
        if (dedicated) {
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
            Core::ProcessSpawnOptions options;
            Vector<ByteString> unsupported { "--proxy-autoconfig-url=https://example.test/proxy"sv };
            options.arguments = unsupported;
            auto unsupported_pair = MUST(IPC::Transport::create_paired());
            auto unsupported_result = factory(WebView::ProcessType::WebContent, options, move(unsupported_pair.remote_handle));
            VERIFY(unsupported_result.is_error() && unsupported_result.error().code() == ENOTSUP);
            Vector<ByteString> arguments { "--test-mode"sv, "--expose-internals-object"sv, "--enable-http-memory-cache"sv };
            options.arguments = arguments;
            m_child = MUST(factory(WebView::ProcessType::WebContent, options, move(pair.remote_handle)));
            auto duplicate = MUST(IPC::Transport::create_paired());
            auto rejected = factory(WebView::ProcessType::WebContent, options, move(duplicate.remote_handle));
            VERIFY(rejected.is_error() && rejected.error().code() == EBUSY);
#else
            m_child = MUST(AluminOS::NativeComponent::start([handle = move(pair.remote_handle), &fonts]() mutable {
                return AluminOS::create_web_content_service(move(handle), fonts, { .test_mode = true });
            }, 8 * MiB));
#endif
        } else {
            m_child = MUST(AluminOS::NativeComponent::start_on_loop(move(web_owner), [handle = move(pair.remote_handle), &fonts]() mutable {
                return AluminOS::create_web_content_service(move(handle), fonts, { .test_mode = true });
            }));
        }
        m_child->on_exit([this](int status) {
            VERIFY(status == 0 && m_title && m_dom);
            m_child = nullptr;
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
            m_probe->on_frame = nullptr;
            if (m_control) {
                m_control->shutdown();
                VERIFY(MUST(m_compositor->join(AK::Duration::from_seconds(2))) == 0);
                VERIFY(m_probe->retired && m_frame);
                m_compositor = nullptr;
                m_control = nullptr;
                m_presentation = nullptr;
            }
#endif
            m_verified = true;
            AluminOS::NativeComponent::request_exit(0);
        });
        m_peer->set_up_read_hook([this] {
            m_peer->read_as_many_messages_as_possible_without_blocking([this](IPC::Transport::Message&& packet) {
                auto message = MUST(WebContentClientEndpoint::decode_message(packet.bytes.bytes(), packet.attachments));
                auto id = message->message_id();
                namespace M = Messages::WebContentClient;
                if (id == M::AllocateCompositorContextId::static_message_id()) {
                    auto const& request = static_cast<M::AllocateCompositorContextId const&>(*message);
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
                    if (m_control) {
                        namespace C = Messages::CompositorControlServer;
                        Web::CompositorContextId context { request.page_id().value() };
                        m_control->send_sync<C::CreateContext>(context, Optional<u64> { request.page_id().value() }, m_web_connection);
                        m_control->send_sync<C::BindPresentation>(context, m_presentation_id);
                        m_control->async_viewport_size_updated(context, {128, 80}, 1, Compositing::WindowResizingInProgress::No);
                        m_control->async_set_context_visibility(context, Compositing::ContextVisibility::Visible);
                        m_control->async_set_display_metadata(context, {}, 120, {});
                    }
#endif
                    send(M::AllocateCompositorContextIdResponse(Web::CompositorContextId { request.page_id().value() }));
                } else if (id == M::DidChangeTitle::static_message_id()) {
                    m_title |= static_cast<M::DidChangeTitle const&>(*message).title() == u"native-service"sv;
                } else if (id == M::DidInspectDomTree::static_message_id()) {
                    auto const& result = static_cast<M::DidInspectDomTree const&>(*message);
                    m_dom = result.dom_tree().contains("owned-webcontent"sv);
                    VERIFY(m_title && m_dom);
                    finish_if_ready();
                }
            });
        });
        Web::HTML::CrossProcessIdAllocator ids { .namespace_id = 71 };
        auto root = ids.allocate();
        auto history = Web::HTML::create_initial_session_history_entry_descriptor(ids.allocate(), {}, {});
        history.document_state.origin = URL::Origin::create_opaque();
        auto document_id = ids.allocate();
        send(Messages::WebContentServer::Initialize(Web::PageId { 1 }, {}, root, ids, move(history), document_id, Web::HTML::EnvironmentId::generate(), dedicated ? Web::HTML::VisibilityState::Visible : Web::HTML::VisibilityState::Hidden));
        send(Messages::WebContentServer::SetViewport(Web::PageId { 1 }, {128, 80}, 1, Web::ViewportIsFullscreen::No));
        bool expect_internals = false;
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
        expect_internals = dedicated;
#endif
        send(Messages::WebContentServer::RunJavascript(Web::PageId { 1 }, MUST(String::formatted("let wasm = new WebAssembly.Instance(new WebAssembly.Module(new Uint8Array([0,97,115,109,1,0,0,0]))); let memory = new WebAssembly.Memory({{initial:1, maximum:2}}); new Uint8Array(memory.buffer)[0] = 73; let wasmOK = memory.grow(1) === 1 && memory.buffer.byteLength === 131072 && new Uint8Array(memory.buffer)[0] === 73; document.body.style.margin = '0'; document.body.style.background = 'blue'; document.body.innerHTML = '<main id=proof style=position:absolute;left:10px;top:12px;width:80px;height:24px;background:rgb(12,34,56);color:white;font-family:SerenitySans;font-size:12px>owned-webcontent</main>'; let r = document.getElementById('proof').getBoundingClientRect(); document.title = wasmOK && r.x === 10 && r.y === 12 && r.width === 80 && r.height === 24 && typeof internals === '{}' ? 'native-service' : 'bad-layout';", expect_internals ? "object"sv : "undefined"sv))));
        send(Messages::WebContentServer::InspectDomTree(Web::PageId { 1 }));
    }
    void shutdown() override
    {
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
        m_probe->on_frame = nullptr;
#endif
        m_peer->close();
        if (m_child) { m_child->request_stop(); MUST(m_child->join(AK::Duration::from_seconds(5))); m_child = nullptr; }
    }
private:
    void finish_if_ready()
    {
        if (m_title && m_dom && m_frame) m_peer->close_after_sending_all_pending_messages();
    }
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
    RefPtr<FrameProbe> m_probe;
    OwnPtr<AluminOS::NativeComponent> m_compositor;
    RefPtr<Control> m_control;
    OwnPtr<IPC::Transport> m_presentation;
    i32 m_web_connection { 0 };
    u64 m_presentation_id { 0 };
#endif
    bool m_frame { true };
    void send(IPC::Message const& message) { auto bytes = MUST(message.encode()); MUST(bytes.transfer_message(*m_peer)); }
    OwnPtr<IPC::Transport> m_peer;
    OwnPtr<AluminOS::NativeComponent> m_child;
    bool& m_verified;
    bool m_title { false }, m_dom { false };
};
}
uint32_t current_webcontent_probe(bool dedicated, Gfx::SkiaBackendContext* backend)
{
    auto& fonts = fixture_font_provider();
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
    auto probe = adopt_ref(*new FrameProbe);
    probe->backend = backend;
    auto factory = AluminOS::browser_service_factory(fonts, Core::EventLoop::current_weak(),
        [backend]() -> ErrorOr<RefPtr<Gfx::SkiaBackendContext>> { return RefPtr<Gfx::SkiaBackendContext>(backend); },
        [probe](u64) -> NonnullOwnPtr<AluminOS::NativePresentation> { return make<Presentation>(probe); });
#endif
    bool verified = false, expired = false;
    auto parent = MUST(AluminOS::NativeComponent::start([target = Core::EventLoop::current_weak(), &verified, &fonts, dedicated
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
        , &factory, probe
#endif
        ]() -> AluminOS::NativeComponent::InitResult {
        return make<Frontend>(target, verified, fonts, dedicated
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
            , factory, probe
#endif
            );
    }, 2 * MiB));
    auto timeout = Core::Timer::create_single_shot(AK::Duration::from_seconds(5), [&] { expired = true; });
    timeout->start();
    while (!parent->finished() && !expired) Core::EventLoop::current().pump();
    timeout->stop();
    if (expired || MUST(parent->join(AK::Duration::from_seconds(2))) != 0 || !verified) return 121;
    Core::ThreadEventQueue::current().process();
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
    if (dedicated) fprintf(stderr, "current-presentation: webcontent-ipc=verified compositor=verified native-surfaces=retained pixels=verified buffer-release=owner-only shutdown=joined backing=%s\n", backend ? "gpu" : "cpu");
#endif
    fprintf(stderr, "current-webcontent: upstream-service=verified native-ipc=verified document=created script=executed layout=verified dom=verified options=applied wasm=verified eof=owned-shutdown owner=%s\n", dedicated ? "worker" : "embedding");
    return 0;
}

uint32_t current_webcontent_probe(bool dedicated) { return current_webcontent_probe(dedicated, nullptr); }
