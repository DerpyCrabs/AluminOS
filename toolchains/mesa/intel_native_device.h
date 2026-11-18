/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_INTEL_NATIVE_DEVICE_H
#define ALUMINOS_INTEL_NATIVE_DEVICE_H
#include <stdbool.h>
#include <stdint.h>
struct intel_device_info;
/* A snapshot supplied by the exclusive GPU owner, not host/DRM enumeration.
 * hwconfig is aligned, immutable CPU memory for this call. The output is
 * unchanged on rejection. No memory is mapped or command submitted here. */
struct aluminos_intel_device_snapshot {
   uint16_t pci_id;
   uint8_t pci_revision;
   uint32_t gmd, geometry_dss, compute_dss;
   uint16_t eu_mask;
   uint64_t timestamp_frequency, memory_size, memory_available;
   const uint32_t *hwconfig;
   uint32_t hwconfig_bytes;
   bool vcs_ready;
};
bool aluminos_intel_device_info(const struct aluminos_intel_device_snapshot *,
                                struct intel_device_info *);
#endif
