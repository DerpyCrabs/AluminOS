/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_ANV_NATIVE_TABLE_H
#define ALUMINOS_ANV_NATIVE_TABLE_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <pthread.h>
/* CPU-only ANV state metadata. Chunks never move; returned entries remain
 * valid until finish after all clients have joined. Growth publishes only
 * fully allocated ranges. It needs no aliased file mappings or GPU memory. */
struct anv_native_table {
   pthread_mutex_t mutex;
   void **chunks;
   size_t element_size;
   uint32_t max_chunks, chunk_count, count, limit;
};
bool anv_native_table_init(struct anv_native_table *, size_t, uint32_t, uint32_t);
void anv_native_table_finish(struct anv_native_table *);
bool anv_native_table_add(struct anv_native_table *, uint32_t, uint32_t *);
void *anv_native_table_get(struct anv_native_table *, uint32_t);
#endif
