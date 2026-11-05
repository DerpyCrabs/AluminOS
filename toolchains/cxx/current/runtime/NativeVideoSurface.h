// SPDX-License-Identifier: MIT
#pragma once
#include <AK/AtomicRefCounted.h>
#include <AK/NonnullRefPtr.h>
#include <AK/Types.h>
#include <LibGfx/Size.h>

namespace AluminOS {
// An immutable decoded image lease, shared by decoder, IPC and compositor.
// Destruction may occur on any component owner: implementations must dispatch
// GPU destruction to their device owner. Never return the image to a decode
// pool while a consumer (including a queued GPU read) retains this lease.
class NativeVideoSurface : public AtomicRefCounted<NativeVideoSurface> {
public:
    virtual ~NativeVideoSurface() = default;
    u64 id() const { return m_id; }
    Gfx::IntSize size() const { return m_size; }
protected:
    NativeVideoSurface(u64 id, Gfx::IntSize size)
        : m_id(id), m_size(size)
    {
        VERIFY(id && size.width() > 0 && size.height() > 0);
    }
private:
    u64 const m_id;
    Gfx::IntSize const m_size;
};
}
