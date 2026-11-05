// SPDX-License-Identifier: MIT
#include <LibCompositing/DisplayList/DisplayList.h>
#include <LibIPC/NativeValue.h>
#include <AluminOSNativeRuntime/NativeFrameBatch.h>
#include <LibIPC/Encoder.h>
#include <LibIPC/Decoder.h>
#include <LibIPC/Transport.h>
#include <stdio.h>

namespace { unsigned capture_releases[2]; void release_capture(u64 id) { VERIFY(id == 1 || id == 2); ++capture_releases[id-1]; } }

uint32_t current_native_display_list_probe()
{
    using List = Compositing::DisplayList;
    auto pair = MUST(IPC::Transport::create_paired());
    auto receiver = MUST(pair.remote_handle.create_transport());
    List::Properties properties { .id = 17, .compatible_visual_context_tree_structural_epoch = 4,
        .surface_clear_color = Gfx::Color::Red, .root_group_color = Gfx::Color::Blue };
    RefPtr<List> source = MUST(List::create_from_shared_buffer(properties, {}, 0, 0));
    capture_releases[0] = capture_releases[1] = 0;
    source->set_native_frame_capture(AluminOS::NativeFrameCapture::adopt(1, 7, 11, 1280, 720, release_capture));
    auto storage = source->rust_handle();
    IPC::MessageBuffer message;
    IPC::Encoder encoder(message);
    MUST(encoder.encode(*source));
    MUST(message.transfer_message(*pair.local));
    // Properties may change on the producer after send, but the receiving
    // frame must keep the exact snapshot; the shared tape itself is immutable.
    source->set_surface_clear_color(Gfx::Color::Green);
    source->set_root_group_color(Gfx::Color::White);
    source->set_native_frame_capture(AluminOS::NativeFrameCapture::adopt(2, 7, 12, 640, 480, release_capture));
    source = nullptr;
    RefPtr<List> received;
    receiver->read_as_many_messages_as_possible_without_blocking([&](auto&& incoming) {
        FixedMemoryStream stream(incoming.bytes.bytes());
        IPC::Decoder decoder(stream, incoming.attachments);
        received = MUST(decoder.decode<NonnullRefPtr<List>>());
        VERIFY(incoming.attachments.is_empty());
    });
    if (!received || received->rust_handle() != storage || received->id() != 17
        || received->compatible_visual_context_tree_structural_epoch() != 4
        || received->surface_clear_color() != Gfx::Color::Red || received->root_group_color() != Gfx::Color::Blue) return 176;
    auto capture = received->native_frame_capture();
    if (!capture || capture->id != 1 || capture->view != 7 || capture->revision != 11
        || capture->width != 1280 || capture->height != 720 || capture_releases[0]) return 181;
    capture = nullptr;
    // Relaying snapshots must flatten ownership to the original storage owner.
    for (unsigned i = 0; i < 512; ++i) received = received->native_snapshot();
    if (received->rust_handle() != storage || received->tape_size() || received->run_count()) return 177;
    if (received->native_frame_capture()->id != 1) return 182;
    received = nullptr;
    if (capture_releases[0] != 1 || capture_releases[1] != 1) return 183;
    {
        Web::Compositor::CompositorFrame frame;
        frame.context_id = Web::CompositorContextId { 7 };
        frame.native_capture = AluminOS::NativeFrameCapture::adopt(1, 7, 13, 640, 480, release_capture);
        frame.present_viewport_rect = Gfx::IntRect(0,0,640,480);
        auto batch = AluminOS::NativeFrameBatch::create(move(frame));
        auto restored = MUST(batch->take());
        if (!batch->take().is_error() || restored.context_id.value() != 7
            || !restored.native_capture || restored.native_capture->revision != 13
            || *restored.present_viewport_rect != Gfx::IntRect(0,0,640,480)) return 184;
        if (capture_releases[0] != 1) return 185;
    }
    if (capture_releases[0] != 2) return 186;
    for (unsigned failure = 0; failure < 3; ++failure) {
        IPC::MessageBuffer bad;
        IPC::Encoder bad_encoder(bad);
        MUST(bad_encoder.encode(u8(failure == 0 ? 2 : 1)));
        if (failure == 2) MUST(bad_encoder.append_attachment(IPC::Attachment::from_native_value(IPC::NativeValueOf<u64>::create(42))));
        MUST(bad.transfer_message(*pair.local));
        bool rejected = false;
        receiver->read_as_many_messages_as_possible_without_blocking([&](auto&& incoming) {
            FixedMemoryStream stream(incoming.bytes.bytes());
            IPC::Decoder decoder(stream, incoming.attachments);
            rejected = decoder.decode<NonnullRefPtr<List>>().is_error();
        });
        if (!rejected) return 178;
    }
    struct ReleaseProbe final : AtomicRefCounted<ReleaseProbe> {
        explicit ReleaseProbe(Function<void()> callback) : callback(move(callback)) { }
        ~ReleaseProbe() { callback(); }
        Function<void()> callback;
    };
    unsigned released = 0;
    RefPtr<ReleaseProbe> retained = adopt_ref(*new ReleaseProbe([&] { ++released; pair.local->close(); }));
    IPC::MessageBuffer cancelled;
    IPC::Encoder cancelled_encoder(cancelled);
    MUST(cancelled_encoder.encode(u8 { 1 }));
    MUST(cancelled_encoder.append_attachment(IPC::Attachment::from_native_value(
        IPC::NativeValueOf<NonnullRefPtr<ReleaseProbe>>::create(*retained))));
    MUST(cancelled.transfer_message(*pair.local));
    retained = nullptr;
    if (released) return 179;
    receiver->close(); // Release reenters the same channel: no channel mutex held.
    if (released != 1) return 180;
    fprintf(stderr, "current-native-display-list: tape=shared properties=send-snapshot producer-release=survived relay=512 missing-and-wrong-attachments=rejected cancelled-payload=released-outside-lock\n");
    return 0;
}
