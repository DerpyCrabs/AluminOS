// SPDX-License-Identifier: MIT
#pragma once
#include "NativeHttpBackend.h"
#include <AluminOSNativeRuntime/NativeComponent.h>
#include <LibIPC/TransportHandle.h>

namespace AluminOS {
// Anonymous network data plane. Credentialed requests and handoff leases are
// rejected until the UI control service supplies cookie/HSTS and transfer policy.
// The backend outlives the service; all calls run on its native network owner.
NativeComponent::InitResult create_request_service(IPC::TransportHandle, NativeHttpBackend&, int client_id);
}
