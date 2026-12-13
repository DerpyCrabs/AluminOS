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
        Function<void(ReadonlyBytes)> observer;
        size_t bytes { 0 };
        size_t attachment_count { 0 };
        bool open { true };
        bool interrupted { false };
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
        own.observer = {};
        auto& peer = inbox[side ^ 1];
        if (peer.observer) peer.observer({});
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
void TransportNative::set_incoming_message_observer(Function<void(ReadonlyBytes)> observer)
{
    VERIFY(m_endpoint);
    auto& channel = *m_endpoint->channel;
    MutexLocker lock(channel.mutex);
    auto& inbox = channel.inbox[m_endpoint->side];
    inbox.observer = move(observer);
    if (!inbox.observer) return;
    for (auto const& message : inbox.messages)
        inbox.observer(message->bytes.bytes());
    if (!channel.inbox[m_endpoint->side ^ 1].open)
        inbox.observer({});
}
static thread_local TransportNative::FrameBatch* active_batch;

TransportNative::FrameBatch::FrameBatch(TransportNative& transport)
    : m_channel(transport.m_endpoint->channel)
    , m_sender(transport.m_endpoint->side)
{
    VERIFY(!active_batch);
    active_batch = this;
}

TransportNative::FrameBatch::~FrameBatch()
{
    if (!m_finished) {
        VERIFY(active_batch == this);
        active_batch = nullptr;
    }
}

static bool fits_inbox(size_t bytes, size_t messages, size_t attachments,
    size_t queued_bytes, size_t queued_messages, size_t queued_attachments)
{
    return bytes <= maximum_queued_bytes - queued_bytes
        && messages <= maximum_queued_messages - queued_messages
        && attachments <= MAX_MESSAGE_FD_COUNT - queued_attachments;
}

ErrorOr<void> TransportNative::FrameBatch::commit()
{
    if (m_finished)
        return Error::from_errno(EINVAL);
    VERIFY(active_batch == this);
    active_batch = nullptr;
    m_finished = true;
    auto peer = m_sender ^ 1;
    MutexLocker lock(m_channel->mutex);
    auto& destination = m_channel->inbox[peer];
    if (!destination.open || !m_channel->inbox[m_sender].open)
        return Error::from_errno(EPIPE);
    if (!fits_inbox(m_bytes, m_messages.size(), m_attachments,
            destination.bytes, destination.messages.size(), destination.attachment_count))
        return Error::from_errno(ENOBUFS);
    TRY(destination.messages.try_ensure_capacity(destination.messages.size() + m_messages.size()));
    for (auto& message : m_messages) {
        if (destination.observer) destination.observer(message->bytes.bytes());
        destination.messages.unchecked_append(move(message));
    }
    destination.bytes += m_bytes;
    destination.attachment_count += m_attachments;
    m_channel->notify(peer);
    return {};
}

ErrorOr<void> TransportNative::post_message(MessageDataType data, Vector<Attachment>& attachments)
{
    if (!m_endpoint) return Error::from_errno(EPIPE);
    auto& channel = *m_endpoint->channel;
    auto peer = m_endpoint->side ^ 1;
    auto size = data.size();
    auto count = attachments.size();
    auto* batch = active_batch;
    bool stage = batch && batch->m_channel.ptr() == &channel && batch->m_sender == m_endpoint->side;
    auto* owned = new Vector<u8>();
    owned->extend(move(data));
    auto message = make<Message>();
    message->bytes = ReceivedMessageBytes::adopt_foreign_storage(owned->span(), owned, [](void* ptr) {
        delete static_cast<Vector<u8>*>(ptr);
    });
    for (auto& attachment : attachments)
        message->attachments.enqueue(move(attachment));
    attachments.clear();
    if (stage) {
        if (!fits_inbox(size, 1, count, batch->m_bytes, batch->m_messages.size(), batch->m_attachments))
            return Error::from_errno(ENOBUFS);
        TRY(batch->m_messages.try_append(move(message)));
        batch->m_bytes += size;
        batch->m_attachments += count;
        return {};
    }
    MutexLocker lock(channel.mutex);
    auto& destination = channel.inbox[peer];
    if (!destination.open) return Error::from_errno(EPIPE);
    if (!fits_inbox(size, 1, count, destination.bytes, destination.messages.size(), destination.attachment_count))
        return Error::from_errno(ENOBUFS);
    TRY(destination.messages.try_append(move(message)));
    if (destination.observer) destination.observer(destination.messages.last()->bytes.bytes());
    destination.attachment_count += count;
    destination.bytes += size;
    channel.notify(peer);
    return {};
}
void TransportNative::wait_until_readable(Optional<MonotonicTime> deadline)
{
    if (!m_endpoint) return;
    auto& channel = *m_endpoint->channel;
    auto side = m_endpoint->side;
    channel.mutex.lock();
    auto& inbox = channel.inbox[side];
    while (inbox.messages.is_empty() && channel.inbox[side ^ 1].open && !inbox.interrupted) {
        if (!deadline.has_value()) {
            channel.readable.wait();
            continue;
        }
        auto now = MonotonicTime::now();
        if (now >= *deadline)
            break;
        (void)channel.readable.wait_for(*deadline - now);
    }
    inbox.interrupted = false;
    channel.mutex.unlock();
}
void TransportNative::interrupt_wait_until_readable()
{
    if (!m_endpoint) return;
    auto& channel = *m_endpoint->channel;
    channel.mutex.lock();
    channel.inbox[m_endpoint->side].interrupted = true;
    channel.readable.broadcast();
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
    channel.inbox[m_endpoint->side].observer = {};
    auto& hook = channel.inbox[m_endpoint->side].hook;
    if (hook) { VERIFY(hook->owner.is_current_thread()); hook->active = false; hook = nullptr; }
    channel.mutex.unlock();
    return TransportHandle(m_endpoint.release_nonnull());
}
}
