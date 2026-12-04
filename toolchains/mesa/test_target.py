import unittest
from build_target import (
    verify_machines, verify_symbols, enable_intel_compiler, INTEL_ARCHIVES,
    native_isl_drm, native_fossilize_header, native_fossilize_source,
    native_disk_cache_os, native_disk_cache_source, native_u_thread_source,
)


class CompileCommand(unittest.TestCase):
    def test_includes_follow_compiler_in_cached_host_commands(self):
        from target_bindings import target_command, binding_c_args
        entry = dict(arguments=['/usr/bin/ccache', 'cc', '-Iold', '-c', 'old.c', '-o', 'old.o'])
        command = target_command(entry, 'adapter.o', 'adapter.c', includes=['native'])
        self.assertEqual(command[:4], ['/usr/bin/ccache', 'cc', '-Inative', '-Iold'])
        self.assertEqual(binding_c_args(command), ['-Inative', '-Iold'])


class IntelCompilerAdmission(unittest.TestCase):
    def test_enables_native_compiler_without_linux_vulkan_or_legacy_elk(self):
        text="with_intel_vk = drivers.contains('intel')\nwith_any_intel = [\n  with_intel_vk,\n].contains(true)\n"
        adapted=enable_intel_compiler(text)
        self.assertIn("host_machine.system() == 'aluminos'", adapted)
        self.assertIn("with_intel_vk = drivers.contains('intel')", adapted)
        self.assertNotIn('with_intel_vk = true', adapted)
        self.assertTrue(all('elk' not in name and name.endswith('.a') for name in INTEL_ARCHIVES))
        for changed in ('', text+text):
            with self.assertRaises(ValueError):enable_intel_compiler(changed)


class IntelNativeShaders(unittest.TestCase):
    def test_admits_real_kernels_without_linux_driver(self):
        from build_target import enable_intel_native_shaders
        original = """if with_intel_hasvk or with_intel_vk or with_gallium_crocus or with_gallium_iris
  subdir('blorp')
endif
if with_intel_vk or with_gallium_iris
  subdir('shaders')
endif
if with_intel_vk
  subdir('vulkan')
endif
"""
        adapted = enable_intel_native_shaders(original)
        self.assertEqual(adapted.count("host_machine.system() == 'aluminos'"), 2)
        self.assertIn("if with_intel_vk\n  subdir('vulkan')", adapted)
        for changed in ('', original + original):
            with self.assertRaises(ValueError): enable_intel_native_shaders(changed)


class NativeIsl(unittest.TestCase):
    def test_preserves_upstream_constants_without_importing_ioctl(self):
        source = '#include "drm-uapi/i915_drm.h"\nint values[]={I915_TILING_NONE,I915_TILING_X,I915_TILING_Y};\n'
        drm = '#define I915_TILING_NONE 0\n#define I915_TILING_X 1\n#define I915_TILING_Y 2\n'
        adapted = native_isl_drm(source, drm)
        self.assertNotIn('i915_drm.h', adapted)
        self.assertIn('#define I915_TILING_Y 2', adapted)
        for changed_source, changed_drm in [(source + 'I915_TILING_NEW', drm), (source, ''), (source, drm + drm), ('', drm)]:
            with self.assertRaises(ValueError):native_isl_drm(changed_source, changed_drm)


