// SPDX-License-Identifier: MIT
#pragma once
#include <LibWeb/Compositor/CompositorFrame.h>
#include <LibIPC/Decoder.h>
#include <LibIPC/Encoder.h>
#include <LibIPC/NativeValue.h>
#include <AK/Mutex.h>

namespace AluminOS {
// One atomic publication: resources, commands, scroll state, viewport and the
// recording's native capture cannot be interleaved with another publication.
class NativeFrameBatch final : public AtomicRefCounted<NativeFrameBatch> {
public:
    static NonnullRefPtr<NativeFrameBatch> create(Web::Compositor::CompositorFrame frame)
    {
        if (frame.display_list_update.has_value())
            frame.display_list_update->display_list = frame.display_list_update->display_list->native_snapshot();
        return adopt_ref(*new NativeFrameBatch(move(frame)));
    }
    ErrorOr<Web::Compositor::CompositorFrame> take()
    {
        MutexLocker lock(m_mutex);
        if (!m_frame.has_value()) return Error::from_errno(EINVAL);
        auto frame = m_frame.release_value();
        return frame;
    }
private:
    explicit NativeFrameBatch(Web::Compositor::CompositorFrame frame) : m_frame(move(frame)) { }
    Mutex m_mutex;
    Optional<Web::Compositor::CompositorFrame> m_frame;
};
}
namespace IPC {
template<> inline ErrorOr<void> encode(Encoder& encoder, NonnullRefPtr<AluminOS::NativeFrameBatch> const& frame)
{
    return encoder.append_attachment(Attachment::from_native_value(NativeValueOf<NonnullRefPtr<AluminOS::NativeFrameBatch>>::create(frame)));
}
template<> inline ErrorOr<NonnullRefPtr<AluminOS::NativeFrameBatch>> decode(Decoder& decoder)
{
    if (decoder.attachments().is_empty()) return Error::from_errno(EINVAL);
    return NativeValueOf<NonnullRefPtr<AluminOS::NativeFrameBatch>>::take(TRY(decoder.attachments().dequeue().take_native_value()));
}
}
