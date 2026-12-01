// SPDX-License-Identifier: MIT
#pragma once
#include "skia_native_context.h"
#include <AluminOSNativeRuntime/NativeVideoSurface.h>
#include <AK/AtomicRefCounted.h>
#include <AK/Function.h>
#include <AK/OwnPtr.h>
#include <AK/Vector.h>
#include <LibCore/EventLoop.h>
#include <pthread.h>
extern "C" { struct AVFrame; }
namespace AluminOS {
// Decode output is also the H264 DPB in NVK. A GPU snapshot separates its mutable
// layout/reference lifetime from the immutable surfaces held by the compositor.
// All Vulkan operations run on owner; leases may be dropped on any thread.
class NativeVideoFramePool final : public AtomicRefCounted<NativeVideoFramePool> {
public:
    static constexpr size_t capacity = 8;
    NativeVideoFramePool(aluminos_skia_context const&, NonnullRefPtr<Core::WeakEventLoopReference>);
    ~NativeVideoFramePool();
    // On success consumes frame. EAGAIN means all bounded slots are in use.
    ErrorOr<NonnullRefPtr<NativeVideoSurface>> snapshot(AVFrame*&);
    void release(size_t);
    void set_slot_freed_callback(Function<void()> callback) { assert_owner(); m_available = move(callback); }
    static size_t live_pools();
    static u64 live_snapshot_bytes();
private:
    struct Slot;
    void assert_owner() const;
    ErrorOr<NonnullOwnPtr<Slot>> create_slot(Gfx::IntSize);
    void retire_copy(Slot&);
    aluminos_skia_context m_native;
    NonnullRefPtr<Core::WeakEventLoopReference> m_loop;
    pthread_t m_owner;
    VkCommandPool m_commands { VK_NULL_HANDLE };
    Vector<NonnullOwnPtr<Slot>> m_slots;
    Function<void()> m_available;
};
}
