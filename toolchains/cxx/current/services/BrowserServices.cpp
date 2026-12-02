// SPDX-License-Identifier: MIT
#include "BrowserServices.h"
#include "WebContentService.h"
#include "ImageDecoderService.h"
#include "MediaService.h"
#include "AudioService.h"
#include "RequestService.h"
#include <AK/Atomic.h>
#include <AK/AtomicRefCounted.h>
#include <LibCore/EventLoop.h>
#include <errno.h>

namespace AluminOS {
namespace {
struct State final : AtomicRefCounted<State> {
    Function<ErrorOr<RefPtr<Gfx::SkiaBackendContext>>()> create_backend;
    NativePresentationFactory create_presentation;
    NativeHttpBackend* http { nullptr }; // Borrowed, lives on the selected network owner.
    Function<void()> web_retired;
    Atomic<bool> web_active { false };
};
struct WebLease {
    AK_ALLOC_WITH_KMALLOC;
    explicit WebLease(NonnullRefPtr<State> value) : state(move(value)) { }
    ~WebLease() { state->web_active.store(false, AK::MemoryOrder::memory_order_release); }
    NonnullRefPtr<State> state;
};
class OwnedWebContent final : public ComponentService {
public:
    OwnedWebContent(NonnullOwnPtr<WebLease> lease, NonnullOwnPtr<ComponentService> service)
        : m_lease(move(lease)), m_service(move(service)) { }
    void shutdown() override
    {
        m_service->shutdown();
        m_service = nullptr;
        if (m_lease->state->web_retired) m_lease->state->web_retired();
    }
private:
    NonnullOwnPtr<WebLease> m_lease;
    OwnPtr<ComponentService> m_service;
};
}
WebView::Process::NativeFactory browser_service_factory(Gfx::SystemFontProvider& fonts,
    NonnullRefPtr<Core::WeakEventLoopReference> gpu_owner,
    Function<ErrorOr<RefPtr<Gfx::SkiaBackendContext>>()> create_backend, NativePresentationFactory create_presentation,
    NativeHttpBackend* http, RefPtr<Core::WeakEventLoopReference> http_owner,
    RefPtr<Core::WeakEventLoopReference> web_owner, Function<void()> web_retired)
{
    auto state = adopt_ref(*new State);
    state->create_backend = move(create_backend);
    state->create_presentation = move(create_presentation);
    state->http = http;
    state->web_retired = move(web_retired);
    if (!http_owner) http_owner = gpu_owner;
    return [&fonts, gpu_owner = move(gpu_owner), http_owner = http_owner.release_nonnull(), web_owner = move(web_owner), state](
        WebView::ProcessType type, Core::ProcessSpawnOptions const& options, IPC::TransportHandle handle)
        -> ErrorOr<NonnullOwnPtr<NativeComponent>> {
        if (type == WebView::ProcessType::RequestServer) {
            if (!state->http) return Error::from_errno(ENOTSUP);
            TRY(validate_request_server_options(options.arguments));
            return NativeComponent::start_on_loop(http_owner, [handle = move(handle), state]() mutable {
                return create_request_control_service(move(handle), *state->http);
            });
        }
        if (type == WebView::ProcessType::AudioServer) {
            return NativeComponent::start([handle = move(handle)]() mutable {
                return create_audio_service(move(handle));
            }, 8 * MiB);
        }
        if (type == WebView::ProcessType::MediaServer) {
            return NativeComponent::start([handle = move(handle)]() mutable {
                return create_media_service(move(handle));
            }, 8 * MiB);
        }
        if (type == WebView::ProcessType::ImageDecoder) {
            return NativeComponent::start([handle = move(handle)]() mutable {
                return create_image_decoder_service(move(handle));
            }, 8 * MiB);
        }
        if (type == WebView::ProcessType::Compositor) {
            return NativeComponent::start_on_loop(gpu_owner, [handle = move(handle), state]() mutable -> NativeComponent::InitResult {
                NativePresentationFactory presentation;
                if (state->create_presentation)
                    presentation = [state](u64 id) { return state->create_presentation(id); };
                return create_compositor_service(move(handle), TRY(state->create_backend()), move(presentation));
            });
        }
        if (type != WebView::ProcessType::WebContent) return Error::from_errno(ENOTSUP);
        if (web_owner && (web_owner.ptr() == gpu_owner.ptr() || web_owner.ptr() == http_owner.ptr()))
            return Error::from_errno(EDEADLK);
        // There is one main-thread Web VM per native address space. Reject a
        // second launch instead of racing its global heap and platform plugins.
        auto web_options = TRY(parse_web_content_options(options.arguments));
        NativeComponent::Initializer initialize = [handle = move(handle), &fonts, state, web_options]() mutable -> NativeComponent::InitResult {
            // Hosted startup and teardown run on the same event loop. The UI can
            // observe a disconnected transport while that owner is still joining
            // the old VM's workers. Acquire the VM here, after queued teardown.
            bool expected = false;
            if (!state->web_active.compare_exchange_strong(expected, true))
                return Error::from_errno(EBUSY);
            auto lease = make<WebLease>(state);
            auto service = TRY(create_web_content_service(move(handle), fonts, web_options));
            return make<OwnedWebContent>(move(lease), move(service));
        };
        if (web_owner) return NativeComponent::start_on_loop(*web_owner, move(initialize));
        return NativeComponent::start(move(initialize), 8 * MiB);
    };
}
}
