/* SPDX-License-Identifier: BSD-2-Clause */
#pragma once

#include <stddef.h>
#include <stdint.h>
#include <string.h>

namespace Gfx::Details {

// A validated, non-owning view of one YUVData/SkPixmap plane. The caller keeps
// its YUVData alive until the raster copy is complete.
struct CPUYUVPlane {
    uint8_t const* data;
    size_t row_bytes;
    int width;
    int height;
    bool unorm16;
};

inline float cpu_yuv_sample(CPUYUVPlane const& plane, int x, int y)
{
    auto const* address = plane.data + static_cast<size_t>(y) * plane.row_bytes;
    if (!plane.unorm16)
        return address[x] / 255.0f;
    uint16_t value;
    memcpy(&value, address + static_cast<size_t>(x) * sizeof(value), sizeof(value));
    // The unchanged decoder already expands 10/12-bit samples to unorm16.
    return value / 65535.0f;
}

inline float cpu_yuv_plane_sample(CPUYUVPlane const& plane, int x, int y, bool subsampled_x, bool subsampled_y)
{
    // Match Skia's centered chroma siting and clamped bilinear reconstruction
    // (GrYUVtoRGBEffect). Use the subsampling factor, not plane/image dimension
    // ratios: the last chroma cell also covers odd-sized images.
    float px = subsampled_x ? x * 0.5f - 0.25f : static_cast<float>(x);
    float py = subsampled_y ? y * 0.5f - 0.25f : static_cast<float>(y);
    px = px < 0 ? 0 : (px > plane.width - 1 ? plane.width - 1 : px);
    py = py < 0 ? 0 : (py > plane.height - 1 ? plane.height - 1 : py);
    auto x0 = static_cast<int>(px);
    auto y0 = static_cast<int>(py);
    auto x1 = x0 + 1 < plane.width ? x0 + 1 : x0;
    auto y1 = y0 + 1 < plane.height ? y0 + 1 : y0;
    auto fx = px - x0;
    auto fy = py - y0;
    auto top = cpu_yuv_sample(plane, x0, y0) * (1 - fx) + cpu_yuv_sample(plane, x1, y0) * fx;
    auto bottom = cpu_yuv_sample(plane, x0, y1) * (1 - fx) + cpu_yuv_sample(plane, x1, y1) * fx;
    return top * (1 - fy) + bottom * fy;
}

inline uint8_t cpu_yuv_quantize(float value)
{
    value = value < 0 ? 0 : (value > 1 ? 1 : value);
    return static_cast<uint8_t>(value * 255.0f + 0.5f);
}

inline void cpu_yuv_rgb(CPUYUVPlane const (&planes)[3], float const (&matrix)[20], bool subsampled_x, bool subsampled_y, int x, int y, uint8_t (&rgb)[3])
{
    float yy = cpu_yuv_sample(planes[0], x, y);
    float uu = cpu_yuv_plane_sample(planes[1], x, y, subsampled_x, subsampled_y);
    float vv = cpu_yuv_plane_sample(planes[2], x, y, subsampled_x, subsampled_y);
    for (int channel = 0; channel < 3; ++channel) {
        auto const* row = matrix + channel * 5;
        rgb[channel] = cpu_yuv_quantize(row[0] * yy + row[1] * uu + row[2] * vv + row[3] + row[4]);
    }
}

}
