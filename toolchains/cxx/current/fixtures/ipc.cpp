// SPDX-License-Identifier: MIT
#include <LibIPC/Transport.h>
#include <LibIPC/Encoder.h>
#include <LibIPC/Decoder.h>
#include <LibCore/AnonymousBuffer.h>
#include <LibCore/EventLoop.h>
#include <LibCore/ThreadEventQueue.h>
#include <LibCore/Timer.h>
#include <pthread.h>
#include <stdio.h>

namespace {
bool owner_loop_roundtrip()
{
    using Transport = IPC::Transport;
    auto pair = MUST(Transport::create_paired());
    struct Worker {
        IPC::TransportHandle handle;
        bool completed { false };
    } worker { move(pair.remote_handle) };
    pthread_t thread;
    VERIFY(pthread_create(&thread, nullptr, [](void* p) -> void* {
        auto& worker = *static_cast<Worker*>(p);
        Core::EventLoop loop;
        auto transport = MUST(worker.handle.create_transport());
        u32 expected = 1;
        auto send = [&](u32 value) {
            IPC::MessageBuffer message;
            IPC::Encoder encoder(message);
            MUST(encoder.encode(value));
            MUST(message.transfer_message(*transport));
        };
        transport->set_up_read_hook([&] {
            auto eof = transport->read_as_many_messages_as_possible_without_blocking([&](Transport::Message&& message) {
                FixedMemoryStream stream(message.bytes.bytes());
                IPC::Decoder decoder(stream, message.attachments);
                auto number = MUST(decoder.decode<u32>());
                VERIFY(number == expected++);
                send(number);
                if (number == 64) {
                    worker.completed = true;
                    transport->close_after_sending_all_pending_messages();
                    loop.quit(0);
                }
            });
            if (eof == Transport::ShouldShutdown::Yes) loop.quit(0);
        });
        auto timer = Core::Timer::create_single_shot(AK::Duration::from_nanoseconds(123456), [&] { send(0); });
        timer->start();
        VERIFY(loop.exec() == 0);
        return nullptr;
    }, &worker) == 0);
    u32 expected = 0;
    bool done = false, timed_out = false;
    auto timeout = Core::Timer::create_single_shot(AK::Duration::from_seconds(2), [&] { timed_out = true; });
    timeout->start();
    pair.local->set_up_read_hook([&] {
        pair.local->read_as_many_messages_as_possible_without_blocking([&](Transport::Message&& message) {
            FixedMemoryStream stream(message.bytes.bytes());
            IPC::Decoder decoder(stream, message.attachments);
            auto number = MUST(decoder.decode<u32>());
            VERIFY(number == expected++);
            if (number == 64) { done = true; return; }
            IPC::MessageBuffer response;
            IPC::Encoder encoder(response);
            MUST(encoder.encode(number + 1));
            MUST(response.transfer_message(*pair.local));
        });
    });
    while (!done && !timed_out) Core::EventLoop::current().pump();
    timeout->stop();
    pair.local->close();
    VERIFY(pthread_join(thread, nullptr) == 0);
    Core::ThreadEventQueue::current().process();
    return done && !timed_out && worker.completed && expected == 65;
}
}

