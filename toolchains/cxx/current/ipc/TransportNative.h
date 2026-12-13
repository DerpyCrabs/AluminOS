// SPDX-License-Identifier: MIT
#pragma once
#include <AK/AtomicRefCounted.h>
#include <AK/ConditionVariable.h>
#include <AK/Function.h>
#include <AK/Mutex.h>
#include <AK/Queue.h>
#include <AK/Time.h>
#include <AK/RefPtr.h>
#include <AK/WeakPtr.h>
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
    void set_incoming_message_observer(Function<void(ReadonlyBytes)>);
    bool is_open() const;
    void close();
    void close_after_sending_all_pending_messages() { close(); }
    void wait_until_readable(Optional<MonotonicTime> deadline = {});
    void interrupt_wait_until_readable();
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
    // Collect this thread's messages to this endpoint until the whole frame is ready.
    class FrameBatch {
        AK_MAKE_NONCOPYABLE(FrameBatch);
        AK_MAKE_NONMOVABLE(FrameBatch);
    public:
        AK_ALLOC_WITH_KMALLOC;
        explicit FrameBatch(TransportNative&);
        ~FrameBatch();
        ErrorOr<void> commit();
    private:
        friend class TransportNative;
        NonnullRefPtr<NativeChannel> m_channel;
        unsigned m_sender;
        bool m_finished { false };
        size_t m_bytes { 0 };
        size_t m_attachments { 0 };
        Vector<NonnullOwnPtr<Message>> m_messages;
    };
    ErrorOr<TransportHandle> release_for_transfer();
    static ErrorOr<TransportHandlePair> create_handle_pair();
private:
    OwnPtr<NativeEndpoint> m_endpoint;
};
}
