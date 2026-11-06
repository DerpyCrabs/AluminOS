/* SPDX-License-Identifier: GPL-2.0-only
 * Native boundary for Linux ext4 directory hashes. No VFS emulation.
 * dx_hash_info and hash version constants follow Linux fs/ext4/ext4.h.
 */
#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>
typedef uint32_t __u32;
#define IS_ENABLED(option) 0
#define fallthrough __attribute__((fallthrough))
#define memcpy __builtin_memcpy
#define EINVAL 22
#define EOPNOTSUPP 95
#define DX_HASH_LEGACY 0
#define DX_HASH_HALF_MD4 1
#define DX_HASH_TEA 2
#define DX_HASH_LEGACY_UNSIGNED 3
#define DX_HASH_HALF_MD4_UNSIGNED 4
#define DX_HASH_TEA_UNSIGNED 5
#define DX_HASH_SIPHASH 6
#define EXT4_HTREE_EOF_32BIT ((1UL << 31) - 1)
struct dx_hash_info { uint32_t hash, minor_hash; int hash_version; uint32_t *seed; };
struct inode;
static inline uint32_t rol32(uint32_t n, unsigned s) { return (n << s) | (n >> (32-s)); }
static inline uint32_t get_unaligned_be32(const unsigned char *p) {
    return ((uint32_t)p[0]<<24) | ((uint32_t)p[1]<<16) | ((uint32_t)p[2]<<8) | p[3];
}
