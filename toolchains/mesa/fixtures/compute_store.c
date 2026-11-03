/* SPDX-License-Identifier: MIT */
#include "compute_store.h"
#include "nak.h"
#include "nir_builder.h"
#include "util/ralloc.h"

struct nak_shader_bin *
aluminos_mesa_compile_store(const struct nv_device_info *device,
                           uint64_t address, uint32_t value)
{
   if (!device || !address || (address & 3))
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
   nir_store_global(&b, nir_imm_int(&b, value), nir_imm_int64(&b, address),
                    .align_mul = 4, .access = ACCESS_NON_READABLE);
   nak_preprocess_nir(b.shader, compiler);
   struct nak_shader_bin *bin = nak_compile_shader(b.shader, false, compiler, 0, NULL, false);
   ralloc_free(b.shader);
   glsl_type_singleton_decref();
   nak_compiler_destroy(compiler);
   return bin;
}