class NativeDiskCache(unittest.TestCase):
    def test_enables_fossilize_single_file_and_heap_index_on_aluminos(self):
        header = (
            '#ifdef HAVE_FLOCK\n#define FOZ_DB_UTIL 1\n#endif\n'
            'struct foz_db {\n   struct foz_dbs_list_updater updater;\n};\n'
        )
        adapted_h = native_fossilize_header(header)
        self.assertIn('defined(HAVE_FLOCK) || defined(__aluminos__)', adapted_h)
        self.assertIn('aluminos_dat_flushed', adapted_h)
        self.assertIn('bool aluminos_loaded;', adapted_h)
        for bad in ('', header + header):
            with self.assertRaises(ValueError): native_fossilize_header(bad)
        os_c = (
            'bool\ndisk_cache_mmap_cache_index(void *mem_ctx, struct disk_cache *cache)\n{\n   return false;\n}\n'
            'void\ndisk_cache_destroy_mmap(struct disk_cache *cache)\n{\n   munmap(cache->index_reserve, 0);\n}\n'
        )
        adapted_c = native_disk_cache_os(os_c)
        self.assertIn('cache->index_mmap = calloc(1, index_size);', adapted_c)
        self.assertIn('free(cache->index_mmap);', adapted_c)
        for bad in ('', os_c + os_c):
            with self.assertRaises(ValueError): native_disk_cache_os(bad)
        dc_c = (
            '   return util_queue_init(&cache->cache_queue, "disk$", 32, 4,\n'
            '   if (strcmp(driver_id, "make_check_uncompressed") == 0)\n'
            '      cache->compression_disabled = true;\n'
        )
        adapted_dc = native_disk_cache_source(dc_c)
        self.assertIn('util_queue_init(&cache->cache_queue, "disk$", 32, 1,', adapted_dc)
        self.assertIn('cache->compression_disabled = true;', adapted_dc)
        for bad in ('', dc_c + dc_c):
            with self.assertRaises(ValueError): native_disk_cache_source(bad)
        ut_c = '#if defined(HAVE_PTHREAD) && !DETECT_OS_FUCHIA\n'
        self.assertIn('!defined(__aluminos__)', native_u_thread_source(ut_c))
        for bad in ('', ut_c + ut_c):
            with self.assertRaises(ValueError): native_u_thread_source(bad)

    def test_fossilize_lazy_load_skips_probe_and_loads_once(self):
        from pathlib import Path
        import subprocess
        import tempfile

        header_in = (
            '#define _GNU_SOURCE\n'
            '#pragma once\n'
            '#ifdef HAVE_FLOCK\n#define FOZ_DB_UTIL 1\n#endif\n'
            '#include <stdbool.h>\n#include <stdint.h>\n#include <stdio.h>\n#include <unistd.h>\n'
            '#define FOZ_MAX_DBS 9\n'
            '#define FOSSILIZE_BLOB_HASH_LENGTH 40\n'
            '#define BLAKE3_KEY_LEN 32\n'
            '#define BLAKE3_HEX_LEN 65\n'
            'enum { FOSSILIZE_COMPRESSION_NONE = 1 };\n'
            'typedef int simple_mtx_t;\n'
            '#define SIMPLE_MTX_INITIALIZER 0\n'
            'static inline void simple_mtx_lock(simple_mtx_t *m) { (void)m; }\n'
            'static inline void simple_mtx_unlock(simple_mtx_t *m) { (void)m; }\n'
            'extern unsigned g_pread_calls, g_pwrite_calls;\n'
            'static inline ssize_t tracked_pread(int fd, void *buf, size_t count, off_t offset) { g_pread_calls++; return pread(fd, buf, count, offset); }\n'
            'static inline ssize_t tracked_pwrite(int fd, const void *buf, size_t count, off_t offset) { g_pwrite_calls++; return pwrite(fd, buf, count, offset); }\n'
            '#define pread tracked_pread\n'
            '#define pwrite tracked_pwrite\n'
            'struct hash_table_u64;\n'
            'struct foz_payload_header { uint32_t payload_size, format, crc, uncompressed_size; };\n'
            'struct foz_db_entry { uint8_t file_idx; uint8_t key[BLAKE3_KEY_LEN]; uint64_t offset; struct foz_payload_header header; };\n'
            'struct foz_dbs_list_updater { int thrd; };\n'
            'struct foz_db {\n'
            '   FILE *file[FOZ_MAX_DBS];\n'
            '   FILE *db_idx;\n'
            '   simple_mtx_t mtx;\n'
            '   simple_mtx_t flock_mtx;\n'
            '   void *mem_ctx;\n'
            '   struct hash_table_u64 *index_db;\n'
            '   bool alive;\n'
            '   const char *cache_path;\n'
            '   struct foz_dbs_list_updater updater;\n'
            '};\n'
        )
        source_in = r'''#define _GNU_SOURCE
#include "fossilize_db.h"
#include <assert.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <unistd.h>

static unsigned g_index_updates = 0;
unsigned g_pread_calls = 0;
unsigned g_pwrite_calls = 0;

static void *ralloc_context(void *p) { (void)p; return calloc(1, 1); }
static void ralloc_free(void *p) { free(p); }
#define ralloc(ctx, type) ((type *)calloc(1, sizeof(type)))

struct hash_table_u64 { uint64_t keys[16]; struct foz_db_entry *vals[16]; size_t len; };
static struct hash_table_u64 *_mesa_hash_table_u64_create(void *p) { (void)p; return calloc(1, sizeof(struct hash_table_u64)); }
static void _mesa_hash_table_u64_destroy(struct hash_table_u64 *ht) {
   for (size_t i = 0; i < ht->len; i++) free(ht->vals[i]);
   free(ht);
}
static struct foz_db_entry *_mesa_hash_table_u64_search(struct hash_table_u64 *ht, uint64_t k) {
   for (size_t i = 0; i < ht->len; i++) if (ht->keys[i] == k) return ht->vals[i];
   return NULL;
}
static void _mesa_hash_table_u64_insert(struct hash_table_u64 *ht, uint64_t k, struct foz_db_entry *e) {
   assert(ht->len < 16);
   ht->keys[ht->len] = k;
   ht->vals[ht->len++] = e;
}
static uint64_t truncate_hash_to_64bits(const uint8_t *k) {
   uint64_t v = 0;
   for (int i = 0; i < 8; i++) v = (v << 8) | k[i];
   return v;
}
static void _mesa_blake3_format(char out[BLAKE3_HEX_LEN], const uint8_t *k) {
   static const char hex[] = "0123456789abcdef";
   for (int i = 0; i < 20; i++) {
      out[i * 2] = hex[k[i] >> 4];
      out[i * 2 + 1] = hex[k[i] & 0xf];
   }
   memset(out + 40, '0', BLAKE3_HEX_LEN - 41);
   out[BLAKE3_HEX_LEN - 1] = '\0';
}
static void _mesa_blake3_hex_to_blake3(uint8_t out[BLAKE3_KEY_LEN], const char *hex) {
   memset(out, 0, BLAKE3_KEY_LEN);
   for (int i = 0; i < 20; i++) {
      char buf[3] = { hex[i * 2], hex[i * 2 + 1], 0 };
      out[i] = (uint8_t)strtoul(buf, NULL, 16);
   }
}
static uint32_t util_hash_crc32(const void *p, size_t n) {
   const uint8_t *b = p; uint32_t h = 1;
   for (size_t i = 0; i < n; i++) h = h * 33u + b[i];
   return h ? h : 1;
}

static void
update_foz_index(struct foz_db *foz_db, FILE *db_idx, unsigned file_idx)
{
   g_index_updates++;
   uint64_t offset = (uint64_t)ftell(db_idx);
   fseek(db_idx, 0, SEEK_END);
   uint64_t len = (uint64_t)ftell(db_idx);
   fseek(db_idx, (long)offset, SEEK_SET);
   while (offset + FOSSILIZE_BLOB_HASH_LENGTH + sizeof(struct foz_payload_header) + sizeof(uint64_t) <= len) {
      char hash_str[BLAKE3_HEX_LEN] = {0};
      struct foz_payload_header hdr;
      uint64_t cache_offset = 0;
      if (fread(hash_str, 1, FOSSILIZE_BLOB_HASH_LENGTH, db_idx) != FOSSILIZE_BLOB_HASH_LENGTH) break;
      if (fread(&hdr, 1, sizeof(hdr), db_idx) != sizeof(hdr)) break;
      if (fread(&cache_offset, 1, sizeof(cache_offset), db_idx) != sizeof(cache_offset)) break;
      offset += FOSSILIZE_BLOB_HASH_LENGTH + sizeof(hdr) + sizeof(cache_offset);
      struct foz_db_entry *e = ralloc(foz_db->mem_ctx, struct foz_db_entry);
      e->header = hdr;
      e->file_idx = (uint8_t)file_idx;
      e->offset = cache_offset;
      _mesa_blake3_hex_to_blake3(e->key, hash_str);
      _mesa_hash_table_u64_insert(foz_db->index_db, truncate_hash_to_64bits(e->key), e);
   }
}

static const uint8_t magic_hdr[16] = "FOSSILIZE_MAGIC";

static bool
load_foz_dbs(struct foz_db *foz_db, FILE *db_idx, uint8_t file_idx, bool read_only)
{
   fseek(db_idx, 0, SEEK_END);
   size_t len = (size_t)ftell(db_idx);
   rewind(db_idx);
   if (len == 0) {
      fwrite(magic_hdr, 1, sizeof(magic_hdr), foz_db->file[file_idx]);
      fwrite(magic_hdr, 1, sizeof(magic_hdr), db_idx);
      fflush(foz_db->file[file_idx]);
      fflush(db_idx);
   } else {
      uint8_t got[16];
      if (fread(got, 1, sizeof(got), db_idx) != sizeof(got)) return false;
      if (memcmp(got, magic_hdr, sizeof(got)) != 0) return false;
   }
   if (foz_db->updater.thrd) {
   /* If MESA_DISK_CACHE_READ_ONLY_FOZ_DBS_DYNAMIC_LIST is enabled, access to
    * the foz_db hash table requires locking to prevent racing between this
    * updated thread loading DBs at runtime and cache entry read/writes. */
      simple_mtx_lock(&foz_db->mtx);
      update_foz_index(foz_db, db_idx, file_idx);
      simple_mtx_unlock(&foz_db->mtx);
   } else {
      update_foz_index(foz_db, db_idx, file_idx);
   }

   foz_db->alive = true;
   return true;
}

static bool foz_prepare_test(struct foz_db *foz_db, const char *dir) {
   memset(foz_db, 0, sizeof(*foz_db));
   foz_db->mem_ctx = ralloc_context(NULL);
   foz_db->index_db = _mesa_hash_table_u64_create(NULL);
   foz_db->cache_path = dir;
   char p0[256], p1[256];
   snprintf(p0, sizeof(p0), "%s/foz_cache.foz", dir);
   snprintf(p1, sizeof(p1), "%s/foz_cache_idx.foz", dir);
   foz_db->file[0] = fopen(p0, "a+b");
   foz_db->db_idx = fopen(p1, "a+b");
   if (!foz_db->file[0] || !foz_db->db_idx) goto fail;
      if (!load_foz_dbs(foz_db, foz_db->db_idx, 0, false))
         goto fail;
   return true;
fail:
   return false;
}

static void foz_destroy_test(struct foz_db *foz_db) {
   if (foz_db->db_idx)
      fclose(foz_db->db_idx);
   if (foz_db->file[0])
      fclose(foz_db->file[0]);
   if (foz_db->mem_ctx) {
      _mesa_hash_table_u64_destroy(foz_db->index_db);
      ralloc_free(foz_db->mem_ctx);
   }
   memset(foz_db, 0, sizeof(*foz_db));
}

static void *foz_read_entry_test(struct foz_db *foz_db, const uint8_t *cache_key_160bit, size_t *size) {
   uint64_t hash = truncate_hash_to_64bits(cache_key_160bit);
   void *data = NULL;
   if (!foz_db->alive) return NULL;
   simple_mtx_lock(&foz_db->mtx);
   struct foz_db_entry *entry =
      _mesa_hash_table_u64_search(foz_db->index_db, hash);
   if (!entry && foz_db->db_idx) {
      update_foz_index(foz_db, foz_db->db_idx, 0);
      entry = _mesa_hash_table_u64_search(foz_db->index_db, hash);
   }
   if (!entry) {
      simple_mtx_unlock(&foz_db->mtx);
      return NULL;
   }
   uint8_t file_idx = entry->file_idx;
   if (fseek(foz_db->file[file_idx], entry->offset, SEEK_SET) < 0)
      goto fail;

   uint32_t header_size = sizeof(struct foz_payload_header);
   if (fread(&entry->header, 1, header_size, foz_db->file[file_idx]) !=
       header_size)
      goto fail;

   /* Check for collision using full 160bit hash for increased assurance
    * against potential collisions.
    */
   for (int i = 0; i < 20; i++) {
      if (cache_key_160bit[i] != entry->key[i])
         goto fail;
   }

   uint32_t data_sz = entry->header.payload_size;
   data = malloc(data_sz);
   if (fread(data, 1, data_sz, foz_db->file[file_idx]) != data_sz)
      goto fail;
   if (entry->header.crc != 0 && util_hash_crc32(data, data_sz) != entry->header.crc)
      goto fail;
   simple_mtx_unlock(&foz_db->mtx);
   if (size) *size = data_sz;
   return data;
fail:
   free(data);
   simple_mtx_unlock(&foz_db->mtx);
   return NULL;
}

static bool foz_write_entry_test(struct foz_db *foz_db, const uint8_t *cache_key_160bit, const void *blob, size_t blob_size) {
   uint64_t hash = truncate_hash_to_64bits(cache_key_160bit);
   simple_mtx_lock(&foz_db->flock_mtx);
   simple_mtx_lock(&foz_db->mtx);
   update_foz_index(foz_db, foz_db->db_idx, 0);

   struct foz_db_entry *entry =
      _mesa_hash_table_u64_search(foz_db->index_db, hash);
   if (entry) {
      simple_mtx_unlock(&foz_db->mtx);
      simple_mtx_unlock(&foz_db->flock_mtx);
      return true;
   }
   struct foz_payload_header header;
   header.uncompressed_size = (uint32_t)blob_size;
   header.format = FOSSILIZE_COMPRESSION_NONE;
   header.payload_size = (uint32_t)blob_size;
   header.crc = util_hash_crc32(blob, blob_size);
   fseek(foz_db->file[0], 0, SEEK_END);

   /* Write hash header to db */
   char hash_str[BLAKE3_HEX_LEN];
   _mesa_blake3_format(hash_str, cache_key_160bit);
   if (fwrite(hash_str, 1, FOSSILIZE_BLOB_HASH_LENGTH, foz_db->file[0]) !=
       FOSSILIZE_BLOB_HASH_LENGTH)
      goto fail;

   uint64_t offset = ftell(foz_db->file[0]);

   /* Write db entry header */
   if (fwrite(&header, 1, sizeof(header), foz_db->file[0]) != sizeof(header))
      goto fail;

   /* Now write the db entry blob */
   if (fwrite(blob, 1, blob_size, foz_db->file[0]) != blob_size)
      goto fail;

   /* Flush everything to file to reduce chance of cache corruption */
   fflush(foz_db->file[0]);

   /* Write hash header to index db */
   if (fwrite(hash_str, 1, FOSSILIZE_BLOB_HASH_LENGTH, foz_db->db_idx) !=
       FOSSILIZE_BLOB_HASH_LENGTH)
      goto fail;

   header.uncompressed_size = sizeof(uint64_t);
   header.format = FOSSILIZE_COMPRESSION_NONE;
   header.payload_size = sizeof(uint64_t);
   header.crc = 0;

   if (fwrite(&header, 1, sizeof(header), foz_db->db_idx) !=
       sizeof(header))
      goto fail;

   if (fwrite(&offset, 1, sizeof(uint64_t), foz_db->db_idx) !=
       sizeof(uint64_t))
      goto fail;

   /* Flush everything to file to reduce chance of cache corruption */
   fflush(foz_db->db_idx);

   entry = ralloc(foz_db->mem_ctx, struct foz_db_entry);
   entry->header = header;
   entry->offset = offset;
   entry->file_idx = 0;
   _mesa_blake3_hex_to_blake3(entry->key, hash_str);
   _mesa_hash_table_u64_insert(foz_db->index_db, hash, entry);

   simple_mtx_unlock(&foz_db->mtx);
   flock(fileno(foz_db->file[0]), LOCK_UN);
   simple_mtx_unlock(&foz_db->flock_mtx);
   return true;
fail:
   simple_mtx_unlock(&foz_db->mtx);
   simple_mtx_unlock(&foz_db->flock_mtx);
   return false;
}

int main(int argc, char **argv) {
   assert(argc == 2);
   const char *dir = argv[1];
   uint8_t k1[20] = {1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20};
   uint8_t k2[20] = {20,19,18,17,16,15,14,13,12,11,10,9,8,7,6,5,4,3,2,1};
   const char payload1[] = "compiled-shader-blob-one";
   const char payload2[] = "compiled-shader-blob-two-larger";
   struct foz_db db;

   /* Seed cache with one entry via lazy-loaded write + flush on destroy. */
   assert(foz_prepare_test(&db, dir));
   assert(g_index_updates == 0 && g_pread_calls == 0);
   assert(foz_write_entry_test(&db, k1, payload1, sizeof(payload1)));
   assert(g_index_updates == 1 && g_pread_calls == 1);
   foz_destroy_test(&db);
   assert(g_pwrite_calls >= 2);

   /* Probe VkPhysicalDevice pattern: open + destroy with 0 reads/writes must do 0 loads. */
   g_index_updates = 0; g_pread_calls = 0; g_pwrite_calls = 0;
   assert(foz_prepare_test(&db, dir));
   assert(g_index_updates == 0 && g_pread_calls == 0);
   foz_destroy_test(&db);
   assert(g_index_updates == 0 && g_pread_calls == 0 && g_pwrite_calls == 0);

   /* Real VkDevice pattern: loads exactly once on first read, serves hits from RAM, flushes new writes. */
   assert(foz_prepare_test(&db, dir));
   assert(g_index_updates == 0 && g_pread_calls == 0);
   size_t sz = 0;
   void *got = foz_read_entry_test(&db, k1, &sz);
   assert(got && sz == sizeof(payload1) && memcmp(got, payload1, sz) == 0);
   free(got);
   assert(g_index_updates == 1 && g_pread_calls == 1);
   assert(foz_read_entry_test(&db, k2, &sz) == NULL);
   assert(g_index_updates == 1 && g_pread_calls == 1);
   assert(foz_write_entry_test(&db, k2, payload2, sizeof(payload2)));
   assert(g_index_updates == 1 && g_pread_calls == 1);
   got = foz_read_entry_test(&db, k2, &sz);
   assert(got && sz == sizeof(payload2) && memcmp(got, payload2, sz) == 0);
   free(got);
   foz_destroy_test(&db);

   /* Reopen after flush and confirm both entries persist. */
   g_index_updates = 0; g_pread_calls = 0;
   assert(foz_prepare_test(&db, dir));
   assert(g_index_updates == 0 && g_pread_calls == 0);
   got = foz_read_entry_test(&db, k2, &sz);
   assert(got && sz == sizeof(payload2) && memcmp(got, payload2, sz) == 0);
   free(got);
   assert(g_index_updates == 1 && g_pread_calls == 1);
   foz_destroy_test(&db);
   return 0;
}
'''
        adapted_h = native_fossilize_header(header_in)
        adapted_c = native_fossilize_source(source_in)
        self.assertIn('aluminos_foz_ensure_loaded', adapted_c)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'fossilize_db.h').write_text(adapted_h)
            (root / 'fossilize_db.c').write_text(adapted_c)
            cache_dir = root / 'cache'
            cache_dir.mkdir()
            binary = str(root / 'foz-lazy-test')
            subprocess.run(['cc', '-std=c11', '-D__aluminos__', '-Wall', '-Wextra', '-Wno-unused-value', '-Werror',
                            '-I' + str(root), str(root / 'fossilize_db.c'), '-o', binary], check=True)
            subprocess.run([binary, str(cache_dir)], check=True, timeout=10)


