/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_NATIVE_TRIANGLE_PIXELS_H
#define ALUMINOS_NATIVE_TRIANGLE_PIXELS_H
#include <stdbool.h>
#include <stdint.h>
struct native_triangle_mismatch { uint32_t x, y, channel, expected, observed; };
/* Independent integer edge equations for the SPIR-V triangle at +/-0.75.
 * Check every component, including the clear region and alpha. */
static inline bool
native_triangle_pixels(const volatile uint8_t *pixels, uint32_t width,
                       uint32_t height, uint32_t pitch, unsigned generation,
                       struct native_triangle_mismatch *mismatch)
{
   *mismatch = (struct native_triangle_mismatch){0};
   if (!pixels || !width || !height || width > 4096 || height > 4096 ||
       pitch < width * 4 || generation > 1) return false;
   for (uint32_t y = 0; y < height; y++) for (uint32_t x = 0; x < width; x++) {
      int64_t px = 8 * x + 4, py = 8 * y + 4;
      int64_t ax = width, bx = 7 * width, cx = 4 * width, ay = height, cy = 7 * height;
      bool inside = py >= ay && (cx - bx) * (py - ay) - (cy - ay) * (px - bx) > 0 &&
                    (ax - cx) * (py - cy) - (ay - cy) * (px - cx) >= 0;
      const uint8_t expected[4] = {inside && generation == 0 ? 255 : 0,
                                 inside && generation == 1 ? 255 : 0, 0, 255};
      const volatile uint8_t *pixel = pixels + (uint64_t)y * pitch + x * 4;
      for (unsigned c = 0; c < 4; c++) if (pixel[c] != expected[c]) {
         *mismatch = (struct native_triangle_mismatch){x, y, c, expected[c], pixel[c]};
         return false;
      }
   }
   return true;
}
#endif
