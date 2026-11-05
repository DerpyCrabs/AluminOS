// SPDX-License-Identifier: MIT
#pragma once
#include <AluminOSNativeRuntime/NativeComponent.h>
#include <AK/ByteString.h>
#include <AK/Span.h>
#include <LibIPC/TransportHandle.h>

namespace Gfx { class SystemFontProvider; }
namespace AluminOS {
struct WebContentLaunchOptions {
    bool test_mode { false };
    bool headless { false };
    bool expose_internals { false };
    bool expose_experimental { false };
    bool http_memory_cache { false };
    bool log_js_exceptions { false };
    bool collect_every_allocation { false };
    bool paint_scrollbars { true };
};
ErrorOr<WebContentLaunchOptions> parse_web_content_options(ReadonlySpan<ByteString>);
// Runs on the Web owner, including when hosted by the root browser loop.
// Owns the upstream WebContent connection, plugins and main-thread VM.
// The font provider outlives this service. Synchronous compositor IPC requires
// the compositor to run on a different event-loop owner.
NativeComponent::InitResult create_web_content_service(IPC::TransportHandle, Gfx::SystemFontProvider&, WebContentLaunchOptions = {});
}