class NativeAnvSymbols(unittest.TestCase):
    def test_private_shader_callback_requires_code_and_dispatch_table(self):
        from target_anv import verify_shader_callback
        valid = 'anv_shader_compile t 0 123\nanv_device_shader_ops D 0 70\n'
        verify_shader_callback(valid)
        for invalid in (valid.replace(' t 0 123', ' U'), valid.replace(' D 0 70', ' U'),
                        valid.replace('t 0 123', 't 0 0'), ''):
            with self.assertRaises(ValueError):verify_shader_callback(invalid)

    def test_linux_queries_and_conflicting_icd_exports_are_rejected(self):
        from target_anv import verify_native_symbols
        verify_native_symbols('anv_CreateBuffer T 0 10\naluminos_anv_enumerate U\n')
        for symbol in ('drmIoctl', 'ioctl', 'intel_ioctl', 'vk_drm_syncobj_create',
                       'anv_i915_device_init', 'anv_xe_queue_exec_locked', 'mmap', 'munmap',
                       'os_create_anonymous_file', 'anv_gem_handle_to_fd'):
            for kind in ('U', 'w'):
                with self.assertRaises(ValueError):
                    verify_native_symbols(symbol + ' ' + kind + '\n')
        for kind in ('T', 'W'):
            with self.assertRaises(ValueError):
                verify_native_symbols('vk_icdGetInstanceProcAddr ' + kind + ' 0 10\n')


