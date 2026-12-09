/* SPDX-License-Identifier: MIT
 * Included in the adapted intel_device_info.c to reuse Mesa's private
 * initialization/workaround calculations without its Linux device queries. */
#include "intel_native_device.h"
#include "intel_hwconfig_types.h"

static bool
native_hwconfig_valid(const struct aluminos_intel_device_snapshot *s,
                      bool is_ptl,
                      uint32_t capacity[3])
{
   if (!s->hwconfig || ((uintptr_t)s->hwconfig & 3) ||
       !s->hwconfig_bytes || s->hwconfig_bytes > 65536 ||
       s->hwconfig_bytes % 4)
      return false;
   const uint32_t required[] = {
      INTEL_HWCONFIG_NUM_THREADS_PER_EU, INTEL_HWCONFIG_TOTAL_VS_THREADS,
      INTEL_HWCONFIG_TOTAL_GS_THREADS, INTEL_HWCONFIG_TOTAL_HS_THREADS,
      INTEL_HWCONFIG_TOTAL_DS_THREADS, INTEL_HWCONFIG_TOTAL_PS_THREADS,
      INTEL_HWCONFIG_URB_SIZE_PER_SLICE_IN_KB,
   };
   uint32_t present = 0;
   const uint32_t words = s->hwconfig_bytes / 4;
   for (uint32_t at = 0; at < words;) {
      if (words - at < 2)
         return false;
      uint32_t key = s->hwconfig[at], count = s->hwconfig[at + 1];
      if (!key || !count || count > words - at - 2)
         return false;
      /* Reject duplicates before Mesa applies values in input order. */
      for (uint32_t prior = 0; prior < at; prior += 2 + s->hwconfig[prior + 1])
         if (s->hwconfig[prior] == key)
            return false;
      int cap_slot = -1;
      if (key == 1) cap_slot = 0;
      else if (key == 2 || key == 70) cap_slot = 1;
      else if (key == 3 || key == 71) cap_slot = 2;
      if (cap_slot >= 0) {
         if (count != 1 || !s->hwconfig[at + 2])
            return false;
         capacity[cap_slot] = s->hwconfig[at + 2];
      }
      for (unsigned i = 0; i < ARRAY_SIZE(required); i++) {
         if (key == required[i]) {
            if (count != 1 || !s->hwconfig[at + 2] || s->hwconfig[at + 2] > 65535)
               return false;
            present |= 1u << i;
         }
      }
      at += count + 2;
   }
   uint32_t expected_eus = is_ptl ? 8 : 16;
   return present == (1u << ARRAY_SIZE(required)) - 1 && capacity[0] && capacity[0] <= 8 && capacity[1] &&
          capacity[1] <= 32 && capacity[2] == expected_eus;
}

