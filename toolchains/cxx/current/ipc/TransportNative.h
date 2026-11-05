// SPDX-License-Identifier: MIT
#pragma once
#include <AK/AtomicRefCounted.h>
#include <AK/ConditionVariable.h>
#include <AK/Function.h>
#include <AK/Mutex.h>
#include <AK/Queue.h>
#include <AK/RefPtr.h>
#include <LibCore/EventLoop.h>
#include <LibIPC/Attachment.h>
#include <LibIPC/Forward.h>
#include <LibIPC/ReceivedMessageBytes.h>
#include <LibIPC/TransportHandle.h>

namespace IPC {
class NativeChannel;
// A move-only endpoint capability. Dropping an unadopted/transferred endpoint
// closes it, including while its peer still has queued incoming messages.
class NativeEndpoint {
public:
    AK_ALLOC_WITH_KMALLOC;
    NativeEndpoint(NonnullRefPtr<NativeChannel>, unsigned);
    ~NativeEndpoint();
    NonnullRefPtr<NativeChannel> channel;
    unsigned side;
};
class TransportNative {
    AK_MAKE_NONCOPYABLE(TransportNative);
    AK_MAKE_NONMOVABLE(TransportNative);
public:
    AK_ALLOC_WITH_KMALLOC;
    struct Paired { NonnullOwnPtr<TransportNative> local; TransportHandle remote_handle; };
    static ErrorOr<Paired> create_paired();
    explicit TransportNative(NonnullOwnPtr<NativeEndpoint>);
    ~TransportNative();
    void set_up_read_hook(Function<void()>);
    bool is_open() const;
    void close();
    void close_after_sending_all_pending_messages() { close(); }
    void wait_until_readable();
    // Posting transfers a complete message directly to the peer's owned queue.
    void flush() { }
    void wait_until_incoming_is_current() { }
    ErrorOr<void> post_message(MessageDataType, Vector<Attachment>&);
    enum class ShouldShutdown { No, Yes };
    struct Message {
        AK_ALLOC_WITH_KMALLOC;
        ReceivedMessageBytes bytes;
        Queue<Attachment> attachments;
    };
    ShouldShutdown read_as_many_messages_as_possible_without_blocking(Function<void(Message&&)>&&);
    ErrorOr<TransportHandle> release_for_transfer();
    static ErrorOr<TransportHandlePair> create_handle_pair();
private:
    OwnPtr<NativeEndpoint> m_endpoint;
};
}
