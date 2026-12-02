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
// The optional HTTP backend lives on http_owner (gpu_owner when omitted) and
// outlives every child. An optional WebContent owner lets an embedding host
// its synchronous DOM/OS bindings on the OS owner. It must differ from GPU and
// HTTP owners: WebContent makes synchronous IPC calls to those services.
// The embedding keeps all selected loops alive until children join.
WebView::Process::NativeFactory browser_service_factory(
    Gfx::SystemFontProvider&, NonnullRefPtr<Core::WeakEventLoopReference> gpu_owner,
    Function<ErrorOr<RefPtr<Gfx::SkiaBackendContext>>()> create_backend,
    NativePresentationFactory = {}, NativeHttpBackend* = nullptr,
    RefPtr<Core::WeakEventLoopReference> http_owner = {},
    RefPtr<Core::WeakEventLoopReference> web_owner = {},
    Function<void()> web_retired = {});
}
