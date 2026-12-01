// SPDX-License-Identifier: MIT
#include <LibIPC/Message.h>
#include <LibIPC/RawAttachment.h>
#include <LibIPC/NativeValue.h>
#include <AluminOSNativeRuntime/NativeFrameCaptureIPC.h>
#include <AluminOSNativeRuntime/NativeRetirementIPC.h>
#include <LibIPC/Encoder.h>
#include <LibIPC/Decoder.h>
#include <LibIPC/Transport.h>
#include <stdio.h>

namespace { unsigned capture_releases[2]; void release_capture(u64 id) { VERIFY(id == 1 || id == 2); ++capture_releases[id-1]; } }

extern "C" bool aluminos_display_list_attachment_probe(void (*relay)(IPC::RawAttachment*));

static void relay_chunk_attachment(IPC::RawAttachment* raw)
{
    auto pair = MUST(IPC::Transport::create_paired());
    auto receiver = MUST(pair.remote_handle.create_transport());
    auto message = IPC::adopt_encoded_message({}, { raw, 1 });
    MUST(message.transfer_message(*pair.local));
    bool received = false;
    receiver->read_as_many_messages_as_possible_without_blocking([&](auto&& incoming) {
        Vector<IPC::Attachment> attachments;
        attachments.append(incoming.attachments.dequeue());
        VERIFY(incoming.attachments.is_empty());
        auto result = IPC::release_raw_attachments(move(attachments));
        *raw = result[0];
        received = true;
    });
    VERIFY(received);
}

uint32_t current_native_display_list_probe()
{
    if (!aluminos_display_list_attachment_probe(relay_chunk_attachment)) return 176;
    auto pair = MUST(IPC::Transport::create_paired());
    auto receiver = MUST(pair.remote_handle.create_transport());
    for (bool commit : { false, true }) {
        unsigned delivered = 0;
        auto releases_before = capture_releases[0];
        {
            IPC::Transport::FrameBatch batch(*pair.local);
            for (u32 sequence = 0; sequence < 2; ++sequence) {
                IPC::MessageBuffer part;
                IPC::Encoder part_encoder(part);
                RefPtr<AluminOS::NativeFrameCapture> token = AluminOS::NativeFrameCapture::adopt(1, 7, sequence + 13, 640, 480, release_capture);
                MUST(part_encoder.encode(sequence));
                MUST(part_encoder.encode(token));
                MUST(part.transfer_message(*pair.local));
                receiver->read_as_many_messages_as_possible_without_blocking([&](auto&&) { ++delivered; });
                if (delivered || capture_releases[0] != releases_before) return 184;
            }
            if (commit) {
                MUST(batch.commit());
                if (!batch.commit().is_error()) return 185;
            }
        }
        receiver->read_as_many_messages_as_possible_without_blocking([&](auto&& incoming) {
            FixedMemoryStream stream(incoming.bytes.bytes());
            IPC::Decoder decoder(stream, incoming.attachments);
            VERIFY(MUST(decoder.decode<u32>()) == delivered);
            auto token = MUST(decoder.decode<RefPtr<AluminOS::NativeFrameCapture>>());
            VERIFY(token && token->revision == delivered + 13);
            ++delivered;
        });
        if (delivered != (commit ? 2u : 0u) || capture_releases[0] != releases_before + 2) return 186;
    }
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
            rejected = decoder.decode<RefPtr<AluminOS::NativeFrameCapture>>().is_error();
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
    auto retirement = AluminOS::NativeRetirement::create(7);
    IPC::MessageBuffer barrier;
    IPC::Encoder barrier_encoder(barrier);
    MUST(barrier_encoder.encode(retirement));
    MUST(barrier.transfer_message(*pair.local));
    if (retirement->outcome().has_value()) return 187;
    receiver->close(); // Release reenters the same channel: no channel mutex held.
    if (retirement->outcome() != EPIPE) return 188;
    if (released != 1) return 180;
    fprintf(stderr, "current-native-display-list: chunks=shared producer-release=survived relay=512 missing-and-wrong-attachments=rejected cancelled-payload=released-outside-lock\n");
    return 0;
}
