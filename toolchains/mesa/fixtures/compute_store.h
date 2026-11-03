/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_MESA_COMPUTE_STORE_H
#define ALUMINOS_MESA_COMPUTE_STORE_H
#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>
struct nv_device_info;
struct nak_shader_bin;
/* One invocation writes a caller-selected value to a caller-owned GPU address.
 * The caller destroys the returned binary with nak_shader_bin_destroy(). */
struct nak_shader_bin *aluminos_mesa_compile_store(const struct nv_device_info *device,
                                                 uint64_t address, uint32_t value);
/* Exit-only dispatch, to qualify shader launch independently of memory stores. */
struct nak_shader_bin *aluminos_mesa_compile_noop(const struct nv_device_info *device);
/* Prepare QMD 3.0 for this zero-scratch, one-invocation SM86 fixture.
 * Program storage is supplied/owned by the caller; no upload or dispatch occurs. */
bool aluminos_mesa_store_qmd(const struct nv_device_info *device,
                            const struct nak_shader_bin *binary, uint64_t program,
                            void *output, size_t size);
#endif