class TargetArchives(unittest.TestCase):
    def test_all_members_must_have_target_machine(self):
        x86 = '  Machine: Advanced Micro Devices X86-64\n'
        verify_machines(x86 * 2, 2)
        arm = '  Machine: AArch64\n'
        verify_machines(arm * 2, 2, 'aarch64')
        with self.assertRaises(ValueError):
            verify_machines(arm + x86, 2, 'aarch64')
        for text, count in [(x86, 2), ('', 0), (x86 + '  Machine: AArch64\n', 2)]:
            with self.assertRaises(ValueError):
                verify_machines(text, count)

    def test_undefined_symbol_does_not_prove_implementation(self):
        verify_symbols('nir_shader_create T 0 10\n', ['nir_shader_create'])
        with self.assertRaises(ValueError):
            verify_symbols('nir_shader_create U\n', ['nir_shader_create'])
        with self.assertRaises(ValueError):
            verify_symbols('nir_shader_create T 0 10\n', ['nir_opt_algebraic'])

class NativeAnvMemory(unittest.TestCase):
    def test_lifetime_ranges_concurrency_and_quarantine(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            binary = str(Path(directory) / 'anv-memory')
            subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror', '-pthread',
                            '-I' + str(root), str(root / 'anv_native_memory.c'),
                            str(root / 'fixtures/anv_native_memory.c'), '-o', binary], check=True)
            subprocess.run([binary], check=True, timeout=10)


