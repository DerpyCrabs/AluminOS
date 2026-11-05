// SPDX-License-Identifier: MIT
#pragma once
#include <AK/AtomicRefCounted.h>
#include <AK/NonnullRefPtr.h>
#include <AK/Types.h>

namespace AluminOS {
// One owned native capture reference. Created on the UI owner before recording;
// its immutable identity travels with the display list and pending GPU frame.
// The release callback must be valid on every participating component owner.
class NativeFrameCapture final : public AtomicRefCounted<NativeFrameCapture> {
public:
    static NonnullRefPtr<NativeFrameCapture> adopt(u64 id, u64 view, u64 revision,
        u32 width, u32 height, void (*release)(u64))
    {
        VERIFY(id && view && width && height && release);
        return adopt_ref(*new NativeFrameCapture(id,view,revision,width,height,release));
    }
    ~NativeFrameCapture() { m_release(id); }
    u64 const id, view, revision;
    u32 const width, height;
private:
    NativeFrameCapture(u64 id, u64 view, u64 revision, u32 width, u32 height, void (*release)(u64))
        : id(id), view(view), revision(revision), width(width), height(height), m_release(release) { }
    void (*const m_release)(u64);
};
}
