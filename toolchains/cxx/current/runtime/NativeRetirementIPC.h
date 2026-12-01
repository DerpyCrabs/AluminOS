// SPDX-License-Identifier: MIT
#pragma once
#include "NativeRetirement.h"
#include <LibIPC/Decoder.h>
#include <LibIPC/Encoder.h>
#include <LibIPC/NativeValue.h>
namespace AluminOS {
// The sending owner keeps the completion token while the queue owns this transfer.
// Dropping an unread message must wake the owner waiting for page destruction.
class NativeRetirementTransfer final : public AtomicRefCounted<NativeRetirementTransfer> {
public:
    explicit NativeRetirementTransfer(NonnullRefPtr<NativeRetirement> retirement)
        : m_retirement(move(retirement))
    {
    }

    ~NativeRetirementTransfer()
    {
        if (m_retirement)
            m_retirement->complete(EPIPE);
    }

    ErrorOr<NonnullRefPtr<NativeRetirement>> take()
    {
        if (!m_retirement)
            return Error::from_errno(EINVAL);
        return m_retirement.release_nonnull();
    }

private:
    RefPtr<NativeRetirement> m_retirement;
};
}

namespace IPC {
template<> inline ErrorOr<void> encode(Encoder& encoder, NonnullRefPtr<AluminOS::NativeRetirement> const& retirement)
{
    auto transfer = adopt_ref(*new AluminOS::NativeRetirementTransfer(retirement));
    return encoder.append_attachment(Attachment::from_native_value(
        NativeValueOf<decltype(transfer)>::create(move(transfer))));
}

template<> inline ErrorOr<NonnullRefPtr<AluminOS::NativeRetirement>> decode(Decoder& decoder)
{
    if (decoder.attachments().is_empty())
        return Error::from_errno(EINVAL);
    auto value = TRY(decoder.attachments().dequeue().take_native_value());
    auto transfer = TRY(NativeValueOf<NonnullRefPtr<AluminOS::NativeRetirementTransfer>>::take(move(value)));
    return transfer->take();
}
}
