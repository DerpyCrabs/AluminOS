/* SPDX-License-Identifier: MIT */
#pragma once
#include "FrameCapture.h"
#include <LibWeb/Painting/DisplayList.h>
#include <LibWeb/Painting/DisplayListCommand.h>

// Rendering workers enqueue immutable work; all device access runs on the
// compositor task. Rejection leaves the caller's cached display list usable.
bool native_gpu_submit(NativeFrameCapture, u64 revision,
    NonnullRefPtr<Web::Painting::DisplayList>, Web::Painting::ScrollStateSnapshotByDisplayList);
extern "C" void aluminos_gpu_renderer_start();
extern "C" bool aluminos_gpu_renderer_pump();
extern "C" void aluminos_gpu_renderer_shutdown();
