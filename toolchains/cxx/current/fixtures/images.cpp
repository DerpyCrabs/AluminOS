// SPDX-License-Identifier: MIT
#include "../services/BrowserServices.h"
#include "FontProvider.h"
#include <AK/ScopeGuard.h>
#include <ImageDecoder/ImageDecoderClientEndpoint.h>
#include <ImageDecoder/ImageDecoderServerEndpoint.h>
#include <LibCore/EventLoop.h>
#include <LibCore/ThreadEventQueue.h>
#include <LibCore/Timer.h>
#include <LibGfx/ImageFormats/PNGWriter.h>
#include <LibIPC/ConnectionToServer.h>
#include <LibWebView/ImageDecoderControlClient.h>
#include <stdio.h>

namespace {
bool correct_pixels(Gfx::BitmapSequence const& sequence)
{
    if (sequence.bitmaps.size() != 1 || !sequence.bitmaps[0]) return false;
    auto& bitmap = *sequence.bitmaps[0];
    return bitmap.size() == Gfx::IntSize { 2, 2 }
        && bitmap.get_pixel(0, 0) == Gfx::Color::Red
        && bitmap.get_pixel(1, 0) == Gfx::Color::Green
        && bitmap.get_pixel(0, 1) == Gfx::Color::Blue
        && bitmap.get_pixel(1, 1) == Gfx::Color::White;
}
class Client final : public IPC::ConnectionToServer<ImageDecoderClientEndpoint, ImageDecoderServerEndpoint> {
public:
    explicit Client(NonnullOwnPtr<IPC::Transport> transport)
        : IPC::ConnectionToServer<ImageDecoderClientEndpoint, ImageDecoderServerEndpoint>(*this, move(transport)) { }
    bool decoded { false }, rejected { false };
private:
    void did_decode_image(i64 id, bool animated, u32, Gfx::BitmapSequence frames, Vector<u32>, Gfx::FloatPoint, Gfx::ColorSpace, i64 session) override
    {
        VERIFY(id == 1 && !animated && session == 0 && correct_pixels(frames));
        decoded = true;
    }
    void did_fail_to_decode_image(i64 id, String) override { VERIFY(id == 2); rejected = true; }
    void did_decode_animation_frames(i64, Gfx::BitmapSequence) override { VERIFY_NOT_REACHED(); }
    void did_fail_animation_decode(i64, String) override { VERIFY_NOT_REACHED(); }
    void die() override { }
};
}
uint32_t current_images_probe()
{
    auto bitmap = MUST(Gfx::Bitmap::create(Gfx::BitmapFormat::BGRA8888, { 2, 2 }));
    bitmap->set_pixel(0, 0, Gfx::Color::Red);
    bitmap->set_pixel(1, 0, Gfx::Color::Green);
    bitmap->set_pixel(0, 1, Gfx::Color::Blue);
    bitmap->set_pixel(1, 1, Gfx::Color::White);
    auto png = MUST(Gfx::PNGWriter::encode(*bitmap));
    auto data = MUST(Core::AnonymousBuffer::create_with_size(png.size()));
    memcpy(data.data<void>(), png.data(), png.size());
    WebView::Process::set_native_factory(AluminOS::browser_service_factory(fixture_font_provider(), Core::EventLoop::current_weak(),
        []() -> ErrorOr<RefPtr<Gfx::SkiaBackendContext>> { return nullptr; }));
    ScopeGuard reset = [] { WebView::Process::set_native_factory({}); };
    for (unsigned lifetime = 0; lifetime < 2; ++lifetime) {
        auto spawned = MUST(WebView::Process::spawn_with_transport(WebView::ProcessType::ImageDecoder, {}, false));
        auto control = make_ref_counted<WebView::ImageDecoderControlClient>(move(spawned.transport));
        auto channel = MUST(IPC::TransportHandle::create_pair());
        control->async_connect_new_client(channel.first);
        auto client = adopt_ref(*new Client(MUST(channel.second.create_transport())));
        namespace M = Messages::ImageDecoderServer;
        auto response = client->send_sync<M::DecodeFirstFrameSynchronously>(data, Optional<ByteString> { "image/png" });
        if (!correct_pixels(response->bitmaps())) return 141;
        {
            // Two clients can own separate decoder services in one native
            // address space; retiring one must not touch the other's registry.
            auto other = MUST(WebView::Process::spawn_with_transport(WebView::ProcessType::ImageDecoder, {}, false));
            auto other_control = make_ref_counted<WebView::ImageDecoderControlClient>(move(other.transport));
            auto peer_channel = MUST(IPC::TransportHandle::create_pair());
            other_control->async_connect_new_client(peer_channel.first);
            auto peer = adopt_ref(*new Client(MUST(peer_channel.second.create_transport())));
            other_control->shutdown();
            auto pixels = peer->send_sync<M::DecodeFirstFrameSynchronously>(data, Optional<ByteString> { "image/png" });
            if (!correct_pixels(pixels->bitmaps())) return 144;
            peer->shutdown();
            if (MUST(other.process.native_component()->join(AK::Duration::from_seconds(3))) != 0) return 145;
        }
        MUST(client->post_message(M::DecodeImage(data, {}, {}, 1)));
        MUST(client->post_message(M::DecodeImage(MUST(Core::AnonymousBuffer::create_with_size(4)), {}, {}, 2)));
        bool expired = false;
        auto timeout = Core::Timer::create_single_shot(AK::Duration::from_seconds(3), [&] { expired = true; });
        timeout->start();
        while ((!client->decoded || !client->rejected) && !expired) Core::EventLoop::current().pump();
        timeout->stop();
        if (expired) return 142;
        // Retire while decode completions may still be queued on the owner.
        for (i64 id = 10; id < 18; ++id) MUST(client->post_message(M::DecodeImage(data, {}, {}, id)));
        control->shutdown();
        client->shutdown();
        if (MUST(spawned.process.native_component()->join(AK::Duration::from_seconds(3))) != 0) return 143;
        Core::ThreadEventQueue::current().process();
    }
    fprintf(stderr, "current-images: upstream-service=verified sync-pixels=verified async-pixels=verified invalid-data=rejected pending-shutdown=joined independent-services=verified lifetimes=2\n");
    return 0;
}