class NativeAnvKmd(unittest.TestCase):
    def test_null_heap_dispatch_rejects_sparse_and_propagates_retirement_failure(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            binary = str(Path(directory) / 'anv-kmd')
            subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror', '-pthread',
                            '-ffunction-sections', '-fdata-sections', '-Wl,--gc-sections',
                            '-I' + str(root / 'fixtures/anv_kmd'), '-I' + str(root),
                            str(root / 'anv_native_memory.c'), str(root / 'fixtures/anv_kmd.c'),
                            '-o', binary], check=True)
            subprocess.run([binary], check=True, timeout=10)


class NativeAnvDevice(unittest.TestCase):
    def test_single_queue_admission_and_owner_lifecycle(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            binary = str(Path(directory) / 'anv-device')
            subprocess.run(['cc', '-std=gnu11', '-Wall', '-Wextra', '-Werror',
                            '-I' + str(root / 'fixtures/anv_device'), '-I' + str(root),
                            str(root / 'fixtures/anv_device.c'), str(root / 'anv_native_device.c'),
                            '-o', binary], check=True)
            subprocess.run([binary], check=True, timeout=10)


class NativeTrianglePixels(unittest.TestCase):
    def test_golden_spans_poison_stale_frame_and_every_corrupted_component(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            binary = str(Path(directory) / 'triangle-pixels')
            subprocess.run(['cc', '-O2', '-std=c11', '-Wall', '-Wextra', '-Werror',
                            '-I' + str(root), str(root / 'fixtures/native_triangle_pixels.c'),
                            '-o', binary], check=True)
            subprocess.run([binary], check=True, timeout=10)


class NativeAnvTrace(unittest.TestCase):
    def test_disabled_capture_has_real_cpu_context_lifetime(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            binary = str(Path(directory) / 'anv-trace')
            subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror',
                            '-I' + str(root / 'fixtures/anv_trace'),
                            str(root / 'fixtures/anv_trace.c'), str(root / 'anv_native_trace.c'),
                            '-o', binary], check=True)
            subprocess.run([binary], check=True, timeout=10)


class NativeAnvResourceAdmission(unittest.TestCase):
    def test_buffer_rejection_preserves_bind_function_and_normal_destruction(self):
        from target_anv_image import adapt_buffer
        prefix = "void bind() {\n   buffer->address = ANV_NULL_ADDRESS;\n}\n"
        original = prefix + """VkResult anv_CreateBuffer(args)
{
   allocate();
   buffer->address = ANV_NULL_ADDRESS;
   if (anv_buffer_is_sparse(buffer)) {
      allocate_sparse();
   }
   ANV_RMV(buffer_create, device, false, buffer);
   publish();
}
void destroy()
{
   if (anv_buffer_is_sparse(buffer)) {
      assert(buffer->address.offset == buffer->sparse_data.address);
      anv_free_sparse_bindings(device, &buffer->sparse_data);
      ANV_ADDR_BINDING_REPORT_ADDR_UNBIND(device, &buffer->vk.base,
                                          buffer->vk.device_address,
                                          buffer->sparse_data.size);
   } else {
      release_normal();
   }
}
"""
        adapted = adapt_buffer(original)
        self.assertTrue(adapted.startswith(prefix))
        self.assertIn('allocate();', adapted)
        self.assertIn('vk_buffer_destroy(&device->vk, pAllocator, &buffer->vk);', adapted)
        self.assertIn('return VK_ERROR_FEATURE_NOT_PRESENT;', adapted)
        self.assertIn('release_normal();', adapted)
        self.assertNotIn('allocate_sparse();', adapted)
        self.assertNotIn('anv_free_sparse_bindings', adapted)


class NativeAnvPhysical(unittest.TestCase):
    def test_native_trace_callbacks_are_not_advertised(self):
        from target_anv import adapt_init_state
        original = "\n".join('   pdevice->' + field + ' = genX(' + field + ');'
                             for field in ('cmd_emit_timestamp', 'cmd_capture_data'))
        adapted = adapt_init_state(original)
        self.assertNotIn('= genX(', adapted)
        self.assertEqual(adapted.count('= NULL;'), 2)
        for changed in ('', original + original):
            with self.assertRaises(ValueError): adapt_init_state(changed)

    def test_native_format_queries_reject_sparse_and_ray_tracing(self):
        from target_anv import adapt_formats
        original = """      if (isl_mod_info->supports_clear_color && plane_format.isl_format !=
          blorp_copy_get_color_format(&physical_device->isl_dev,
                                      plane_format.isl_format)) {
         flags &= ~VK_FORMAT_FEATURE_2_TRANSFER_DST_BIT;
      }
      if (devinfo->has_ray_tracing) {
         vk_acceleration_struct_vtx_format_supported(vk_format);
      }
   }

   if (vbo_format) { vertex_features(); }
   if (is_sparse) {
      if (anv_sparse_image_check_support()) { sparse(); }
   }
   assert(sampleCounts != 0);
void anv_GetPhysicalDeviceSparseImageFormatProperties2(args)
{
   anv_sparse_calc_image_format_properties();
}
void anv_GetPhysicalDeviceExternalBufferProperties(args)
{
   external_properties();
}
"""
        adapted = adapt_formats(original)
        self.assertIn('if (is_sparse) goto unsupported;', adapted)
        self.assertIn('*pPropertyCount = 0;', adapted)
        self.assertIn('vertex_features();', adapted)
        self.assertIn('external_properties();', adapted)
        for unsupported in ('anv_sparse_', 'vk_acceleration_struct_', 'blorp_copy_'):
            self.assertNotIn(unsupported, adapted)
        for changed in ('', original + original):
            with self.assertRaises(ValueError): adapt_formats(changed)

    def test_native_images_preserve_usage_and_disable_unadmitted_aux(self):
        from target_anv import adapt_image
        original = '   isl_surf_usage_flags_t isl_usage = isl_extra_usage;'
        import subprocess
        import tempfile
        from pathlib import Path
        source = """
#include <assert.h>
#include <stdbool.h>
typedef unsigned isl_surf_usage_flags_t;
enum { VK_IMAGE_ASPECT_COLOR_BIT=1, VK_IMAGE_USAGE_2_COLOR_ATTACHMENT_BIT_KHR=2,
       ISL_SURF_USAGE_DISPLAY_BIT=4, ISL_SURF_USAGE_DISABLE_AUX_BIT=8,
       VK_IMAGE_ASPECT_DEPTH_BIT=2, VK_IMAGE_USAGE_2_DEPTH_STENCIL_ATTACHMENT_BIT_KHR=4 };
static unsigned usage(unsigned aspect, unsigned vk_usage, unsigned isl_extra_usage) {
""" + adapt_image(original) + """
    return isl_usage;
}
int main(void) {
    const unsigned color = VK_IMAGE_ASPECT_COLOR_BIT, target = VK_IMAGE_USAGE_2_COLOR_ATTACHMENT_BIT_KHR;
    const unsigned display = ISL_SURF_USAGE_DISPLAY_BIT, disable = ISL_SURF_USAGE_DISABLE_AUX_BIT;
    const unsigned other = 16;
    assert(usage(color,target,other)==other);
    assert(usage(color,target,display)==(display|disable));
    assert(usage(color,target,disable)==disable);
    assert(usage(VK_IMAGE_ASPECT_DEPTH_BIT,VK_IMAGE_USAGE_2_DEPTH_STENCIL_ATTACHMENT_BIT_KHR,0)==0);
    assert(usage(VK_IMAGE_ASPECT_DEPTH_BIT,target,0)==0);
    assert(usage(color,0,0)==0);
    assert(usage(0,target,display)==(display|disable));
}
"""
        with tempfile.TemporaryDirectory() as directory:
            exe = Path(directory)/'image-usage'
            subprocess.run(['cc','-std=c11','-x','c','-o',str(exe),'-'],input=source,text=True,check=True)
            subprocess.run([exe],check=True)
        for changed in ('', original + original):
            with self.assertRaises(ValueError):adapt_image(changed)

    def test_factory_admission_capabilities_and_failure_cleanup(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            binary = str(Path(directory) / 'anv-physical')
            subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror',
                            '-I' + str(root), str(root / 'fixtures/anv_native_physical.c'),
                            '-o', binary], check=True)
            subprocess.run([binary], check=True, timeout=10)


