// SPDX-License-Identifier: MIT
#pragma once
#include <AluminOSNativeRuntime/NativeComponent.h>
#include <LibIPC/TransportHandle.h>

namespace AluminOS {
// Runs on the Web owner, including when hosted by the root browser loop.
// Owns the upstream WebContent connection, plugins and main-thread VM.
NativeComponent::InitResult create_web_content_service(IPC::TransportHandle);
}
