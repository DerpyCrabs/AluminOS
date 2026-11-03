/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_MESA_COMPUTE_STORE_H
#define ALUMINOS_MESA_COMPUTE_STORE_H
#include <stdint.h>
struct nv_device_info;
struct nak_shader_bin;
/* One invocation writes a caller-selected value to a caller-owned GPU address.
 * The caller destroys the returned binary with nak_shader_bin_destroy(). */
struct nak_shader_bin *aluminos_mesa_compile_store(const struct nv_device_info *device,
                                                 uint64_t address, uint32_t value);
#endif
