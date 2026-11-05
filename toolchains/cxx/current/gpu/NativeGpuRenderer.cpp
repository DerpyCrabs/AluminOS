// SPDX-License-Identifier: MIT
#include "NativeGpuRenderer.h"
namespace AluminOS {
NativeGpuRenderer::NativeGpuRenderer(NonnullRefPtr<NativeSkiaBackend> backend, Sink sink)
    : m_backend(move(backend)), m_sink(move(sink))
{
    m_backend->assert_owner();
    VERIFY(m_sink.ready && m_sink.live && m_sink.publish && m_sink.wake);
}
NativeGpuRenderer::~NativeGpuRenderer()
{
    m_backend->assert_owner();
    VERIFY(m_finished && m_producers.is_empty());
}
ErrorOr<NonnullOwnPtr<NativePresentation>> NativeGpuRenderer::create_presentation(u64 producer)
{
    m_backend->assert_owner();
    if (m_stopping) return Error::from_errno(EPIPE);
    if (!producer || m_producers.contains(producer)) return Error::from_errno(EINVAL);
    m_producers.set(producer);
    return make<NativeGpuPresentation>(m_backend,
        [this, producer](Frame const& frame) {
            if (m_stopping || !frame.capture || !m_sink.live(frame.capture->view)) return false;
            if (!m_queue.admit(producer, frame)) return false;
            m_sink.wake();
            return true;
        },
        [this, producer](auto context) { m_queue.unbind(producer, context); },
        [this, producer] {
            m_queue.remove_producer(producer);
            VERIFY(m_producers.remove(producer));
            m_sink.wake();
        });
}
bool NativeGpuRenderer::pump()
{
    m_backend->assert_owner();
    if (m_stopping) return false;
    // Do not let a closed view keep scarce backing buffers while output is busy.
    Optional<Frame> retired;
    auto progress = m_queue.dispatch([&](Frame const& frame) {
        if (!m_sink.live(frame.capture->view)) { retired = frame; return true; }
        return m_sink.ready() && m_sink.publish(frame);
    });
    // Release outside dispatch: availability callbacks may reenter lifecycle.
    if (retired.has_value()) retired->image.release(retired->image.owner);
    return progress;
}
void NativeGpuRenderer::stop()
{
    m_backend->assert_owner();
    if (exchange(m_stopping, true)) return;
    m_queue.shutdown();
}
bool NativeGpuRenderer::finish()
{
    stop();
    if (!m_producers.is_empty()) return false;
    m_finished = true;
    return true;
}
}
