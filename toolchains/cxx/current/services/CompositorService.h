// SPDX-License-Identifier: MIT
#pragma once
#include <AluminOSNativeRuntime/NativeComponent.h>
#include <Compositor/SkiaBackendContext.h>
#include <Compositor/NativePresentation.h>
#include <LibIPC/TransportHandle.h>

namespace AluminOS {
// Construct the GPU backend on the same owner as this service. The embedding
// keeps its borrowed device alive until the component has joined.
NativeComponent::InitResult create_compositor_service(IPC::TransportHandle, RefPtr<Gfx::SkiaBackendContext>, NativePresentationFactory = {});
}
