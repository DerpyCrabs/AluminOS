/* SPDX-License-Identifier: MIT */
#include "nvkmd/nvkmd.h"
struct nvk_mem_arena { unsigned map_dirty; };
static inline void
nvk_mem_arena_set_map_dirty(struct nvk_mem_arena *arena)
{
   return p_atomic_set(&arena->map_dirty, 1);
}
