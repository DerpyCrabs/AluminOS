// SPDX-License-Identifier: MIT
#pragma once
#include "NativeFrameCapture.h"
#include <LibIPC/Decoder.h>
#include <LibIPC/Encoder.h>
#include <LibIPC/NativeValue.h>

namespace IPC {
template<> inline ErrorOr<void> encode(Encoder& encoder, RefPtr<AluminOS::NativeFrameCapture> const& capture)
{
    TRY(encoder.encode(bool(capture)));
    if (capture)
        TRY(encoder.append_attachment(Attachment::from_native_value(
            NativeValueOf<NonnullRefPtr<AluminOS::NativeFrameCapture>>::create(*capture))));
    return {};
}
template<> inline ErrorOr<RefPtr<AluminOS::NativeFrameCapture>> decode(Decoder& decoder)
{
    if (!TRY(decoder.decode<bool>())) return RefPtr<AluminOS::NativeFrameCapture> {};
    if (decoder.attachments().is_empty()) return Error::from_errno(EINVAL);
    auto value = TRY(decoder.attachments().dequeue().take_native_value());
    return RefPtr<AluminOS::NativeFrameCapture> { TRY(NativeValueOf<NonnullRefPtr<AluminOS::NativeFrameCapture>>::take(move(value))) };
}
}
