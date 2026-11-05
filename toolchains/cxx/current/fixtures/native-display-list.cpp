// SPDX-License-Identifier: MIT
#include <LibCompositing/DisplayList/DisplayList.h>
#include <LibIPC/NativeValue.h>
#include <LibIPC/Encoder.h>
#include <LibIPC/Decoder.h>
#include <LibIPC/Transport.h>
#include <stdio.h>

uint32_t current_native_display_list_probe()
{
    using List = Compositing::DisplayList;
    auto pair = MUST(IPC::Transport::create_paired());
    auto receiver = MUST(pair.remote_handle.create_transport());
    List::Properties properties { .id = 17, .compatible_visual_context_tree_structural_epoch = 4,
        .surface_clear_color = Gfx::Color::Red, .root_group_color = Gfx::Color::Blue };
    RefPtr<List> source = MUST(List::create_from_shared_buffer(properties, {}, 0, 0));
    auto storage = source->rust_handle();
    IPC::MessageBuffer message;
    IPC::Encoder encoder(message);
    MUST(encoder.encode(*source));
    MUST(message.transfer_message(*pair.local));
    // Properties may change on the producer after send, but the receiving
    // frame must keep the exact snapshot; the shared tape itself is immutable.
    source->set_surface_clear_color(Gfx::Color::Green);
    source->set_root_group_color(Gfx::Color::White);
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
    // Relaying snapshots must flatten ownership to the original storage owner.
    for (unsigned i = 0; i < 512; ++i) received = received->native_snapshot();
    if (received->rust_handle() != storage || received->tape_size() || received->run_count()) return 177;
    received = nullptr;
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
