/* SPDX-License-Identifier: MIT */
#include <assert.h>
#include <string.h>
#include "dev/intel_device_info.h"
#include "dev/intel_hwconfig_types.h"
#include "intel_native_device.h"

int main(void)
{
   /* Deterministic synthetic hardware metadata: no simulated GPU execution. */
   uint32_t config[] = {
      INTEL_HWCONFIG_MAX_SLICES_SUPPORTED, 1, 2,
      INTEL_HWCONFIG_MAX_DUAL_SUBSLICES_SUPPORTED, 1, 8,
      INTEL_HWCONFIG_MAX_NUM_EU_PER_DSS, 1, 16,
      INTEL_HWCONFIG_NUM_THREADS_PER_EU, 1, 8,
      INTEL_HWCONFIG_TOTAL_VS_THREADS, 1, 546,
      INTEL_HWCONFIG_TOTAL_GS_THREADS, 1, 336,
      INTEL_HWCONFIG_TOTAL_HS_THREADS, 1, 336,
      INTEL_HWCONFIG_TOTAL_DS_THREADS, 1, 546,
      INTEL_HWCONFIG_TOTAL_PS_THREADS, 1, 128,
      INTEL_HWCONFIG_URB_SIZE_PER_SLICE_IN_KB, 1, 768,
   };
   struct aluminos_intel_device_snapshot snapshot = {
      .pci_id = 0x7d51, .pci_revision = 3,
      .gmd = (12u << 22) | (74u << 14) | 4,
      .geometry_dss = 0x33, .compute_dss = 0xff, .eu_mask = 0xffff,
      .timestamp_frequency = 19200000,
      .memory_size = 1ull << 30, .memory_available = 1ull << 29,
      .hwconfig = config, .hwconfig_bytes = sizeof(config),
   };
   struct intel_device_info info;
   assert(aluminos_intel_device_info(&snapshot, &info));
   assert(info.kmd_type == INTEL_KMD_TYPE_ALUMINOS && !info.no_hw);
   assert(info.verx10 == 125 && info.gfx_ip_ver == GFX_IP_VER(12, 74));
   assert(info.num_slices == 2 && info.subslice_total == 8);
   assert(intel_device_info_eu_total(&info) == 128);
   assert(info.subslice_masks[0] == 15 && info.subslice_masks[1] == 15);
   assert(info.ppipe_subslices[0] == 2 && info.ppipe_subslices[1] == 0);
   assert(info.ppipe_subslices[2] == 2 && info.ppipe_subslices[3] == 0);
   assert(info.max_cs_threads == 128 && info.urb.min_entries[MESA_SHADER_GEOMETRY] == 16);
   assert(info.timestamp_frequency == snapshot.timestamp_frequency);
   assert(info.has_context_isolation);
   assert(info.mem.sram.mappable.free == snapshot.memory_available);
   snapshot.geometry_dss = 0x80; snapshot.compute_dss = 0x81;
   snapshot.eu_mask = 0x000f;
   assert(aluminos_intel_device_info(&snapshot, &info));
   assert(info.subslice_total == 2 && info.slice_masks == 3);
   assert(intel_device_info_eu_total(&info) == 8);
   assert(info.subslice_masks[0] == 1 && info.subslice_masks[1] == 8);
   assert(info.eu_masks[0] == 15 && info.eu_masks[14] == 15 && info.eu_masks[2] == 0);
   struct intel_device_info unchanged = info;
   for (unsigned bytes = 0; bytes < sizeof(config); bytes++) {
      snapshot.hwconfig_bytes = bytes;
      assert(!aluminos_intel_device_info(&snapshot, &info));
      assert(memcmp(&info, &unchanged, sizeof(info)) == 0);
   }
   snapshot.hwconfig_bytes = sizeof(config);
   const uint32_t saved = config[1];
   for (unsigned count = 0; count < 3; count++) {
      config[1] = (uint32_t[]){0, 2, UINT32_MAX}[count];
      assert(!aluminos_intel_device_info(&snapshot, &info));
      assert(memcmp(&info, &unchanged, sizeof(info)) == 0);
   }
   config[1] = saved;
   config[3] = config[0];
   assert(!aluminos_intel_device_info(&snapshot, &info));
   config[3] = INTEL_HWCONFIG_MAX_DUAL_SUBSLICES_SUPPORTED;
   snapshot.pci_id = 0xffff;
   assert(!aluminos_intel_device_info(&snapshot, &info));
   snapshot.pci_id = 0x7d51; snapshot.geometry_dss = 0x100;
   assert(!aluminos_intel_device_info(&snapshot, &info));
   snapshot.geometry_dss = 0x80; snapshot.timestamp_frequency = 0;
   assert(!aluminos_intel_device_info(&snapshot, &info));
   assert(memcmp(&info, &unchanged, sizeof(info)) == 0);
   return 0;
}
