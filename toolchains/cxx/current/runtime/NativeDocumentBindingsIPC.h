// SPDX-License-Identifier: MIT
#pragma once
#include "NativeDocumentBindings.h"
#include <LibIPC/Decoder.h>
#include <LibIPC/Encoder.h>
#include <LibIPC/NativeValue.h>
namespace IPC {
template<> inline ErrorOr<void> encode(Encoder& encoder, NonnullRefPtr<AluminOS::NativeDocumentBindings> const& bindings)
{
    return encoder.append_attachment(Attachment::from_native_value(
        NativeValueOf<NonnullRefPtr<AluminOS::NativeDocumentBindings>>::create(bindings)));
}
template<> inline ErrorOr<NonnullRefPtr<AluminOS::NativeDocumentBindings>> decode(Decoder& decoder)
{
    if (decoder.attachments().is_empty()) return Error::from_errno(EINVAL);
    auto value = TRY(decoder.attachments().dequeue().take_native_value());
    return NativeValueOf<NonnullRefPtr<AluminOS::NativeDocumentBindings>>::take(move(value));
}
}
