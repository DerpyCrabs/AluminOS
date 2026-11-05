// SPDX-License-Identifier: MIT
#pragma once
#include "CompositorService.h"
#include <LibWebView/Process.h>

namespace Gfx { class SystemFontProvider; }
namespace AluminOS {
class NativeHttpBackend;
// Install on the UI owner before launching helpers. Fonts and the borrowed GPU
// device outlive all children. Backend creation executes on the GPU owner, never
// on the UI or WebContent worker. Unsupported service kinds fail explicitly.
// The optional HTTP backend also lives on gpu_owner and outlives every child.
WebView::Process::NativeFactory browser_service_factory(
    Gfx::SystemFontProvider&, NonnullRefPtr<Core::WeakEventLoopReference> gpu_owner,
    Function<ErrorOr<RefPtr<Gfx::SkiaBackendContext>>()> create_backend,
    NativePresentationFactory = {}, NativeHttpBackend* = nullptr);
}