class NativeAnvQueue(unittest.TestCase):
    def test_internal_fence_uses_admitted_native_sync_type(self):
        from target_anv import adapt_batch_sync
        original = 'vk_sync_create(&device->vk, &device->physical->sync_syncobj_type, 0, 0, &submit->signal.sync);'
        self.assertEqual(adapt_batch_sync(original),
                         'vk_sync_create(&device->vk, device->physical->vk.supported_sync_types[0], 0, 0, &submit->signal.sync);')
        for changed in ('', original + original):
            with self.assertRaises(ValueError):adapt_batch_sync(changed)

    def test_wait_execute_signal_order_and_failure_quarantine(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            binary = str(Path(directory) / 'anv-queue')
            subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror', '-pthread',
                            '-I' + str(root / 'fixtures/anv_queue'), '-I' + str(root),
                            str(root / 'anv_native_queue.c'), str(root / 'anv_native_memory.c'),
                            str(root / 'fixtures/anv_queue.c'), '-o', binary], check=True)
            subprocess.run([binary], check=True, timeout=10)


class NativeAnvTable(unittest.TestCase):
    def test_stable_growth_failure_rollback_and_concurrent_indices(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            binary = str(Path(directory) / 'anv-table')
            subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror', '-pthread',
                            '-I' + str(root), str(root / 'anv_native_table.c'),
                            str(root / 'fixtures/anv_native_table.c'),
                            '-Wl,--wrap=calloc,--wrap=free', '-o', binary], check=True)
            subprocess.run([binary], check=True, timeout=10)


