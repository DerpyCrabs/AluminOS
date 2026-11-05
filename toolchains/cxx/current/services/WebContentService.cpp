// SPDX-License-Identifier: MIT
#include "WebContentService.h"
#include <LibAudio/ClientConnection.h>
#include <LibCore/EventLoop.h>
#include <LibImageDecoderClient/Client.h>
#include <LibJS/Runtime/VM.h>
#include <LibMediaClient/Client.h>
#include <LibRequests/RequestClient.h>
#include <LibWeb/Bindings/MainThreadVM.h>
#include <LibWeb/HTML/EventLoop/EventLoop.h>
#include <LibWeb/Loader/ResourceLoader.h>
#include <LibWeb/Platform/EventLoopPlugin.h>
#include <LibWeb/Platform/FontPlugin.h>
#include <LibWeb/Platform/RemoteImageCodecPlugin.h>
#include <LibWeb/WebRTC/WebRTCAgent.h>
#include <WebContent/ConnectionFromClient.h>
#include <WebContent/PageClient.h>
#include <WebContent/PageHost.h>
#include <errno.h>

namespace AluminOS {
namespace {
class WebContentService final : public ComponentService {
public:
    WebContentService(NonnullOwnPtr<IPC::Transport> transport, Gfx::SystemFontProvider& fonts, bool layout_test_mode)
        : m_font_plugin(layout_test_mode, &fonts)
    {
        Web::Platform::FontPlugin::install(m_font_plugin);
        Web::Platform::EventLoopPlugin::install(m_event_plugin);
        Web::Bindings::initialize_main_thread_vm(Web::HTML::AgentType::SimilarOriginWindow);
        Web::ResourceLoader::initialize(Web::Bindings::main_thread_vm().heap());
        m_connection = WebContent::ConnectionFromClient::construct(move(transport), layout_test_mode);
        m_connection->on_native_disconnect = [] { NativeComponent::request_exit(0); };
        m_connection->on_request_server_connection = [](auto const& handle, auto client_id, auto const& site) {
            auto transport = handle.create_transport();
            if (transport.is_error()) { NativeComponent::request_exit(EPROTO); return; }
            auto client = client_id.has_value()
                ? MUST(try_make_ref_counted<Requests::RequestClient>(transport.release_value(), *client_id))
                : MUST(try_make_ref_counted<Requests::RequestClient>(transport.release_value()));
            Web::ResourceLoader::the().set_client(site, move(client));
        };
        m_connection->on_image_decoder_connection = [this](auto const& handle) {
            auto transport = handle.create_transport();
            if (transport.is_error()) { NativeComponent::request_exit(EPROTO); return; }
            m_image_client = MUST(try_make_ref_counted<ImageDecoderClient::Client>(transport.release_value()));
            if (m_image_plugin) m_image_plugin->set_client(*m_image_client);
            else {
                m_image_plugin = make<Web::Platform::RemoteImageCodecPlugin>(*m_image_client);
                Web::Platform::ImageCodecPlugin::install(*m_image_plugin);
            }
        };
        MediaClient::Client::set_transport_factory([connection = m_connection] { return connection->request_media_server_transport(); });
        Audio::ClientConnection::set_transport_factory([connection = m_connection] { return connection->request_audio_server_transport(); });
        Web::WebRTC::WebRTCAgent::set_transport_factory([connection = m_connection] { return connection->request_webrtc_client_transport(); });
    }
    void shutdown() override
    {
        VERIFY(m_connection);
        m_connection->on_native_disconnect = nullptr;
        m_connection->on_request_server_connection = nullptr;
        m_connection->on_image_decoder_connection = nullptr;
        // Finish already submitted style/layout/paint work before retiring the
        // pages it reads. No normal frame waits are introduced by this teardown.
        auto& loop = Web::HTML::main_thread_event_loop();
        loop.finish_rendering_update_in_flight();
        loop.take_committed_frames_in();
        {
            Vector<GC::Root<WebContent::PageClient>> pages;
            m_connection->page_host().for_each_page([&](auto& page) { pages.append(GC::make_root(page)); });
            for (auto const& page : pages) page->page().discard();
        }
        MediaClient::Client::set_transport_factory({});
        Audio::ClientConnection::set_transport_factory({});
        Web::WebRTC::WebRTCAgent::set_transport_factory({});
        if (m_image_client) m_image_client->shutdown();
        m_connection->shutdown();
        // Page finalizers may still refer to PageHost and its compositor host.
        // Keep the connection and plugins alive until the heap is fully retired.
        Web::Bindings::shutdown_main_thread_vm();
        m_connection = nullptr;
        m_image_plugin = nullptr;
        m_image_client = nullptr;
    }
    ~WebContentService() override { VERIFY(!m_connection); }
private:
    Web::Platform::EventLoopPlugin m_event_plugin;
    Web::Platform::FontPlugin m_font_plugin;
    RefPtr<WebContent::ConnectionFromClient> m_connection;
    RefPtr<ImageDecoderClient::Client> m_image_client;
    OwnPtr<Web::Platform::RemoteImageCodecPlugin> m_image_plugin;
};
}
NativeComponent::InitResult create_web_content_service(IPC::TransportHandle handle, Gfx::SystemFontProvider& fonts, bool layout_test_mode)
{
    return make<WebContentService>(TRY(handle.create_transport()), fonts, layout_test_mode);
}
}
