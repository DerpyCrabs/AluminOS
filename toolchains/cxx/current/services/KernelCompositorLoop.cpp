// SPDX-License-Identifier: MIT
#include "../runtime/CompositorEventLoop.h"
#include <aluminos/compositor-loop-v1.h>
namespace AluminOS {
CompositorLoopDriver kernel_compositor_loop_driver()
{
    return { aluminos_compositor_v1_assert_owner, aluminos_gpu_v1_notify,
        aluminos_compositor_v1_set_deadline };
}
}
