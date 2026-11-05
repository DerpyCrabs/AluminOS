// SPDX-License-Identifier: MIT
#pragma once
#include "NativeGpuFrameQueue.h"
#include <AK/HashTable.h>
namespace AluminOS {
// GPU-owner bridge from upstream presentations to the native scene. The sink
// transfers an image only on true and keeps it through its last GPU read.
class NativeGpuRenderer {
public:
    using Frame = NativeGpuPresentation::Frame;
    struct Sink {
        Function<bool()> ready;
        Function<bool(u64)> live;
        Function<bool(Frame const&)> publish;
        Function<void()> wake;
    };
    NativeGpuRenderer(NonnullRefPtr<NativeSkiaBackend>, Sink);
    ~NativeGpuRenderer();
    ErrorOr<NonnullOwnPtr<NativePresentation>> create_presentation(u64 producer);
    bool pump();
    // Stop new admission immediately. Existing presenters must shut down before
    // finish(); outstanding scene leases retain their independent backend refs.
    void stop();
    bool finish();
private:
    NonnullRefPtr<NativeSkiaBackend> m_backend;
    Sink m_sink;
    NativeGpuFrameQueue m_queue;
    HashTable<u64> m_producers;
    bool m_stopping { false }, m_finished { false };
};
}
