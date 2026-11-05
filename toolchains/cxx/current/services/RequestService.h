// SPDX-License-Identifier: MIT
#pragma once
#include "NativeHttpBackend.h"
#include <AluminOSNativeRuntime/NativeComponent.h>
#include <LibIPC/TransportHandle.h>

namespace AluminOS {
// Standalone anonymous data plane, useful for independently owned clients.
// The backend outlives the service; all calls run on its native network owner.
NativeComponent::InitResult create_request_service(IPC::TransportHandle, NativeHttpBackend&, int client_id);
// Browser control plane. Creates owned client connections and uses the upstream
// UI cookie/HSTS callbacks. The backend and control service share a network owner.
NativeComponent::InitResult create_request_control_service(IPC::TransportHandle, NativeHttpBackend&);
ErrorOr<void> validate_request_server_options(ReadonlySpan<ByteString>);
}
