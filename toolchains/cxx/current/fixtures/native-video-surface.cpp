// SPDX-License-Identifier: MIT
#include <AluminOSNativeRuntime/NativeVideoSurface.h>
#include <LibMediaCodecs/VideoSurface.h>
#include <LibIPC/Encoder.h>
#include <LibIPC/Decoder.h>
#include <LibIPC/NativeValue.h>
#include <LibIPC/Transport.h>
#include <stdio.h>

uint32_t current_native_video_surface_probe()
{
    struct Lease final : AluminOS::NativeVideoSurface {
        explicit Lease(unsigned& releases) : NativeVideoSurface(71, {128,128}), releases(releases) { }
        ~Lease() override { ++releases; }
        unsigned& releases;
    };
    unsigned releases = 0;
    auto pair = MUST(IPC::Transport::create_paired());
    auto receiver = MUST(pair.remote_handle.create_transport());
    RefPtr<Media::VideoSurface> surface = MUST(Media::VideoSurface::create_from_native(adopt_ref(*new Lease(releases))));
    auto* identity = &surface->native_surface();
    {
        IPC::MessageBuffer message;
        IPC::Encoder encoder(message);
        MUST(encoder.encode(NonnullRefPtr<Media::VideoSurface>(*surface)));
        MUST(message.transfer_message(*pair.local));
    }
    surface = nullptr;
    if (releases) return 230;
    receiver->read_as_many_messages_as_possible_without_blocking([&](auto&& incoming) {
        FixedMemoryStream stream(incoming.bytes.bytes());
        IPC::Decoder decoder(stream, incoming.attachments);
        surface = MUST(decoder.decode<NonnullRefPtr<Media::VideoSurface>>());
        VERIFY(incoming.attachments.is_empty());
    });
    if (!surface || surface->id() != 71 || surface->size() != Gfx::IntSize(128,128)
        || &surface->native_surface() != identity || releases) return 231;
    surface = nullptr;
    if (releases != 1) return 232;
    for (unsigned failure = 0; failure < 3; ++failure) {
        IPC::MessageBuffer message;
        IPC::Encoder encoder(message);
        MUST(encoder.encode(u8(failure == 0 ? 2 : 1)));
        if (failure == 2)
            MUST(encoder.append_attachment(IPC::Attachment::from_native_value(IPC::NativeValueOf<u64>::create(71))));
        MUST(message.transfer_message(*pair.local));
        bool rejected = false;
        receiver->read_as_many_messages_as_possible_without_blocking([&](auto&& incoming) {
            FixedMemoryStream stream(incoming.bytes.bytes());
            IPC::Decoder decoder(stream, incoming.attachments);
            rejected = decoder.decode<NonnullRefPtr<Media::VideoSurface>>().is_error();
        });
        if (!rejected) return 233;
    }
    {
        IPC::MessageBuffer message;
        IPC::Encoder encoder(message);
        MUST(encoder.encode(MUST(Media::VideoSurface::create_from_native(adopt_ref(*new Lease(releases))))));
        MUST(message.transfer_message(*pair.local));
    }
    if (releases != 1) return 234;
    receiver->close();
    if (releases != 2) return 235;
    fprintf(stderr, "current-native-video-surface: identity=shared sender-release=survived invalid-attachments=rejected cancellation=released\n");
    return 0;
}
