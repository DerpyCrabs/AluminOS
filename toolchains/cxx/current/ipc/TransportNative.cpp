// SPDX-License-Identifier: MIT
#include <LibIPC/TransportNative.h>
#include <LibIPC/Limits.h>
#include <AK/ScopeGuard.h>
#include <AK/ThreadID.h>

namespace IPC {
namespace {
// This bound is for control traffic; pixels and shared buffers are attachments.
constexpr size_t maximum_queued_bytes = 16 * MiB;
constexpr size_t maximum_queued_messages = 4096;
struct ReadHook : AtomicRefCounted<ReadHook> {
    explicit ReadHook(Function<void()> callback)
        : loop(Core::EventLoop::current_weak()), callback(move(callback)) { }
    AK::ThreadID owner { AK::ThreadID::current() };
    NonnullRefPtr<Core::WeakEventLoopReference> loop;
    Function<void()> callback;
    bool scheduled { false }; // Protected by the channel mutex.
    bool active { true }; // Accessed only on the receiving owner.
};
}
class NativeChannel : public AtomicRefCounted<NativeChannel> {
public:
    struct Inbox {
        Vector<NonnullOwnPtr<TransportNative::Message>> messages;
        RefPtr<ReadHook> hook;
        size_t bytes { 0 };
        size_t attachment_count { 0 };
        bool open { true };
    };
    Mutex mutex;
    ConditionVariable readable { mutex };
    Inbox inbox[2];
    // Call with mutex held. The loop queues an owned capture, never dispatches
    // it inline. The callback drops the lock before entering Connection code.
    void notify(unsigned side)
    {
        readable.broadcast();
        auto hook = inbox[side].hook;
        if (!hook || hook->scheduled) return;
        auto loop = hook->loop->take();
        if (!loop) return;
        hook->scheduled = true;
        (*loop)->deferred_invoke([self = NonnullRefPtr<NativeChannel>(*this), hook, side] {
            self->mutex.lock();
            hook->scheduled = false;
            bool ready = !self->inbox[side].messages.is_empty() || !self->inbox[side ^ 1].open;
            self->mutex.unlock();
            if (hook->active && ready) hook->callback();
        });
    }
    void close(unsigned side)
    {
        Vector<NonnullOwnPtr<TransportNative::Message>> discarded;
        mutex.lock();
        auto& own = inbox[side];
        own.open = false;
        if (own.hook) { VERIFY(own.hook->owner.is_current_thread()); own.hook->active = false; own.hook = nullptr; }
        discarded = move(own.messages);
        own.bytes = 0;
        own.attachment_count = 0;
        notify(side ^ 1);
        mutex.unlock();
        // Attachments can close other channels. Release them outside this lock.
    }
};
NativeEndpoint::NativeEndpoint(NonnullRefPtr<NativeChannel> value, unsigned index)
    : channel(move(value)), side(index) { VERIFY(side < 2); }
NativeEndpoint::~NativeEndpoint() { channel->close(side); }
TransportNative::TransportNative(NonnullOwnPtr<NativeEndpoint> endpoint) : m_endpoint(move(endpoint)) { }
TransportNative::~TransportNative() { close(); }
ErrorOr<TransportHandlePair> TransportNative::create_handle_pair()
{
    auto channel = adopt_ref(*new NativeChannel);
    return TransportHandlePair { TransportHandle(make<NativeEndpoint>(channel, 0)), TransportHandle(make<NativeEndpoint>(channel, 1)) };
}
ErrorOr<TransportNative::Paired> TransportNative::create_paired()
{
    auto pair = TRY(create_handle_pair());
    return Paired { TRY(pair.first.create_transport()), move(pair.second) };
}
bool TransportNative::is_open() const { return m_endpoint != nullptr; }
void TransportNative::close() { m_endpoint = nullptr; }
void TransportNative::set_up_read_hook(Function<void()> callback)
{
    VERIFY(m_endpoint);
    auto hook = adopt_ref(*new ReadHook(move(callback)));
    auto& channel = *m_endpoint->channel;
    auto side = m_endpoint->side;
    channel.mutex.lock();
    if (channel.inbox[side].hook) { VERIFY(channel.inbox[side].hook->owner.is_current_thread()); channel.inbox[side].hook->active = false; }
    channel.inbox[side].hook = move(hook);
    if (!channel.inbox[side].messages.is_empty() || !channel.inbox[side ^ 1].open)
        channel.notify(side);
    channel.mutex.unlock();
}
ErrorOr<void> TransportNative::post_message(MessageDataType data, Vector<Attachment>& attachments)
{
    if (!m_endpoint) return Error::from_errno(EPIPE);
    auto& channel = *m_endpoint->channel;
    auto peer = m_endpoint->side ^ 1;
    channel.mutex.lock();
    ScopeGuard unlock = [&] { channel.mutex.unlock(); };
    auto& destination = channel.inbox[peer];
    if (!destination.open) return Error::from_errno(EPIPE);
    if (attachments.size() > MAX_MESSAGE_FD_COUNT - destination.attachment_count) return Error::from_errno(ENOBUFS);
    if (data.size() > maximum_queued_bytes - destination.bytes || destination.messages.size() >= maximum_queued_messages)
        return Error::from_errno(ENOBUFS);
    Vector<u8> bytes;
    bytes.extend(move(data));
    auto message = make<Message>();
    message->bytes = ReceivedMessageBytes::from_vector(move(bytes));
    destination.attachment_count += attachments.size();
    for (auto& attachment : attachments) message->attachments.enqueue(move(attachment));
    attachments.clear();
    destination.bytes += message->bytes.bytes().size();
    destination.messages.append(move(message));
    channel.notify(peer);
    return {};
}
void TransportNative::wait_until_readable()
{
    if (!m_endpoint) return;
    auto& channel = *m_endpoint->channel;
    auto side = m_endpoint->side;
    channel.mutex.lock();
    while (channel.inbox[side].messages.is_empty() && channel.inbox[side ^ 1].open)
        channel.readable.wait();
    channel.mutex.unlock();
}
TransportNative::ShouldShutdown TransportNative::read_as_many_messages_as_possible_without_blocking(Function<void(Message&&)>&& callback)
{
    if (!m_endpoint) return ShouldShutdown::Yes;
    // A handler may close or destroy the transport. Retain only channel state.
    auto channel = m_endpoint->channel;
    auto side = m_endpoint->side;
    Vector<NonnullOwnPtr<Message>> batch;
    channel->mutex.lock();
    batch = move(channel->inbox[side].messages);
    channel->inbox[side].bytes = 0;
    channel->inbox[side].attachment_count = 0;
    bool eof = !channel->inbox[side ^ 1].open;
    channel->mutex.unlock();
    for (auto& message : batch) callback(move(*message));
    return eof ? ShouldShutdown::Yes : ShouldShutdown::No;
}
ErrorOr<TransportHandle> TransportNative::release_for_transfer()
{
    if (!m_endpoint) return Error::from_errno(EBADF);
    auto& channel = *m_endpoint->channel;
    channel.mutex.lock();
    auto& hook = channel.inbox[m_endpoint->side].hook;
    if (hook) { VERIFY(hook->owner.is_current_thread()); hook->active = false; hook = nullptr; }
    channel.mutex.unlock();
    return TransportHandle(m_endpoint.release_nonnull());
}
}
