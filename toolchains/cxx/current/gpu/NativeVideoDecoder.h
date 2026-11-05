// SPDX-License-Identifier: MIT
#pragma once
#include "skia_native_context.h"
#include <LibMediaCodecs/VideoDecoderRegistry.h>
namespace AluminOS {
// Publish/unpublish on the GPU owner. The device and event loop outlive all
// decoders and compositor-held surfaces. Registrations themselves are immutable.
void install_native_video_device(aluminos_skia_context const&);
void remove_native_video_device();
ReadonlySpan<Media::VideoDecoderRegistration> native_video_decoders();
}
