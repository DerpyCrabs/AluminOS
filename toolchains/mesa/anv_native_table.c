/* SPDX-License-Identifier: MIT */
#include "anv_native_table.h"
#include <stdlib.h>
#include <string.h>
#define CHUNK_ENTRIES 1024u

static bool reserve(struct anv_native_table *table, uint32_t entries)
{
   uint32_t needed = entries / CHUNK_ENTRIES + (entries % CHUNK_ENTRIES != 0);
   if (needed <= table->chunk_count) return true;
   void **chunks = calloc(needed, sizeof(*chunks));
   if (!chunks) return false;
   if (table->chunk_count)
      memcpy(chunks, table->chunks, table->chunk_count * sizeof(*chunks));
   uint32_t at = table->chunk_count;
   for (; at < needed; at++) {
      chunks[at] = calloc(CHUNK_ENTRIES, table->element_size);
      if (!chunks[at]) {
         while (at > table->chunk_count) free(chunks[--at]);
         free(chunks);
         return false;
      }
   }
   free(table->chunks);
   table->chunks = chunks;
   table->chunk_count = needed;
   return true;
}
bool anv_native_table_init(struct anv_native_table *table, size_t element_size,
                           uint32_t limit, uint32_t initial)
{
   if (!table || !element_size || element_size > SIZE_MAX / CHUNK_ENTRIES ||
       !limit || initial > limit)
      return false;
   *table = (struct anv_native_table){.element_size = element_size, .limit = limit};
   if (pthread_mutex_init(&table->mutex, NULL)) return false;
   if (!reserve(table, initial)) {
      pthread_mutex_destroy(&table->mutex);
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
   bool ok = count <= table->limit - table->count && reserve(table, table->count + count);
   if (ok) {
      *index = table->count;
      table->count += count;
   }
   pthread_mutex_unlock(&table->mutex);
   return ok;
}
void *anv_native_table_get(struct anv_native_table *table, uint32_t index)
{
   if (!table || pthread_mutex_lock(&table->mutex)) return NULL;
   void *entry = NULL;
   if (index < table->count)
      entry = (char *)table->chunks[index / CHUNK_ENTRIES] +
              (index % CHUNK_ENTRIES) * table->element_size;
   pthread_mutex_unlock(&table->mutex);
   return entry;
}
