// SPDX-License-Identifier: MIT
#pragma once
#include <AluminOSNativeRuntime/NativeComponent.h>
#include <LibIPC/TransportHandle.h>
namespace AluminOS {
NativeComponent::InitResult create_image_decoder_service(IPC::TransportHandle);
}
