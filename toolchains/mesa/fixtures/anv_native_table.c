/* SPDX-License-Identifier: MIT */
#include "anv_native_table.h"
#include <assert.h>
#include <stdatomic.h>
#include <stdlib.h>

static _Atomic int fail_after = -1;
static _Atomic unsigned live;
void *__real_calloc(size_t, size_t);
void __real_free(void *);
void *__wrap_calloc(size_t n, size_t size)
{
   int left = atomic_load(&fail_after);
   if (left == 0) return NULL;
   if (left > 0) atomic_fetch_sub(&fail_after, 1);
   void *pointer = __real_calloc(n, size);
   if (pointer) atomic_fetch_add(&live, 1);
   return pointer;
}
void __wrap_free(void *pointer)
{
   if (pointer) atomic_fetch_sub(&live, 1);
   __real_free(pointer);
}
struct entry { uint64_t index, marker, padding[6]; };
static void *worker(void *data)
{
   struct anv_native_table *table = data;
   for (unsigned i = 0; i < 100; i++) {
      uint32_t first;
      assert(anv_native_table_add(table, 17, &first));
      for (unsigned j = 0; j < 17; j++) {
         struct entry *entry = anv_native_table_get(table, first + j);
         assert(entry && !entry->marker);
         entry->index = first + j;
         entry->marker = 0xabc123;
      }
   }
   return NULL;
}
int main(void)
{
   struct anv_native_table table;
   assert(!anv_native_table_init(&table, SIZE_MAX, 1, 0));
   assert(!anv_native_table_init(&table, 1, 0, 0));
   assert(!anv_native_table_init(&table, 1, 10, 11));
   assert(!atomic_load(&live));
   for (int failure = 0; failure < 2; failure++) {
      atomic_store(&fail_after, failure);
      assert(!anv_native_table_init(&table, sizeof(struct entry), 4096, 1));
      assert(!atomic_load(&live));
   }
   atomic_store(&fail_after, -1);
   for (int failure = 0; failure < 3; failure++) {
      assert(anv_native_table_init(&table, sizeof(struct entry), 4096, 1));
      uint32_t first;
      assert(anv_native_table_add(&table, 1, &first) && first == 0);
      struct entry *original = anv_native_table_get(&table, 0);
      original->marker = 0x5555;
      unsigned before = atomic_load(&live);
      atomic_store(&fail_after, failure);
      first = 77;
      assert(!anv_native_table_add(&table, 2048, &first));
      assert(first == 77 && table.count == 1 && atomic_load(&live) == before);
      assert(anv_native_table_get(&table, 0) == original && original->marker == 0x5555);
      assert(!anv_native_table_get(&table, 1));
      atomic_store(&fail_after, -1);
      assert(anv_native_table_add(&table, 2048, &first) && first == 1);
      assert(anv_native_table_get(&table, 0) == original && original->marker == 0x5555);
      assert(anv_native_table_get(&table, 1023) != anv_native_table_get(&table, 1024));
      first = 77;
      assert(!anv_native_table_add(&table, UINT32_MAX, &first) && first == 77);
      assert(!anv_native_table_add(&table, 0, &first));
      assert(!anv_native_table_get(&table, UINT32_MAX));
      anv_native_table_finish(&table);
      assert(!atomic_load(&live));
   }
   assert(anv_native_table_init(&table, sizeof(struct entry), 6800, 0));
   pthread_t threads[4];
   for (unsigned i = 0; i < 4; i++) assert(!pthread_create(&threads[i], NULL, worker, &table));
   for (unsigned i = 0; i < 4; i++) assert(!pthread_join(threads[i], NULL));
   assert(table.count == 6800);
   for (unsigned i = 0; i < 6800; i++) {
      struct entry *entry = anv_native_table_get(&table, i);
      assert(entry->index == i && entry->marker == 0xabc123);
   }
   uint32_t first = 77;
   assert(!anv_native_table_add(&table, 1, &first) && first == 77);
   anv_native_table_finish(&table);
   assert(!atomic_load(&live));
   return 0;
}
