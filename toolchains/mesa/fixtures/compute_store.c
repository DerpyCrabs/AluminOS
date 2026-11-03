/* SPDX-License-Identifier: MIT */
#include "compute_store.h"
#include "nak.h"
#include "nv_device_info.h"
#include "nir_builder.h"
#include "util/ralloc.h"

static struct nak_shader_bin *
compile(const struct nv_device_info *device, uint64_t address, uint32_t value, bool store)
{
   if (!device || (store && (!address || (address & 3))))
      return NULL;
   struct nak_compiler *compiler = nak_compiler_create(device);
   if (!compiler)
      return NULL;
   glsl_type_singleton_init_or_ref();
   nir_builder b = nir_builder_init_simple_shader(MESA_SHADER_COMPUTE,
                        nak_nir_options(compiler), "AluminOS compute store");
   b.shader->info.workgroup_size[0] = 1;
   b.shader->info.workgroup_size[1] = 1;
   b.shader->info.workgroup_size[2] = 1;
   if (store) nir_store_global(&b, nir_imm_int(&b, value), nir_imm_int64(&b, address),
                    .align_mul = 4, .access = ACCESS_NON_READABLE);
   nak_preprocess_nir(b.shader, compiler);
   struct nak_shader_bin *bin = nak_compile_shader(b.shader, false, compiler, 0, NULL, false);
   ralloc_free(b.shader);
   glsl_type_singleton_decref();
   nak_compiler_destroy(compiler);
   return bin;
}

struct nak_shader_bin *
aluminos_mesa_compile_store(const struct nv_device_info *device, uint64_t address, uint32_t value)
{
   return compile(device, address, value, true);
}

struct nak_shader_bin *
aluminos_mesa_compile_noop(const struct nv_device_info *device)
{
   return compile(device, 0, 0, false);
}

bool
aluminos_mesa_store_qmd(const struct nv_device_info *device,
                       const struct nak_shader_bin *binary, uint64_t program,
                       void *output, size_t size)
{
   if (!device || !binary || !output || ((uintptr_t)output & 3) || size != 256 ||
       device->sm != 86 || device->cls_compute != 0xc7c0 ||
       !program || (program & 127) || program >= (UINT64_C(1) << 49) ||
       !binary->code_size || (binary->code_size & 15) ||
       binary->code_size > (UINT64_C(1) << 49) - program ||
       binary->info.stage != MESA_SHADER_COMPUTE || binary->info.sm != device->sm ||
       !binary->info.num_gprs || !binary->info.max_warps_per_sm ||
       binary->info.max_warps_per_sm > device->max_warps_per_mp ||
       binary->info.slm_size || binary->info.crs_size || binary->info.cs.smem_size ||
       binary->info.cs.local_size[0] != 1 || binary->info.cs.local_size[1] != 1 ||
       binary->info.cs.local_size[2] != 1 || !device->sm_smem_size_count ||
       device->sm_smem_size_count > sizeof(device->sm_smem_sizes_kB) / sizeof(uint16_t))
      return false;
   for (unsigned i = 0; i < device->sm_smem_size_count; i++) {
      unsigned capacity = device->sm_smem_sizes_kB[i];
      if ((capacity & 3) || capacity > 100 ||
          (i && capacity <= device->sm_smem_sizes_kB[i - 1]))
         return false;
   }
   if (!device->sm_smem_sizes_kB[device->sm_smem_size_count - 1])
      return false;
   struct nak_qmd_info qmd = { .addr = program, .global_size = { 1, 1, 1 } };
   nak_fill_qmd(device, &binary->info, &qmd, output, size);
   return true;
}
