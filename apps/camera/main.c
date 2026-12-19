// SPDX-License-Identifier: MIT
#include "camera.h"
#include <stdio.h>

int camera_main(void)
{
    uint64_t id = aluminos_camera_v1_next(0);
    if (id && camera_preview(id)) return 0;
    puts(id ? "Camera preview unavailable" : "No camera detected");
    return 1;
}