class NativeAnvWait(unittest.TestCase):
    def test_native_errno_contract_and_bounded_wait(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            binary = str(Path(directory) / 'anv-wait')
            subprocess.run(['cc', '-std=c11', '-D_GNU_SOURCE', '-Wall', '-Wextra', '-Werror',
                            '-I' + str(root), '-I' + str(root.parents[1] / 'personality/libc/include'),
                            str(root / 'fixtures/anv_native_wait.c'), '-o', binary], check=True)
            subprocess.run([binary], check=True, timeout=5)


class NativeExecBatch(unittest.TestCase):
    def test_order_capacity_and_incomplete_methods(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            binary = str(Path(directory) / 'native-exec-batch')
            subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror',
                            '-I' + str(root), str(root / 'fixtures/native_exec_batch.c'),
                            '-o', binary], check=True)
            subprocess.run([binary], check=True, timeout=5)


class NativeTime(unittest.TestCase):
    def test_sleep_preserves_remaining_time_and_stops_on_permanent_error(self):
        from pathlib import Path
        import subprocess
        import tempfile
        root = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as directory:
            binary = str(Path(directory) / 'native-time')
            subprocess.run(['cc', '-std=c11', '-D_POSIX_C_SOURCE=200809L', '-Wall', '-Wextra',
                            '-Werror', '-I' + str(root), str(root / 'fixtures/native_time.c'),
                            '-o', binary], check=True)
            subprocess.run([binary], check=True, timeout=5)


