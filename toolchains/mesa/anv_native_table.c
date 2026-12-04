/* SPDX-License-Identifier: MIT */
#include "anv_native_table.h"
#include <stdlib.h>
#include <string.h>
#define CHUNK_ENTRIES 1024u

static bool reserve(struct anv_native_table *table, uint32_t entries)
{
   uint32_t needed = entries / CHUNK_ENTRIES + (entries % CHUNK_ENTRIES != 0);
   if (needed <= table->chunk_count) return true;
   if (needed > table->max_chunks) return false;
   uint32_t at = table->chunk_count;
   for (; at < needed; at++) {
      void *chunk = calloc(CHUNK_ENTRIES, table->element_size);
      if (!chunk) {
         while (at > table->chunk_count) {
            --at;
            free(table->chunks[at]);
            __atomic_store_n(&table->chunks[at], NULL, __ATOMIC_RELAXED);
         }
         return false;
      }
      __atomic_store_n(&table->chunks[at], chunk, __ATOMIC_RELEASE);
   }
   table->chunk_count = needed;
   return true;
}
bool anv_native_table_init(struct anv_native_table *table, size_t element_size,
                           uint32_t limit, uint32_t initial)
{
   if (!table || !element_size || element_size > SIZE_MAX / CHUNK_ENTRIES ||
       !limit || initial > limit)
      return false;
   uint32_t max_chunks = limit / CHUNK_ENTRIES + (limit % CHUNK_ENTRIES != 0);
   void **chunks = calloc(max_chunks, sizeof(*chunks));
   if (!chunks) return false;
   *table = (struct anv_native_table){
      .chunks = chunks, .element_size = element_size,
      .max_chunks = max_chunks, .limit = limit,
   };
   if (pthread_mutex_init(&table->mutex, NULL)) {
      free(chunks);
      memset(table, 0, sizeof(*table));
      return false;
   }
   if (!reserve(table, initial)) {
      pthread_mutex_destroy(&table->mutex);
      free(chunks);
      memset(table, 0, sizeof(*table));
      return false;
   }
   return true;
}
void anv_native_table_finish(struct anv_native_table *table)
{
   for (uint32_t i = 0; i < table->chunk_count; i++) free(table->chunks[i]);
   free(table->chunks);
   pthread_mutex_destroy(&table->mutex);
   memset(table, 0, sizeof(*table));
}
bool anv_native_table_add(struct anv_native_table *table, uint32_t count, uint32_t *index)
{
   if (!table || !index || !count || pthread_mutex_lock(&table->mutex)) return false;
   uint32_t current = __atomic_load_n(&table->count, __ATOMIC_RELAXED);
   bool ok = count <= table->limit - current && reserve(table, current + count);
   if (ok) {
      *index = current;
      __atomic_store_n(&table->count, current + count, __ATOMIC_RELEASE);
   }
   pthread_mutex_unlock(&table->mutex);
   return ok;
}
void *anv_native_table_get(struct anv_native_table *table, uint32_t index)
{
   if (!table) return NULL;
   uint32_t count = __atomic_load_n(&table->count, __ATOMIC_ACQUIRE);
   if (index >= count) return NULL;
   void *chunk = __atomic_load_n(&table->chunks[index / CHUNK_ENTRIES], __ATOMIC_ACQUIRE);
   if (!chunk) return NULL;
   return (char *)chunk + (index % CHUNK_ENTRIES) * table->element_size;
}
