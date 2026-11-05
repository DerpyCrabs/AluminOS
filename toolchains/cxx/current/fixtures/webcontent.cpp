// SPDX-License-Identifier: MIT
#include "FontProvider.h"
#include "../services/WebContentService.h"
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
#    include "../services/BrowserServices.h"
#endif
#include <LibCore/EventLoop.h>
#include <LibCore/ThreadEventQueue.h>
#include <LibCore/Timer.h>
#include <LibWeb/Platform/FontPlugin.h>
#include <LibWebCommon/HTML/SessionHistoryEntryDescriptor.h>
#include <LibWebCommon/Page/CompositorContextId.h>
#include <WebContent/WebContentClientEndpoint.h>
#include <WebContent/WebContentServerEndpoint.h>
#include <stdio.h>

namespace {
class Frontend final : public AluminOS::ComponentService {
public:
    Frontend(NonnullRefPtr<Core::WeakEventLoopReference> web_owner, bool& verified, Gfx::SystemFontProvider& fonts, bool dedicated
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
        , WebView::Process::NativeFactory& factory
#endif
        )
        : m_verified(verified)
    {
        auto pair = MUST(IPC::Transport::create_paired());
        m_peer = move(pair.local);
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
                    send(M::AllocateCompositorContextIdResponse(Web::CompositorContextId { request.page_id().value() }));
                } else if (id == M::DidChangeTitle::static_message_id()) {
                    m_title |= static_cast<M::DidChangeTitle const&>(*message).title() == u"native-service"sv;
                } else if (id == M::DidInspectDomTree::static_message_id()) {
                    auto const& result = static_cast<M::DidInspectDomTree const&>(*message);
                    m_dom = result.dom_tree().contains("owned-webcontent"sv);
                    VERIFY(m_title && m_dom);
                    m_peer->close_after_sending_all_pending_messages();
                }
            });
        });
        Web::HTML::CrossProcessIdAllocator ids { .namespace_id = 71 };
        auto root = ids.allocate();
        auto history = Web::HTML::create_initial_session_history_entry_descriptor(ids.allocate(), {}, {});
        history.document_state.origin = URL::Origin::create_opaque();
        auto document_id = ids.allocate();
        send(Messages::WebContentServer::Initialize(Web::PageId { 1 }, {}, root, ids, move(history), document_id, Web::HTML::VisibilityState::Hidden));
        bool expect_internals = false;
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
        expect_internals = dedicated;
#endif
        send(Messages::WebContentServer::RunJavascript(Web::PageId { 1 }, MUST(String::formatted("let wasm = new WebAssembly.Instance(new WebAssembly.Module(new Uint8Array([0,97,115,109,1,0,0,0]))); let memory = new WebAssembly.Memory({{initial:1, maximum:2}}); new Uint8Array(memory.buffer)[0] = 73; let wasmOK = memory.grow(1) === 1 && memory.buffer.byteLength === 131072 && new Uint8Array(memory.buffer)[0] === 73; document.body.innerHTML = '<main id=proof style=position:absolute;left:10px;top:12px;width:80px;height:24px>owned-webcontent</main>'; let r = document.getElementById('proof').getBoundingClientRect(); document.title = wasmOK && r.x === 10 && r.y === 12 && r.width === 80 && r.height === 24 && typeof internals === '{}' ? 'native-service' : 'bad-layout';", expect_internals ? "object"sv : "undefined"sv))));
        send(Messages::WebContentServer::InspectDomTree(Web::PageId { 1 }));
    }
    void shutdown() override
    {
        m_peer->close();
        if (m_child) { m_child->request_stop(); MUST(m_child->join(AK::Duration::from_seconds(5))); m_child = nullptr; }
    }
private:
    void send(IPC::Message const& message) { auto bytes = MUST(message.encode()); MUST(bytes.transfer_message(*m_peer)); }
    OwnPtr<IPC::Transport> m_peer;
    OwnPtr<AluminOS::NativeComponent> m_child;
    bool& m_verified;
    bool m_title { false }, m_dom { false };
};
}
uint32_t current_webcontent_probe(bool dedicated)
{
    auto& fonts = fixture_font_provider();
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
    auto factory = AluminOS::browser_service_factory(fonts, Core::EventLoop::current_weak(), []() -> ErrorOr<RefPtr<Gfx::SkiaBackendContext>> { return nullptr; });
#endif
    bool verified = false, expired = false;
    auto parent = MUST(AluminOS::NativeComponent::start([target = Core::EventLoop::current_weak(), &verified, &fonts, dedicated
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
        , &factory
#endif
        ]() -> AluminOS::NativeComponent::InitResult {
        return make<Frontend>(target, verified, fonts, dedicated
#ifdef ALUMINOS_CURRENT_COMPOSITOR_SERVICE
            , factory
#endif
            );
    }, 2 * MiB));
    auto timeout = Core::Timer::create_single_shot(AK::Duration::from_seconds(5), [&] { expired = true; });
    timeout->start();
    while (!parent->finished() && !expired) Core::EventLoop::current().pump();
    timeout->stop();
    if (expired || MUST(parent->join(AK::Duration::from_seconds(2))) != 0 || !verified) return 121;
    Core::ThreadEventQueue::current().process();
    fprintf(stderr, "current-webcontent: upstream-service=verified native-ipc=verified document=created script=executed layout=verified dom=verified options=applied wasm=verified eof=owned-shutdown owner=%s\n", dedicated ? "worker" : "embedding");
    return 0;
}
