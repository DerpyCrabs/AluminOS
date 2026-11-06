/* SPDX-License-Identifier: GPL-2.0-only */
#include "hash_adapter.h"
int ext4fs_dirhash(const struct inode *, const char *, int, struct dx_hash_info *);
/* Hash bytes, not UTF-8 text. Encrypted/casefold directories are not admitted
 * by this initial boundary. Output is unchanged on failure. */
int aluminos_ext4_dirhash(const char *name, size_t length, unsigned version,
                         uint32_t seed[4], uint32_t output[2]) {
    if (!output || !name || length > 255 || version > 5) return -EINVAL;
    struct dx_hash_info info = { .hash_version = (int)version, .seed = seed };
    int result = ext4fs_dirhash(NULL, name, (int)length, &info);
    if (!result) { output[0] = info.hash; output[1] = info.minor_hash; }
    return result;
}
