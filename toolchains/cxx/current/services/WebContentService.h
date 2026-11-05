// SPDX-License-Identifier: MIT
#pragma once
#include <AluminOSNativeRuntime/NativeComponent.h>
#include <LibIPC/TransportHandle.h>

namespace Gfx { class SystemFontProvider; }
namespace AluminOS {
// Runs on the Web owner, including when hosted by the root browser loop.
// Owns the upstream WebContent connection, plugins and main-thread VM.
// The font provider outlives this service. Synchronous compositor IPC requires
// the compositor to run on a different event-loop owner.
NativeComponent::InitResult create_web_content_service(IPC::TransportHandle, Gfx::SystemFontProvider&, bool layout_test_mode = false);
}