bool
aluminos_intel_device_info(const struct aluminos_intel_device_snapshot *s,
                           struct intel_device_info *output)
{
   if (!s || !output || !s->geometry_dss || !s->compute_dss ||
       !s->eu_mask || !s->timestamp_frequency || !s->memory_size ||
       s->memory_available > s->memory_size)
      return false;
   const uint32_t arch = s->gmd >> 22;
   const uint32_t rel = (s->gmd >> 14) & 255;
   const uint32_t step = s->gmd & 63;
   const bool is_arl = s->pci_id == 0x7d51 && s->pci_revision == 3 && arch == 12 && rel == 74 && step == 4;
   const bool is_ptl = s->pci_id == 0xb080 && s->pci_revision == 4 && arch == 30 && rel == 0;
   if (!is_arl && !is_ptl)
      return false;
   uint32_t capacity[3] = {0};
   if (!native_hwconfig_valid(s, is_ptl, capacity))
      return false;
   uint32_t enabled = s->geometry_dss | s->compute_dss;
   if ((capacity[1] < 32 && (enabled >> capacity[1])) ||
       __builtin_popcount(enabled) > capacity[1])
      return false;
   struct intel_device_info info;
   if (!intel_device_info_init_common(s->pci_id, false, &info))
      return false;
   info.kmd_type = INTEL_KMD_TYPE_ALUMINOS;
   info.pci_revision_id = s->pci_revision;
   info.revision = step;
   info.gfx_ip_ver = is_ptl ? GFX_IP_VER(30, 0) : GFX_IP_VER(12, 74);
   info.no_hw = false;
   if (!intel_hwconfig_process_table(&info, (void *)s->hwconfig,
                                     s->hwconfig_bytes))
      return false;
   uint8_t geometry[sizeof(info.subslice_masks)] = {0};
   if (is_ptl) {
      /* Xe3 (Panther Lake) preserves hwconfig max_slices / max_subslices_per_slice
       * (e.g. 2 slices x 6 XeCores = 12 XeCores, 8 SIMD16 EUs per XeCore). */
      const unsigned hw_slices = info.max_slices ? info.max_slices : capacity[0];
      const unsigned hw_dss_per_slice = info.max_subslices_per_slice
         ? info.max_subslices_per_slice
         : (capacity[1] + hw_slices - 1) / hw_slices;
      intel_device_info_topology_reset_masks(&info);
      info.max_slices = hw_slices;
      info.max_subslices_per_slice = hw_dss_per_slice;
      info.max_eus_per_subslice = __builtin_popcount(s->eu_mask);
      if (!info.max_slices || info.max_slices > ARRAY_SIZE(info.num_subslices) ||
          info.max_slices > sizeof(info.slice_masks) * 8 ||
          !info.max_subslices_per_slice || info.max_subslices_per_slice > 8 ||
          !info.max_eus_per_subslice || info.max_eus_per_subslice > 8)
         return false;
      info.subslice_slice_stride = 1;
      info.eu_subslice_stride = 1;
      info.eu_slice_stride = info.max_subslices_per_slice;
      for (unsigned dss = 0; dss < 32; dss++) {
         if (!(enabled & (1u << dss)))
            continue;
         unsigned slice = dss / info.max_subslices_per_slice;
         unsigned sub = dss % info.max_subslices_per_slice;
         if (slice >= info.max_slices || slice >= sizeof(info.subslice_masks))
            return false;
         unsigned eu_idx = slice * info.eu_slice_stride + sub * info.eu_subslice_stride;
         if (eu_idx >= sizeof(info.eu_masks))
            return false;
         info.slice_masks |= 1u << slice;
         info.subslice_masks[slice] |= 1u << sub;
         if (s->geometry_dss & (1u << dss))
            geometry[slice] |= 1u << sub;
         info.eu_masks[eu_idx] = s->eu_mask & 255;
      }
      intel_device_info_topology_update_counts(&info);
      intel_device_info_update_pixel_pipes(&info, geometry);
      info.l3_banks = info.max_slices * 4;
      /* Native KMD currently maps uncompressed PAT[0]/PAT[1]/PAT[3] pages. */
      info.has_flat_ccs = false;
      info.pat.cached_coherent = (struct intel_device_info_pat_entry){
         .index = 3, .mmap = INTEL_DEVICE_INFO_MMAP_MODE_WB,
      };
      info.pat.writeback_incoherent = (struct intel_device_info_pat_entry){
         .index = 0, .mmap = INTEL_DEVICE_INFO_MMAP_MODE_WB,
      };
      info.pat.writecombining = (struct intel_device_info_pat_entry){
         .index = 1, .mmap = INTEL_DEVICE_INFO_MMAP_MODE_WC,
      };
      info.pat.scanout = (struct intel_device_info_pat_entry){
         .index = 2, .mmap = INTEL_DEVICE_INFO_MMAP_MODE_WC,
      };
   } else {
      /* Xe-LPG's DSS numbering groups four DSS per slice. Keep holes: scratch
       * IDs depend on physical numbering, not a compact count of enabled DSS. */
      intel_device_info_topology_reset_masks(&info);
      info.max_slices = (32 - __builtin_clz(enabled) + 3) / 4;
      if (info.max_slices > ARRAY_SIZE(info.num_subslices) ||
          info.max_slices > sizeof(info.slice_masks) * 8)
         return false;
      info.max_subslices_per_slice = 4;
      info.max_eus_per_subslice = 16;
      info.subslice_slice_stride = 1;
      info.eu_subslice_stride = 2;
      info.eu_slice_stride = 8;
      for (unsigned dss = 0; dss < 32; dss++) {
         if (!(enabled & (1u << dss)))
            continue;
         unsigned slice = dss / 4, sub = dss % 4;
         if (slice >= sizeof(info.subslice_masks) || dss * 2 + 1 >= sizeof(info.eu_masks))
            return false;
         info.slice_masks |= 1u << slice;
         info.subslice_masks[slice] |= 1u << sub;
         if (s->geometry_dss & (1u << dss))
            geometry[slice] |= 1u << sub;
         info.eu_masks[dss * 2] = s->eu_mask & 255;
         info.eu_masks[dss * 2 + 1] = s->eu_mask >> 8;
      }
      intel_device_info_topology_update_counts(&info);
      intel_device_info_update_pixel_pipes(&info, geometry);
      intel_device_info_update_l3_banks(&info);
   }
   intel_device_info_update_after_hwconfig(&info);
   if (!info.num_thread_per_eu || info.num_thread_per_eu > (is_ptl ? 16 : 8) ||
       !info.max_vs_threads || !info.max_gs_threads || !info.max_tcs_threads ||
       !info.max_tes_threads || !info.max_threads_per_psd || !info.urb.size)
      return false;
   init_max_scratch_ids(&info);
   info.gtt_size = 1ull << 48;
   info.has_context_isolation = true;
   info.timestamp_frequency = s->timestamp_frequency;
   info.mem.sram.mappable.size = s->memory_size;
   info.mem.sram.mappable.free = s->memory_available;
   for (unsigned engine = 0; engine < ARRAY_SIZE(info.engine_class_prefetch); engine++)
      info.engine_class_prefetch[engine] = intel_device_info_calc_engine_prefetch(&info, engine);
   intel_device_info_init_was(&info);
   intel_device_info_apply_workarounds(&info);
   *output = info;
   return true;
}
