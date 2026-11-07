// SPDX-License-Identifier: MIT
#include "WebContentService.h"
#include <LibAudio/ClientConnection.h>
#include <LibCore/EventLoop.h>
#include <LibImageDecoderClient/Client.h>
#include <LibJS/Runtime/VM.h>
#include <LibMediaClient/Client.h>
#include <LibRequests/RequestClient.h>
#include <LibThreading/ThreadPool.h>
#include <LibWeb/Bindings/MainThreadVM.h>
#include <LibWeb/HTML/EventLoop/EventLoop.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/HTML/WindowOrWorkerGlobalScope.h>
#include <LibWeb/Fetch/Fetching/Fetching.h>
#include <LibWeb/Painting/BoxViews.h>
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
    WebContentService(NonnullOwnPtr<IPC::Transport> transport, Gfx::SystemFontProvider& fonts, WebContentLaunchOptions options)
        : m_font_plugin(options.test_mode, &fonts)
    {
        Web::Platform::FontPlugin::install(m_font_plugin);
        Web::Platform::EventLoopPlugin::install(m_event_plugin);
        WebContent::PageClient::set_is_headless(options.headless);
        Web::HTML::Window::set_enable_test_mode(options.test_mode);
        Web::HTML::Window::set_internals_object_exposed(options.expose_internals);
        Web::HTML::WindowOrWorkerGlobalScopeMixin::set_experimental_interfaces_exposed(options.expose_experimental);
        Web::Fetch::Fetching::set_http_memory_cache_enabled(options.http_memory_cache);
        Web::Painting::set_paint_viewport_scrollbars(options.paint_scrollbars);
        JS::set_log_all_js_exceptions(options.log_js_exceptions);
        Web::Bindings::initialize_main_thread_vm(Web::HTML::AgentType::SimilarOriginWindow);
        Web::Bindings::main_thread_vm().heap().set_should_collect_on_every_allocation(options.collect_every_allocation);
        Web::ResourceLoader::initialize(Web::Bindings::main_thread_vm().heap());
        m_connection = WebContent::ConnectionFromClient::construct(move(transport), options.test_mode);
        m_connection->on_native_disconnect = [this] { m_exit(0); };
        m_connection->on_request_server_connection = [this](auto const& handle, auto client_id, auto const& site) {
            auto transport = handle.create_transport();
            if (transport.is_error()) { m_exit(EPROTO); return; }
            auto client = client_id.has_value()
                ? MUST(try_make_ref_counted<Requests::RequestClient>(transport.release_value(), *client_id))
                : MUST(try_make_ref_counted<Requests::RequestClient>(transport.release_value()));
            Web::ResourceLoader::the().set_client(site, move(client));
        };
        m_connection->on_image_decoder_connection = [this](auto const& handle) {
            auto transport = handle.create_transport();
            if (transport.is_error()) { m_exit(EPROTO); return; }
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
        Audio::ClientConnection::reset_native_connection();
        Web::WebRTC::WebRTCAgent::set_transport_factory({});
        if (m_image_client) m_image_client->shutdown();
        m_connection->shutdown();
        // Page finalizers may still refer to PageHost and its compositor host.
        // Keep the connection and plugins alive until the heap is fully retired.
        Web::Fetch::Fetching::clear_http_memory_cache();
        // Parsing/font jobs can own callbacks rooted in this VM. Join them
        // before shutdown_main_thread_vm discards deferred events and GC roots.
        Threading::ThreadPool::shutdown_current();
        Web::Bindings::shutdown_main_thread_vm();
        m_connection = nullptr;
        m_image_plugin = nullptr;
        m_image_client = nullptr;
    }
    ~WebContentService() override { VERIFY(!m_connection); }
private:
    Function<void(int)> m_exit { NativeComponent::exit_handler() };
    Web::Platform::EventLoopPlugin m_event_plugin;
    Web::Platform::FontPlugin m_font_plugin;
    RefPtr<WebContent::ConnectionFromClient> m_connection;
    RefPtr<ImageDecoderClient::Client> m_image_client;
    OwnPtr<Web::Platform::RemoteImageCodecPlugin> m_image_plugin;
};
}
NativeComponent::InitResult create_web_content_service(IPC::TransportHandle handle, Gfx::SystemFontProvider& fonts, WebContentLaunchOptions options)
{
    return make<WebContentService>(TRY(handle.create_transport()), fonts, options);
}
ErrorOr<WebContentLaunchOptions> parse_web_content_options(ReadonlySpan<ByteString> arguments)
{
    WebContentLaunchOptions options;
    for (auto const& argument : arguments) {
        if (argument == "--test-mode"sv) options.test_mode = true;
        else if (argument == "--headless"sv) options.headless = true;
        else if (argument == "--expose-internals-object"sv) options.expose_internals = true;
        else if (argument == "--expose-experimental-interfaces"sv) options.expose_experimental = true;
        else if (argument == "--enable-http-memory-cache"sv) options.http_memory_cache = true;
        else if (argument == "--log-all-js-exceptions"sv) options.log_js_exceptions = true;
        else if (argument == "--collect-garbage-on-every-allocation"sv) options.collect_every_allocation = true;
        else if (argument == "--disable-scrollbar-painting"sv) options.paint_scrollbars = false;
        // The native embedding owns this trusted component's address space;
        // no Linux/macOS process sandbox is installed or claimed.
        else if (argument == "--disable-sandbox"sv) { }
        else return Error::from_errno(ENOTSUP);
    }
    return options;
}

}