uint32_t current_ipc_probe()
{
    if (!owner_loop_roundtrip()) return 101;
    using Transport = IPC::Transport;
    auto pair = MUST(Transport::create_paired());
    auto remote = MUST(pair.remote_handle.create_transport());
    if (!pair.remote_handle.create_transport().is_error()) return 90;
    unsigned notifications = 0;
    remote->set_up_read_hook([&] { ++notifications; });
    auto buffer = MUST(Core::AnonymousBuffer::create_with_size(4096));
    buffer.data<u8>()[27] = 193;
    void const* original = buffer.data<void>();
    IPC::MessageBuffer encoded;
    IPC::Encoder encoder(encoded);
    MUST(encoder.encode(buffer));
    auto nested = MUST(Transport::create_paired());
    MUST(encoder.encode(nested.remote_handle));
    if (!nested.remote_handle.create_transport().is_error()) return 91;
    MUST(encoded.transfer_message(*pair.local));
    // The message owns the buffer after the producer releases its reference.
    buffer = {};
    pair.local->close_after_sending_all_pending_messages();
    Core::ThreadEventQueue::current().process();
    if (notifications != 1) return 92; // Message + close coalesce without losing EOF.
    bool received = false;
    OwnPtr<Transport> nested_remote;
    auto eof = remote->read_as_many_messages_as_possible_without_blocking([&](Transport::Message&& message) {
        FixedMemoryStream stream(message.bytes.bytes());
        IPC::Decoder decoder(stream, message.attachments);
        auto restored = MUST(decoder.decode<Core::AnonymousBuffer>());
        VERIFY(restored.data<void>() == original && restored.data<u8>()[27] == 193);
        auto handle = MUST(decoder.decode<IPC::TransportHandle>());
        nested_remote = MUST(handle.create_transport());
        VERIFY(message.attachments.is_empty());
        received = true;
    });
    if (!received || eof != Transport::ShouldShutdown::Yes) return 93;
    // Transfer a live receiver with an already-scheduled hook. The old hook
    // must never execute after its former owner's callback is retired.
    unsigned stale = 0;
    nested_remote->set_up_read_hook([&] { ++stale; });
    IPC::MessageBuffer first;
    MUST(first.append_data(reinterpret_cast<u8 const*>("a"), 1));
    MUST(first.transfer_message(*nested.local));
    auto transferred = MUST(nested_remote->release_for_transfer());
    nested_remote = nullptr;
    auto adopted = MUST(transferred.create_transport());
    unsigned fresh = 0;
    adopted->set_up_read_hook([&] { ++fresh; });
    Core::ThreadEventQueue::current().process();
    if (stale || fresh != 1) return 94;
    unsigned count = 0;
    adopted->read_as_many_messages_as_possible_without_blocking([&](Transport::Message&& m) { VERIFY(m.bytes.bytes()[0] == 'a'); ++count; });
    if (count != 1) return 95;
    // Exercise cross-thread producer ordering and blocking readability, without
    // running receiver callbacks on the producer thread.
    struct Worker { Transport* transport; } worker { nested.local.ptr() };
    pthread_t thread;
    VERIFY(pthread_create(&thread, nullptr, [](void* p) -> void* {
        auto& worker = *static_cast<Worker*>(p);
        for (u32 i = 0; i < 256; ++i) {
            IPC::MessageBuffer data;
            IPC::Encoder encoder(data);
            MUST(encoder.encode(i));
            MUST(data.transfer_message(*worker.transport));
        }
        worker.transport->close();
        return nullptr;
    }, &worker) == 0);
    u32 sequence = 0;
    for (;;) {
        adopted->wait_until_readable();
        auto status = adopted->read_as_many_messages_as_possible_without_blocking([&](Transport::Message&& m) {
            FixedMemoryStream stream(m.bytes.bytes());
            IPC::Decoder decoder(stream, m.attachments);
            VERIFY(MUST(decoder.decode<u32>()) == sequence++);
        });
        if (status == Transport::ShouldShutdown::Yes) break;
    }
    VERIFY(pthread_join(thread, nullptr) == 0);
    if (sequence != 256) return 96;
    adopted->close();
    Core::ThreadEventQueue::current().process();
    // Saturation rejects new control messages without losing the caller's
    // attachment. Closing the receiver releases its queued capabilities.
    {
        auto limited = MUST(Transport::create_paired());
        auto receiver = MUST(limited.remote_handle.create_transport());
        Vector<IPC::Attachment> no_attachments;
        for (unsigned i = 0; i < 4096; ++i)
            MUST(limited.local->post_message({}, no_attachments));
        auto capability = MUST(Transport::create_paired());
        auto endpoint = MUST(capability.remote_handle.create_transport());
        auto handle = MUST(endpoint->release_for_transfer());
        IPC::MessageBuffer held;
        IPC::Encoder encoder(held);
        MUST(encoder.encode(handle));
        if (!held.transfer_message(*limited.local).is_error() || held.attachments().size() != 1) return 99;
        receiver->close();
        if (!limited.local->post_message({}, no_attachments).is_error()) return 100;
    }
    // Wrong attachment kinds and forged sizes must not be interpreted as pointers.
    IPC::MessageBuffer malformed;
    IPC::Encoder bad(malformed);
    auto small = MUST(Core::AnonymousBuffer::create_with_size(32));
    MUST(bad.encode(true)); MUST(bad.encode(u64(64)));
    MUST(bad.append_attachment(IPC::Attachment::from_native_buffer(small)));
    auto data = malformed.take_data();
    auto attachments = malformed.take_attachments();
    Queue<IPC::Attachment> queue;
    for (auto& a : attachments) queue.enqueue(move(a));
    FixedMemoryStream stream(data.span());
    IPC::Decoder decoder(stream, queue);
    if (!decoder.decode<Core::AnonymousBuffer>().is_error()) return 97;
    auto wrong = IPC::Attachment::from_native_buffer(small);
    if (!wrong.take_native_endpoint().is_error()) return 98;
    fprintf(stderr, "current-ipc: native-queue=verified owner-loops=2 roundtrips=64 ordered=256 shared-buffer=zero-copy endpoint-transfer=verified eof-drain=verified stale-hook=cancelled forged-size=rejected\n");
    return 0;
}
