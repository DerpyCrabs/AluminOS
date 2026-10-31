/* SPDX-License-Identifier: BSD-2-Clause */
#include "CPUPresentation.h"
#include <include/core/SkImageInfo.h>
#include <include/effects/SkColorMatrix.h>
#include <assert.h>
#include <stdio.h>

using namespace Gfx::Details;

static void near(int actual, int expected, int tolerance = 1)
{
    assert(actual >= expected - tolerance && actual <= expected + tolerance);
}

static void color(SkYUVColorSpace space, uint8_t y, uint8_t u, uint8_t v, int r, int g, int b)
{
    CPUYUVPlane planes[3] { { &y, 1, 1, 1, false }, { &u, 1, 1, 1, false }, { &v, 1, 1, 1, false } };
    float matrix[20];
    SkColorMatrix::YUVtoRGB(space).getRowMajor(matrix);
    uint8_t rgb[3];
    cpu_yuv_rgb(planes, matrix, true, true, 0, 0, rgb);
    near(rgb[0], r); near(rgb[1], g); near(rgb[2], b);
}

int main()
{
    // Independent digital BT.601/709 black, white and primary code values.
    color(kRec601_Limited_SkYUVColorSpace, 16, 128, 128, 0, 0, 0);
    color(kRec601_Limited_SkYUVColorSpace, 235, 128, 128, 255, 255, 255);
    color(kRec601_Limited_SkYUVColorSpace, 81, 90, 240, 254, 0, 0);
    color(kRec601_Limited_SkYUVColorSpace, 145, 54, 34, 0, 255, 1);
    color(kRec601_Limited_SkYUVColorSpace, 41, 240, 110, 0, 0, 255);
    color(kRec709_Limited_SkYUVColorSpace, 63, 102, 240, 255, 1, 0);
    color(kJPEG_Full_SkYUVColorSpace, 0, 128, 128, 1, 0, 1);
    color(kJPEG_Full_SkYUVColorSpace, 255, 128, 128, 255, 254, 255);

    // Padded rows and odd image extents: centered 4:2:2/4:2:0 interpolation,
    // including edge replication and a one-pixel plane. Padding is poison.
    uint8_t bytes[] { 0, 255, 0, 99, 99, 255, 0, 255, 99, 99 };
    CPUYUVPlane plane { bytes, 5, 3, 2, false };
    int expected[] { 0, 64, 191, 191, 64 };
    for (int x = 0; x < 5; ++x)
        near(cpu_yuv_quantize(cpu_yuv_plane_sample(plane, x, 0, true, false)), expected[x], 0);
    near(cpu_yuv_quantize(cpu_yuv_plane_sample(plane, 0, 1, true, true)), 64, 0);
    near(cpu_yuv_quantize(cpu_yuv_plane_sample(plane, 0, 2, true, true)), 191, 0);
    uint8_t one = 173;
    CPUYUVPlane singleton { &one, 1, 1, 1, false };
    near(cpu_yuv_quantize(cpu_yuv_plane_sample(singleton, 0, 0, true, true)), 173, 0);

    // Normalized high-bit-depth samples use the full 16-bit representation;
    // an unaligned padded view must neither truncate nor read padding.
    uint8_t wide[] { 77, 0, 0, 255, 255, 77, 77 };
    CPUYUVPlane high { wide + 1, 6, 2, 1, true };
    near(cpu_yuv_quantize(cpu_yuv_sample(high, 0, 0)), 0, 0);
    near(cpu_yuv_quantize(cpu_yuv_sample(high, 1, 0)), 255, 0);
    near(cpu_yuv_quantize(cpu_yuv_plane_sample(high, 1, 0, true, false)), 64, 0);
    assert(cpu_yuv_quantize(-1) == 0 && cpu_yuv_quantize(2) == 255);
    puts("CPU presentation matrix/range/subsampling/stride/unorm controls PASS");
}