class TargetBindings(unittest.TestCase):
    def test_only_literal_upstream_binding_options(self):
        from target_bindings import meson_strings
        text = "args = [\n  bindgen_output_args,\n  '--allowlist-type', 'nir_.*',\n]\n"
        self.assertEqual(meson_strings(text, 'args'), ['--allowlist-type', 'nir_.*'])
        with self.assertRaises((ValueError, SyntaxError)):
            meson_strings('args = [\n unexpected_variable,\n]\n', 'args')




class TargetNakSources(unittest.TestCase):
    def test_uses_c_sources_only_and_rejects_paths(self):
        from target_nak_c import source_files
        self.assertEqual(source_files("libnak_c_files = files(\n 'nak.h', 'nak_nir.c',\n)"), ['nak_nir.c'])
        with self.assertRaises(ValueError):
            source_files("libnak_c_files = files(\n '../outside.c',\n)")

    def test_ninja_path_escaping(self):
        from target_nak_c import ninja_path
        self.assertEqual(ninja_path('/a b/c$d:e'), '/a$ b/c$$d$:e')


    def test_unknown_nil_config_is_rejected(self):
        from target_nak_c import native_nil_config
        with self.assertRaises(ValueError):
            native_nil_config('includes = []\n')


if __name__ == '__main__':
    unittest.main()
