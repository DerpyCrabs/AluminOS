// SPDX-License-Identifier: MIT
#pragma once
#include <Compositor/NativePresentation.h>
#include <LibCore/EventLoop.h>
namespace AluminOS {
// Bootstrap publishes the owner before the frontend launches compositor helpers.
// Calls returning GPU resources execute only on that GPU owner.
RefPtr<Core::WeakEventLoopReference> kernel_gpu_renderer_owner();
RefPtr<Gfx::SkiaBackendContext> kernel_gpu_renderer_backend();
NonnullOwnPtr<NativePresentation> kernel_gpu_renderer_presentation(u64 producer);
}
