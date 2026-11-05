// SPDX-License-Identifier: MIT
#include "KernelHttpBackend.h"

namespace AluminOS {
KernelHttpBackend create_kernel_http_backend()
{
    return KernelHttpBackend({ aluminos_browser_v1_assert_owner_thread,
        aluminos_browser_v2_request_start_streamed, aluminos_browser_v2_response_pause,
        aluminos_browser_v1_request_cancel });
}
}
extern "C" void aluminos_browser_v1_response_headers(uint64_t id, uint32_t status, AluminosBrowserHeader const* headers, size_t count)
{
    aluminos_browser_v1_assert_owner_thread();
    AluminOS::KernelHttpBackend::headers(id, status, headers, count);
}
extern "C" void aluminos_browser_v1_response_chunk(uint64_t id, AluminosBrowserBytes bytes)
{
    aluminos_browser_v1_assert_owner_thread();
    AluminOS::KernelHttpBackend::body(id, bytes);
}
extern "C" void aluminos_browser_v1_response_finish(uint64_t id, uint32_t error)
{
    aluminos_browser_v1_assert_owner_thread();
    AluminOS::KernelHttpBackend::finish(id, error);
}
