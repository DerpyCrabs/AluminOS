/* SPDX-License-Identifier: MIT */
#pragma once
#include "NativeSkiaBackend.h"
#include <LibGfx/Bitmap.h>
#include <AK/Array.h>

// GPU-task-owned two-frame backing store. Publication retains PaintingSurface
// through GPU retirement, so the pool's sole reference proves exclusive reuse.
// No device work or foreign destructor may execute under the browser State lock.
class NativeGpuSurfacePool {
public:
    explicit NativeGpuSurfacePool(NonnullRefPtr<NativeSkiaBackend> backend)
        : m_backend(move(backend)) { }
    RefPtr<Gfx::PaintingSurface> acquire(Gfx::IntSize size)
    {
        if (size.width() <= 0 || size.height() <= 0)
            return nullptr;
        if (size != m_size) {
            clear();
            m_size = size;
        }
        for (auto& surface : m_surfaces) {
            if (surface && surface->has_single_owner())
                return surface;
        }
        for (auto& surface : m_surfaces) {
            if (!surface) {
                surface = Gfx::PaintingSurface::create_with_size(size,
                    Gfx::BitmapFormat::RGBA8888, Gfx::AlphaType::Premultiplied, m_backend);
                return surface;
            }
        }
        // Backpressure is a nonblocking observation; the caller retains its
        // latest display list and retries after compositor resource retirement.
        return nullptr;
    }
    void clear()
    {
        for (auto& surface : m_surfaces)
            surface.clear();
        m_size = {};
    }
private:
    NonnullRefPtr<NativeSkiaBackend> m_backend;
    Gfx::IntSize m_size;
    Array<RefPtr<Gfx::PaintingSurface>, 2> m_surfaces;
};
